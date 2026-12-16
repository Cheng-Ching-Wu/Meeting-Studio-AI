//! HTTP for cloud transcription: one agent per provider, JSON responses with
//! a size cap, retries for rate limits and server errors, and errors in the
//! user's language. The API key never reaches a log or an error message.

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;
use ureq::http::HeaderValue;

use super::ProviderId;
use crate::error::{AppError, AppResult};

const MAX_RESPONSE_BYTES: u64 = 64 * 1024 * 1024;
const RETRIES: u32 = 4;

pub struct Client {
    pub provider: ProviderId,
    agent: ureq::Agent,
    auth_header: &'static str,
    auth_value: HeaderValue,
}

pub enum Body<'a> {
    None,
    Json(&'a Value),
    Bytes(&'a [u8]),
}

impl Client {
    /// `auth_value` is the full header value (for example `Bearer …`).
    pub fn new(provider: ProviderId, auth_header: &'static str, auth_value: &str, timeout: Duration) -> AppResult<Self> {
        let mut auth_value = HeaderValue::from_str(auth_value).map_err(|_| auth_error(provider))?;
        auth_value.set_sensitive(true);
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_global(Some(timeout))
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .provider(ureq::tls::TlsProvider::NativeTls)
                    .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                    .build(),
            )
            .build()
            .into();
        Ok(Client { provider, agent, auth_header, auth_value })
    }

    /// One request, retried on 429 and 5xx; returns the parsed JSON body of
    /// a 2xx response (`Null` when empty).
    pub fn call(&self, method: &str, url: &str, body: Body, cancel: &AtomicBool) -> AppResult<Value> {
        let mut attempt = 0;
        loop {
            check_cancelled(cancel)?;
            let started = Instant::now();
            let result = self.send(method, url, &body);
            check_cancelled(cancel)?;
            let (status, retry_after, data) = match result {
                Ok(r) => r,
                Err(e) if attempt < RETRIES && e.code() == "CLOUD_ASR_NETWORK" => {
                    attempt += 1;
                    wait(backoff(attempt), cancel)?;
                    continue;
                }
                Err(e) => return Err(e),
            };
            tracing::info!(
                provider = self.provider.as_str(),
                method,
                status,
                elapsed_ms = started.elapsed().as_millis() as u64,
                "cloud transcription request"
            );
            match status {
                200..=299 => return Ok(data.unwrap_or(Value::Null)),
                429 | 500..=599 if attempt < RETRIES => {
                    attempt += 1;
                    wait(retry_after.unwrap_or_else(|| backoff(attempt)).min(Duration::from_secs(60)), cancel)?;
                }
                _ => return Err(status_error(self.provider, status, data.as_ref())),
            }
        }
    }

    fn send(&self, method: &str, url: &str, body: &Body) -> AppResult<(u16, Option<Duration>, Option<Value>)> {
        let auth = (self.auth_header, self.auth_value.clone());
        let response = match (method, body) {
            ("GET", _) => self.agent.get(url).header(auth.0, auth.1).call(),
            ("DELETE", _) => self.agent.delete(url).header(auth.0, auth.1).call(),
            ("POST", Body::Json(v)) => self.agent.post(url).header(auth.0, auth.1).send_json(v),
            ("POST", Body::Bytes(b)) => {
                self.agent.post(url).header(auth.0, auth.1).header("content-type", "application/octet-stream").send(*b)
            }
            ("POST", Body::None) => self.agent.post(url).header(auth.0, auth.1).send_empty(),
            _ => return Err(AppError::Internal(format!("unsupported method {method}"))),
        }
        .map_err(transport_error)?;
        let status = response.status().as_u16();
        let retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map(Duration::from_secs);
        let mut raw = Vec::new();
        response
            .into_body()
            .into_reader()
            .take(MAX_RESPONSE_BYTES + 1)
            .read_to_end(&mut raw)
            .map_err(|_| network_error())?;
        if raw.len() as u64 > MAX_RESPONSE_BYTES {
            return Err(AppError::coded("CLOUD_ASR_RESPONSE", "雲端語音辨識服務回傳的資料過大"));
        }
        let data = if raw.is_empty() { None } else { serde_json::from_slice(&raw).ok() };
        Ok((status, retry_after, data))
    }
}

fn backoff(attempt: u32) -> Duration {
    Duration::from_secs(2u64.pow(attempt.min(5)))
}

pub fn check_cancelled(cancel: &AtomicBool) -> AppResult<()> {
    if cancel.load(Ordering::Relaxed) { Err(crate::jobs::cancelled()) } else { Ok(()) }
}

/// Sleep in small steps so a cancel is noticed quickly.
pub fn wait(delay: Duration, cancel: &AtomicBool) -> AppResult<()> {
    let start = Instant::now();
    while let Some(remaining) = delay.checked_sub(start.elapsed()) {
        check_cancelled(cancel)?;
        std::thread::sleep(remaining.min(Duration::from_millis(100)));
    }
    check_cancelled(cancel)
}

fn transport_error(e: ureq::Error) -> AppError {
    match e {
        ureq::Error::Timeout(_) => AppError::coded("CLOUD_ASR_TIMEOUT", "連線到雲端語音辨識服務逾時，請稍後再試"),
        _ => network_error(),
    }
}

fn network_error() -> AppError {
    AppError::coded("CLOUD_ASR_NETWORK", "無法連線到雲端語音辨識服務，請檢查網路後再試")
}

pub fn auth_error(provider: ProviderId) -> AppError {
    AppError::coded(
        "CLOUD_ASR_AUTH",
        format!("{} 的 API 金鑰無效或尚未設定，請到「設定」重新輸入", provider.name()),
    )
}

/// The provider's own message is kept out of the error text (it can echo
/// request details); only its length goes to the log.
fn status_error(provider: ProviderId, status: u16, data: Option<&Value>) -> AppError {
    let message_len = data.map(|d| d.to_string().len()).unwrap_or(0);
    tracing::warn!(provider = provider.as_str(), status, message_len, "cloud transcription request failed");
    let name = provider.name();
    match status {
        401 | 403 => auth_error(provider),
        402 => AppError::coded("CLOUD_ASR_QUOTA", format!("{name} 帳戶的額度不足，請到服務商網站確認付款方式或餘額")),
        413 => AppError::coded("CLOUD_ASR_TOO_LARGE", format!("音檔超過 {name} 允許的大小")),
        429 => AppError::coded("CLOUD_ASR_BUSY", format!("{name} 的請求次數已達上限，請稍後再試")),
        500..=599 => AppError::coded("CLOUD_ASR_UNAVAILABLE", format!("{name} 暫時無法使用，請稍後再試")),
        _ => AppError::coded("CLOUD_ASR_REJECTED", format!("{name} 拒絕了這個請求（HTTP {status}）")),
    }
}
