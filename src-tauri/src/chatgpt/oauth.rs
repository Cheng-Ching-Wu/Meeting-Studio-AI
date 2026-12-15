use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{
    rand::{SecureRandom, SystemRandom},
    signature,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use url::Url;

use super::{
    AUTH, ISSUER, RESOURCE, TokenResponse, auth_error, client_id_is_issued, http_agent, read_json,
};
use crate::error::{AppError, AppResult};

pub(super) const TOKEN_URL: &str = "https://auth.openai.com/api/accounts/oauth/token";
const JWKS_URL: &str = "https://auth.openai.com/.well-known/jwks.json";
const CALLBACK_PATH: &str = "/auth/callback";
const SCOPES: &str =
    "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
const LIMIT: Duration = Duration::from_secs(600);

fn random_value() -> AppResult<String> {
    let mut bytes = [0u8; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| auth_error())?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

pub(super) struct Pending {
    listener: TcpListener,
    redirect: String,
    state: String,
    nonce: String,
    verifier: String,
}

enum Callback {
    Ignore,
    Denied,
    Failed,
    Code { code: String, client: String },
}

pub(super) struct Returned {
    stream: TcpStream,
    code: String,
    pub client: String,
}

impl Returned {
    pub fn finish(&mut self, success: bool) {
        browser_message(
            &mut self.stream,
            if success {
                "已完成 ChatGPT 登入。請回到 Meeting Studio AI。"
            } else {
                "沒有完成 ChatGPT 登入。請回到 Meeting Studio AI 查看狀態。"
            },
            "200 OK",
        );
    }
}

impl Pending {
    pub fn new() -> AppResult<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let redirect = format!(
            "http://127.0.0.1:{}{CALLBACK_PATH}",
            listener.local_addr()?.port()
        );
        Ok(Self {
            listener,
            redirect,
            state: random_value()?,
            nonce: random_value()?,
            verifier: random_value()?,
        })
    }

    pub fn authorize(
        &self,
        host_id: &str,
        client: Option<&str>,
        retained_id_token: Option<&str>,
        consent: bool,
    ) -> AppResult<Url> {
        let mut url = Url::parse(AUTH).map_err(|_| auth_error())?;
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(&self.verifier));
        let mut query = url.query_pairs_mut();
        query.extend_pairs([
            ("response_type", "code"),
            ("redirect_uri", self.redirect.as_str()),
            ("scope", SCOPES),
            ("resource", RESOURCE),
            ("state", self.state.as_str()),
            ("nonce", self.nonce.as_str()),
            ("code_challenge_method", "S256"),
            ("code_challenge", challenge.as_str()),
            ("ext_agent_host_id", host_id),
        ]);
        if let Some(client) = client {
            query.append_pair("client_id", client);
            if let Some(token) = retained_id_token {
                query.append_pair("id_token_hint", token);
            }
            if consent {
                query.append_pair("prompt", "consent");
            }
        } else {
            query
                .append_pair("client_id", "dynamic_agent_client")
                .append_pair("agent_name_hint", "Meeting Studio AI");
        }
        drop(query);
        Ok(url)
    }

    pub fn wait(&self, client: Option<&str>, cancelled: &AtomicBool) -> AppResult<Returned> {
        let started = Instant::now();
        while started.elapsed() < LIMIT {
            if cancelled.load(Ordering::Relaxed) {
                return Err(AppError::coded(
                    "CHATGPT_SIGNIN_CANCELLED",
                    "已取消 ChatGPT 登入",
                ));
            }
            let (mut stream, _) = match self.listener.accept() {
                Ok(pair) => pair,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(30));
                    continue;
                }
                Err(_) => return Err(auth_error()),
            };
            stream.set_nonblocking(false)?;
            stream.set_read_timeout(Some(Duration::from_millis(600)))?;
            stream.set_write_timeout(Some(Duration::from_millis(600)))?;
            let mut request = String::new();
            let read = BufReader::new(&mut stream)
                .take(16 * 1024)
                .read_line(&mut request);
            match read
                .ok()
                .map(|_| self.callback(&request, client))
                .unwrap_or(Callback::Ignore)
            {
                Callback::Code { code, client } => {
                    return Ok(Returned {
                        stream,
                        code,
                        client,
                    });
                }
                Callback::Denied => {
                    browser_message(
                        &mut stream,
                        "沒有授權 ChatGPT 使用權限。請回到 Meeting Studio AI。",
                        "200 OK",
                    );
                    return Err(AppError::coded(
                        "CHATGPT_CONSENT_DECLINED",
                        "未授權 ChatGPT 方案，可在模型管理重新授權",
                    ));
                }
                Callback::Failed => {
                    browser_message(
                        &mut stream,
                        "OpenAI 未完成授權。請回到 Meeting Studio AI。",
                        "200 OK",
                    );
                    return Err(auth_error());
                }
                Callback::Ignore => {
                    browser_message(&mut stream, "這個回呼與目前登入不符。", "400 Bad Request")
                }
            }
        }
        Err(AppError::coded(
            "CHATGPT_SIGNIN_TIMEOUT",
            "ChatGPT 登入逾時，請重新開始",
        ))
    }

    fn callback(&self, request: &str, saved_client: Option<&str>) -> Callback {
        let mut parts = request.split_ascii_whitespace();
        if parts.next() != Some("GET") {
            return Callback::Ignore;
        }
        let Some(target) = parts.next() else {
            return Callback::Ignore;
        };
        let Some(query) = target.strip_prefix("/auth/callback?") else {
            return Callback::Ignore;
        };
        let mut params = std::collections::HashMap::new();
        for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
            if params.insert(key, value).is_some() {
                return Callback::Ignore;
            }
        }
        let Some(state) = params.get("state") else {
            return Callback::Ignore;
        };
        if !bool::from(state.as_bytes().ct_eq(self.state.as_bytes())) {
            return Callback::Ignore;
        }
        if let Some(error) = params.get("error") {
            return if error == "access_denied" {
                Callback::Denied
            } else {
                Callback::Failed
            };
        }
        let Some(code) = params.get("code").filter(|code| !code.is_empty()) else {
            return Callback::Ignore;
        };
        let given = params.get("client_id").map(|s| s.as_ref());
        let client = match (saved_client, given) {
            (Some(saved), Some(given)) if saved == given => saved,
            (Some(saved), None) => saved,
            (None, Some(given)) if client_id_is_issued(given) => given,
            _ => return Callback::Ignore,
        };
        Callback::Code {
            code: code.to_string(),
            client: client.to_owned(),
        }
    }

    pub fn exchange(&self, callback: &Returned) -> AppResult<TokenResponse> {
        super::token_request([
            ("grant_type", "authorization_code"),
            ("client_id", callback.client.as_str()),
            ("code", callback.code.as_str()),
            ("redirect_uri", self.redirect.as_str()),
            ("code_verifier", self.verifier.as_str()),
            ("resource", RESOURCE),
        ])
    }

    pub fn verify(&self, token: &str, client: &str) -> AppResult<Identity> {
        verify_from_openai(token, client, Some(&self.nonce))
    }
}

fn browser_message(stream: &mut TcpStream, message: &str, status: &str) {
    let body = format!(
        "<!doctype html><meta charset=utf-8><title>Meeting Studio AI</title><p>{message}</p>"
    );
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
}

#[derive(Deserialize)]
struct Jwks {
    keys: Vec<Jwk>,
}

#[derive(Deserialize)]
struct Jwk {
    kid: String,
    kty: String,
    alg: Option<String>,
    #[serde(rename = "use")]
    purpose: Option<String>,
    key_ops: Option<Vec<String>>,
    n: Option<String>,
    e: Option<String>,
}

#[derive(Deserialize)]
struct JwtHeader {
    kid: String,
    alg: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize)]
struct Claims {
    iss: String,
    aud: Audience,
    azp: Option<String>,
    sub: String,
    exp: i64,
    iat: i64,
    nbf: Option<i64>,
    nonce: Option<String>,
    email: Option<String>,
}

pub(super) struct Identity {
    pub subject: String,
    pub email: Option<String>,
}

pub(super) fn verify_from_openai(
    token: &str,
    client: &str,
    nonce: Option<&str>,
) -> AppResult<Identity> {
    let response = http_agent(Duration::from_secs(15))
        .get(JWKS_URL)
        .call()
        .map_err(super::transport_error)?;
    let jwks = read_json(response)?;
    verify_token(token, client, nonce, &jwks, chrono::Utc::now().timestamp())
}

fn verify_token(
    token: &str,
    client: &str,
    nonce: Option<&str>,
    jwks: &Jwks,
    now: i64,
) -> AppResult<Identity> {
    if token.len() > 64 * 1024 {
        return Err(auth_error());
    }
    let (message, encoded_signature) = token.rsplit_once('.').ok_or_else(auth_error)?;
    let (header, claims) = message.split_once('.').ok_or_else(auth_error)?;
    let header: JwtHeader = decode(header)?;
    if header.alg != "RS256" || header.kid.is_empty() {
        return Err(auth_error());
    }
    let mut matching = jwks.keys.iter().filter(|key| key.kid == header.kid);
    let key = matching.next().ok_or_else(auth_error)?;
    if matching.next().is_some()
        || key.kty != "RSA"
        || key.alg.as_deref().is_some_and(|alg| alg != "RS256")
        || key
            .purpose
            .as_deref()
            .is_some_and(|purpose| purpose != "sig")
        || key
            .key_ops
            .as_ref()
            .is_some_and(|ops| !ops.iter().any(|op| op == "verify"))
    {
        return Err(auth_error());
    }
    let n = decode_bytes(key.n.as_deref().ok_or_else(auth_error)?)?;
    let e = decode_bytes(key.e.as_deref().ok_or_else(auth_error)?)?;
    let signature = decode_bytes(encoded_signature)?;
    signature::RsaPublicKeyComponents { n: &n, e: &e }
        .verify(
            &signature::RSA_PKCS1_2048_8192_SHA256,
            message.as_bytes(),
            &signature,
        )
        .map_err(|_| auth_error())?;
    let claims: Claims = decode(claims)?;
    let audience = match claims.aud {
        Audience::One(aud) => aud == client,
        Audience::Many(aud) => {
            aud.iter().any(|item| item == client)
                && (aud.len() == 1 || claims.azp.as_deref() == Some(client))
        }
    };
    if claims.iss != ISSUER
        || !audience
        || claims.azp.as_deref().is_some_and(|azp| azp != client)
        || claims.sub.trim().is_empty()
        || claims.exp <= now
        || claims.iat > now + 5
        || claims.nbf.is_some_and(|nbf| nbf > now + 5)
        || nonce.is_some_and(|expected| {
            !claims
                .nonce
                .as_deref()
                .is_some_and(|value| bool::from(value.as_bytes().ct_eq(expected.as_bytes())))
        })
    {
        return Err(auth_error());
    }
    Ok(Identity {
        subject: claims.sub,
        email: claims.email,
    })
}

fn decode_bytes(value: &str) -> AppResult<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(value).map_err(|_| auth_error())
}

fn decode<T: serde::de::DeserializeOwned>(value: &str) -> AppResult<T> {
    serde_json::from_slice(&decode_bytes(value)?).map_err(|_| auth_error())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn verifies_jwks_signature_issuer_audience_time_and_nonce() {
        let fixture: Value = serde_json::from_str(include_str!("oidc_test_fixture.json")).unwrap();
        let jwks: Jwks = serde_json::from_value(fixture.clone()).unwrap();
        let good = fixture["good"].as_str().unwrap();
        let verify =
            |token, client, nonce, now| verify_token(token, client, Some(nonce), &jwks, now);
        let now = 1_800_000_000;
        assert_eq!(
            verify(good, "oaiapp_fixture", "fixture-nonce", now)
                .unwrap()
                .subject,
            "fixture-subject"
        );
        assert!(verify(good, "oaiapp_other", "fixture-nonce", now).is_err());
        assert!(verify(good, "oaiapp_fixture", "wrong-nonce", now).is_err());
        assert!(verify(good, "oaiapp_fixture", "fixture-nonce", now + 100).is_err());
        for key in ["wrong_issuer", "wrong_azp", "untrusted_alg"] {
            assert!(
                verify(
                    fixture[key].as_str().unwrap(),
                    "oaiapp_fixture",
                    "fixture-nonce",
                    now
                )
                .is_err()
            );
        }
        let (message, signature) = good.rsplit_once('.').unwrap();
        let mut signature = decode_bytes(signature).unwrap();
        signature[0] ^= 1;
        let tampered = format!("{message}.{}", URL_SAFE_NO_PAD.encode(signature));
        assert!(
            verify_token(
                &tampered,
                "oaiapp_fixture",
                Some("fixture-nonce"),
                &jwks,
                now
            )
            .is_err()
        );
    }

    #[test]
    fn a_real_loopback_callback_ignores_an_unrelated_request_and_accepts_the_bound_code() {
        let pending = Pending::new().unwrap();
        let (address, state) = (
            pending.listener.local_addr().unwrap(),
            pending.state.clone(),
        );
        let browser = std::thread::spawn(move || {
            let request = |path: &str| {
                let mut stream =
                    TcpStream::connect_timeout(&address, Duration::from_secs(2)).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                write!(stream, "GET {path} HTTP/1.1\r\nHost: {address}\r\n\r\n").unwrap();
                let mut response = String::new();
                stream.read_to_string(&mut response).unwrap();
                response
            };
            assert!(
                request("/auth/callback?state=invalid&code=unrelated").starts_with("HTTP/1.1 400")
            );
            let response = request(&format!(
                "/auth/callback?state={state}&code=fixture-code&client_id=oaiapp_fixture"
            ));
            assert!(response.starts_with("HTTP/1.1 200"));
            assert!(response.contains("Cache-Control: no-store"));
            assert!(!response.contains("fixture-code"));
        });
        let cancel = AtomicBool::new(false);
        let mut callback = pending.wait(None, &cancel).unwrap();
        assert_eq!(callback.code, "fixture-code");
        callback.finish(true);
        drop(callback);
        browser.join().unwrap();
    }

    #[test]
    fn loopback_path_state_client_and_denial_are_bound_to_the_attempt() {
        let attempt = Pending::new().unwrap();
        let request = |path: &str, query: &str| format!("GET {path}?{query} HTTP/1.1\r\n");
        let state = &attempt.state;
        assert!(attempt.redirect.starts_with("http://127.0.0.1:"));
        assert!(attempt.redirect.ends_with(CALLBACK_PATH));
        let initial = attempt
            .authorize("urn:uuid:fixture", None, None, false)
            .unwrap();
        let params: std::collections::HashMap<_, _> = initial.query_pairs().collect();
        assert_eq!(params["client_id"], "dynamic_agent_client");
        assert_eq!(params["code_challenge_method"], "S256");
        assert_eq!(params["redirect_uri"], attempt.redirect);
        assert_eq!(params["nonce"], attempt.nonce);
        assert_ne!(params["nonce"], params["state"]);
        assert!(matches!(
            attempt.callback(
                &request(
                    CALLBACK_PATH,
                    &format!("state={state}&error=access_denied&code=ignore")
                ),
                None
            ),
            Callback::Denied
        ));
        assert!(matches!(
            attempt.callback(
                &request(CALLBACK_PATH, "state=wrong&code=x&client_id=oaiapp_good"),
                None
            ),
            Callback::Ignore
        ));
        assert!(matches!(
            attempt.callback(
                &request(
                    "/callback",
                    &format!("state={state}&code=x&client_id=oaiapp_good")
                ),
                None
            ),
            Callback::Ignore
        ));
        assert!(matches!(
            attempt.callback(
                &request(
                    CALLBACK_PATH,
                    &format!("state={state}&state={state}&code=x&client_id=oaiapp_good")
                ),
                None
            ),
            Callback::Ignore
        ));
        assert!(matches!(
            attempt.callback(
                &request(
                    CALLBACK_PATH,
                    &format!("state={state}&code=x&client_id=oaiapp_other")
                ),
                Some("oaiapp_good")
            ),
            Callback::Ignore
        ));
        assert!(
            matches!(attempt.callback(&request(CALLBACK_PATH, &format!("state={state}&code=a%2Bb")), Some("oaiapp_good")), Callback::Code { code, client } if code == "a+b" && client == "oaiapp_good")
        );
        assert!(matches!(
            attempt.callback(
                &request(
                    CALLBACK_PATH,
                    &format!("state={state}&code=x&client_id=dynamic_agent_client")
                ),
                None
            ),
            Callback::Ignore
        ));
    }
}
