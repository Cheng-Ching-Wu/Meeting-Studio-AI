mod oauth;
mod responses;
mod vault;

use std::io::Read;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt;
use url::Url;

use crate::db::{self, Db};
use crate::error::{AppError, AppResult};

pub const RESPONSES_URL: &str = "https://api.openai.com/v1/responses";
const ISSUER: &str = "https://auth.openai.com";
const AUTH: &str = "https://auth.openai.com/api/accounts/authorize";
const RESOURCE: &str = "https://api.openai.com/v1";
const DISCOVERY: &str = "https://auth.openai.com/.well-known/openid-configuration";
const MODELS: &str = "https://api.openai.com/v1/models";
const MAX_JSON: u64 = 2 * 1024 * 1024;
static SIGN_IN: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);

#[derive(Deserialize)]
struct TokenResponse {
    access_token: Option<String>,
    refresh_token: Option<String>,
    id_token: Option<String>,
    token_type: Option<String>,
    expires_in: Option<u64>,
    scope: Option<String>,
    earliest_refresh_at: Option<serde_json::Value>,
}

#[derive(Serialize, Deserialize)]
struct Tokens {
    client: String,
    subject: String,
    access: Option<String>,
    refresh: Option<String>,
    id_token: String,
    scopes: String,
    expires: i64,
    refresh_after: Option<i64>,
}

impl Tokens {
    fn has_plan(&self) -> bool {
        let mut scopes = self.scopes.split_ascii_whitespace();
        scopes.clone().any(|scope| scope == "resource.invoke")
            && scopes.any(|scope| scope == "chatgpt.tokens.use.direct")
    }

    fn matches(&self, account: &Account) -> bool {
        self.client == account.client && self.subject == account.subject
    }

    fn from_response(
        response: TokenResponse,
        client: &str,
        subject: &str,
        previous: Option<&Self>,
    ) -> AppResult<Self> {
        let now = chrono::Utc::now().timestamp();
        let lifetime = response.expires_in.unwrap_or(0).min(86_400) as i64;
        let id_token = response
            .id_token
            .or_else(|| previous.map(|saved| saved.id_token.clone()))
            .ok_or_else(auth_error)?;
        let refresh_after = response.earliest_refresh_at.as_ref().and_then(|value| {
            value.as_i64().or_else(|| {
                chrono::DateTime::parse_from_rfc3339(value.as_str()?)
                    .ok()
                    .map(|time| time.timestamp())
            })
        });
        let tokens = Self {
            client: client.into(),
            subject: subject.into(),
            access: response.access_token,
            refresh: response.refresh_token,
            id_token,
            scopes: response
                .scope
                .or_else(|| previous.map(|saved| saved.scopes.clone()))
                .unwrap_or_default(),
            expires: now + lifetime,
            refresh_after,
        };
        if tokens.has_plan()
            && (lifetime == 0
                || tokens.access.as_deref().is_none_or(str::is_empty)
                || tokens.refresh.as_deref().is_none_or(str::is_empty)
                || !response
                    .token_type
                    .as_deref()
                    .is_some_and(|value| value.eq_ignore_ascii_case("Bearer")))
        {
            return Err(auth_error());
        }
        Ok(tokens)
    }
}

struct Account {
    id: String,
    client: String,
    subject: String,
    label: String,
    revision: String,
    active: bool,
    welcome_seen: bool,
    limited: bool,
}

const SELECT_ACCOUNTS: &str = "SELECT id, client_id, subject, label, revision, active, welcome_seen, limited FROM chatgpt_accounts";

fn account_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Account> {
    Ok(Account {
        id: row.get(0)?,
        client: row.get(1)?,
        subject: row.get(2)?,
        label: row.get(3)?,
        revision: row.get(4)?,
        active: row.get(5)?,
        welcome_seen: row.get(6)?,
        limited: row.get(7)?,
    })
}

fn account(c: &Connection, id: &str) -> AppResult<Account> {
    if uuid::Uuid::parse_str(id).is_err() {
        return Err(auth_error());
    }
    c.query_row(
        &format!("{SELECT_ACCOUNTS} WHERE id = ?1"),
        [id],
        account_from_row,
    )
    .optional()?
    .ok_or_else(auth_error)
}

fn active(c: &Connection) -> AppResult<Option<Account>> {
    Ok(c.query_row(
        &format!("{SELECT_ACCOUNTS} WHERE active = 1"),
        [],
        account_from_row,
    )
    .optional()?)
}

fn stored(account: &Account) -> AppResult<Option<Tokens>> {
    Ok(vault::load(&account.id)?.filter(|tokens| tokens.matches(account)))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountView {
    id: String,
    label: String,
    active: bool,
    connected: bool,
    plan_enabled: bool,
    limited: bool,
    show_welcome: bool,
}

pub fn accounts(db: &Db) -> AppResult<Vec<AccountView>> {
    let _lock = vault::lock()?;
    let rows = db.with(|c| {
        let mut statement = c.prepare(&format!("{SELECT_ACCOUNTS} ORDER BY label, id"))?;
        Ok(statement
            .query_map([], account_from_row)?
            .collect::<Result<Vec<_>, _>>()?)
    })?;
    rows.into_iter()
        .map(|account| {
            let tokens = stored(&account)?;
            let plan_enabled = tokens.as_ref().is_some_and(Tokens::has_plan);
            Ok(AccountView {
                id: account.id,
                label: account.label,
                active: account.active,
                connected: tokens.is_some(),
                plan_enabled,
                limited: account.limited,
                show_welcome: account.active && plan_enabled && !account.welcome_seen,
            })
        })
        .collect()
}

pub fn seen_welcome(db: &Db, id: &str) -> AppResult<()> {
    db.with(|c| {
        let account = account(c, id)?;
        c.execute(
            "UPDATE chatgpt_accounts SET welcome_seen = 1 WHERE subject = ?1",
            [&account.subject],
        )?;
        Ok(())
    })
}

struct SignInGuard;

impl Drop for SignInGuard {
    fn drop(&mut self) {
        if let Ok(mut active) = SIGN_IN.lock() {
            *active = None;
        }
    }
}

fn register_attempt() -> AppResult<(SignInGuard, Arc<AtomicBool>)> {
    let mut active = SIGN_IN.lock().map_err(|_| auth_error())?;
    if active.is_some() {
        return Err(AppError::coded(
            "CHATGPT_SIGNIN_PENDING",
            "已有 ChatGPT 登入正在進行",
        ));
    }
    let flag = Arc::new(AtomicBool::new(false));
    *active = Some(flag.clone());
    Ok((SignInGuard, flag))
}

pub fn cancel_sign_in() {
    if let Ok(active) = SIGN_IN.lock()
        && let Some(flag) = active.as_ref()
    {
        flag.store(true, Ordering::Relaxed);
    }
}

pub fn sign_in(app: &AppHandle, db: &Db, id: Option<String>, consent: bool) -> AppResult<()> {
    let (_attempt, cancel) = register_attempt()?;
    let (host, saved, previous) = {
        let _lock = vault::lock()?;
        let saved = id
            .as_deref()
            .map(|id| db.with(|c| account(c, id)))
            .transpose()?;
        let previous = saved.as_ref().map(stored).transpose()?.flatten();
        (vault::host_id()?, saved, previous)
    };
    let mut pending = oauth::Pending::new()?;
    let mut client = saved.as_ref().map(|account| account.client.clone());
    let retained = previous.as_ref().map(|tokens| tokens.id_token.as_str());
    open_authorization(app, &pending, &host, client.as_deref(), retained, consent)?;
    let mut result = pending.wait(client.as_deref(), &cancel)?;
    let mut issued = pending.exchange(&result);
    if issued
        .as_ref()
        .is_err_and(|error| error.code() == "CHATGPT_TOKEN_EXPIRED")
    {
        result.finish(false);
        client = Some(result.client);
        pending = oauth::Pending::new()?;
        open_authorization(app, &pending, &host, client.as_deref(), retained, consent)?;
        result = pending.wait(client.as_deref(), &cancel)?;
        issued = pending.exchange(&result);
    }
    let finish = (|| {
        let issued = issued?;
        let identity = pending.verify(
            issued.id_token.as_deref().ok_or_else(auth_error)?,
            &result.client,
        )?;
        if saved
            .as_ref()
            .is_some_and(|account| account.subject != identity.subject)
        {
            return Err(AppError::coded(
                "CHATGPT_WRONG_ACCOUNT",
                "登入的帳號與所選的 ChatGPT 帳號不符",
            ));
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(AppError::coded(
                "CHATGPT_SIGNIN_CANCELLED",
                "已取消 ChatGPT 登入",
            ));
        }
        let tokens = Tokens::from_response(issued, &result.client, &identity.subject, None)?;
        let _lock = vault::lock()?;
        db.with(|c| {
            let tx = c.transaction()?;
            if let Some(saved) = saved.as_ref() && account(&tx, &saved.id)?.revision != saved.revision {
                return Err(auth_error());
            }
            let current_id = tx.query_row("SELECT id FROM chatgpt_accounts WHERE client_id = ?1", [&result.client],
                |r| r.get::<_, String>(0)).optional()?;
            let id = current_id.unwrap_or_else(db::new_id);
            if let Ok(old) = account(&tx, &id) && old.subject != identity.subject { return Err(auth_error()); }
            let previous = vault::load(&id)?;
            let label = identity.email.as_deref().filter(|s| !s.trim().is_empty()).unwrap_or("ChatGPT 帳號");
            let label = label.chars().filter(|ch| !ch.is_control()).take(160).collect::<String>();
            tx.execute("UPDATE chatgpt_accounts SET active = 0 WHERE active = 1", [])?;
            tx.execute(
                "INSERT INTO chatgpt_accounts (id, client_id, subject, label, revision, active, welcome_seen)
                 VALUES (?1, ?2, ?3, ?4, ?5, 1, coalesce((SELECT max(welcome_seen) FROM chatgpt_accounts WHERE subject = ?3), 0))
                 ON CONFLICT (id) DO UPDATE SET label = excluded.label, revision = excluded.revision, active = 1",
                params![id, result.client, identity.subject, label, db::new_id()],
            )?;
            vault::replace(&id, &tokens)?;
            if let Err(error) = tx.commit() {
                let _ = match previous { Some(tokens) => vault::replace(&id, &tokens), None => vault::clear(&id) };
                return Err(error.into());
            }
            Ok(())
        })
    })();
    result.finish(finish.is_ok());
    finish
}

fn open_authorization(
    app: &AppHandle,
    pending: &oauth::Pending,
    host: &str,
    client: Option<&str>,
    hint: Option<&str>,
    consent: bool,
) -> AppResult<()> {
    let url = pending.authorize(host, client, hint, consent)?;
    app.opener()
        .open_url(url.as_str(), None::<&str>)
        .map_err(|_| AppError::coded("CHATGPT_BROWSER", "無法開啟系統瀏覽器"))
}

pub fn select(db: &Db, id: &str) -> AppResult<()> {
    let _lock = vault::lock()?;
    db.with(|c| {
        let account = account(c, id)?;
        stored(&account)?.ok_or_else(auth_error)?;
        let tx = c.transaction()?;
        tx.execute(
            "UPDATE chatgpt_accounts SET active = 0 WHERE active = 1 AND id != ?1",
            [id],
        )?;
        tx.execute("UPDATE chatgpt_accounts SET active = 1 WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok(())
    })
}

#[derive(Deserialize)]
struct Discovery {
    issuer: String,
    revocation_endpoint: String,
}

fn revoke(client: &str, token: &str) -> AppResult<bool> {
    let agent = http_agent(Duration::from_secs(12));
    let config: Discovery = read_json(agent.get(DISCOVERY).call().map_err(transport_error)?)?;
    let endpoint = Url::parse(&config.revocation_endpoint).map_err(|_| auth_error())?;
    if config.issuer != ISSUER
        || endpoint.as_str() != "https://auth.openai.com/api/accounts/oauth/revoke"
    {
        return Err(auth_error());
    }
    for attempt in 0..2 {
        match agent.post(endpoint.as_str()).send_form([
            ("token", token),
            ("token_type_hint", "refresh_token"),
            ("client_id", client),
        ]) {
            Ok(response) if response.status().is_success() => return Ok(true),
            Ok(response) if !response.status().is_server_error() => return Ok(false),
            _ if attempt == 0 => std::thread::sleep(Duration::from_millis(300)),
            _ => {}
        }
    }
    Ok(false)
}

pub fn sign_out(db: &Db, id: &str) -> AppResult<bool> {
    let _lock = vault::lock()?;
    let account = db.with(|c| account(c, id))?;
    let tokens = stored(&account)?;
    let revoked = tokens
        .as_ref()
        .and_then(|tokens| tokens.refresh.as_deref())
        .is_none_or(|token| revoke(&account.client, token).unwrap_or(false));
    vault::clear(id)?;
    db.with(|c| {
        c.execute(
            "UPDATE chatgpt_accounts SET active = 0, revision = ?2 WHERE id = ?1",
            params![id, db::new_id()],
        )?;
        Ok(())
    })?;
    Ok(revoked)
}

fn access(db: &Db, id: &str, revision: &str, inference: bool) -> AppResult<String> {
    let _lock = vault::lock()?;
    let account = db.with(|c| account(c, id))?;
    if !account.active || account.revision != revision {
        return Err(AppError::coded(
            "CHATGPT_ACCOUNT_CHANGED",
            "ChatGPT 帳號已變更，請重新確認摘要",
        ));
    }
    if inference && account.limited {
        return Err(usage_limit());
    }
    let saved = stored(&account)?.ok_or_else(auth_error)?;
    if !saved.has_plan() {
        return Err(AppError::coded(
            "CHATGPT_PLAN_DISABLED",
            "這個帳號尚未授權使用 ChatGPT 方案",
        ));
    }
    let now = chrono::Utc::now().timestamp();
    if saved.expires > now + 60
        || (saved.expires > now && saved.refresh_after.is_some_and(|time| time > now))
    {
        return saved.access.ok_or_else(auth_error);
    }
    if saved.refresh_after.is_some_and(|time| time > now) {
        return Err(AppError::coded(
            "CHATGPT_TEMPORARY",
            "ChatGPT 權杖暫時無法更新，請稍後重試",
        ));
    }
    let refresh = saved.refresh.as_deref().ok_or_else(auth_error)?;
    let response = token_request([
        ("grant_type", "refresh_token"),
        ("client_id", &account.client),
        ("refresh_token", refresh),
        ("resource", RESOURCE),
    ]);
    let mut response = match response {
        Err(error) if error.code() == "CHATGPT_TOKEN_EXPIRED" => {
            vault::clear(id)?;
            return Err(auth_error());
        }
        result => result?,
    };
    if let Some(token) = &response.id_token {
        match oauth::verify_from_openai(token, &account.client, None) {
            Ok(identity) if identity.subject == account.subject => {}
            // The identity hint is optional during refresh. Keep the previously
            // verified ID token if the signing-key endpoint is temporarily down.
            Err(error)
                if matches!(
                    error.code(),
                    "CHATGPT_NETWORK" | "CHATGPT_TIMEOUT" | "CHATGPT_TEMPORARY"
                ) =>
            {
                response.id_token = None;
            }
            _ => {
                vault::clear(id)?;
                return Err(auth_error());
            }
        }
    }
    let tokens = Tokens::from_response(response, &account.client, &account.subject, Some(&saved))?;
    vault::replace(id, &tokens)?;
    if !tokens.has_plan() {
        return Err(AppError::coded(
            "CHATGPT_PLAN_DISABLED",
            "ChatGPT 方案權限已變更，請重新授權",
        ));
    }
    tokens.access.ok_or_else(auth_error)
}

#[derive(Deserialize)]
struct Catalog {
    models: Vec<CatalogItem>,
}

#[derive(Deserialize)]
struct CatalogItem {
    slug: String,
    display_name: String,
    visibility: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelChoice {
    id: String,
    name: String,
}

pub fn models(db: &Db) -> AppResult<Vec<ModelChoice>> {
    let current = {
        let _lock = vault::lock()?;
        match db.with(|c| active(c))? {
            Some(account) if stored(&account)?.is_some_and(|tokens| tokens.has_plan()) => {
                Some(account)
            }
            _ => None,
        }
    };
    let Some(current) = current else {
        return Ok(Vec::new());
    };
    let token = access(db, &current.id, &current.revision, false)?;
    let response = http_agent(Duration::from_secs(20))
        .get(MODELS)
        .header("authorization", bearer(&token)?)
        .call()
        .map_err(transport_error)?;
    let catalog: Catalog = read_json(response)?;
    Ok(catalog
        .models
        .into_iter()
        .filter(|item| item.visibility == "list" && valid_slug(&item.slug))
        .map(|item| ModelChoice {
            id: format!("chatgpt:{}:{}", current.id, item.slug),
            name: item.display_name,
        })
        .collect())
}

#[derive(Clone)]
pub(crate) struct Selection {
    pub account: String,
    pub revision: String,
    pub label: String,
    pub slug: String,
}

pub(crate) fn resolve(c: &Connection, id: &str) -> AppResult<Selection> {
    let (id, slug) = id
        .strip_prefix("chatgpt:")
        .and_then(|value| value.split_once(':'))
        .ok_or_else(auth_error)?;
    let account = account(c, id)?;
    if !account.active || !valid_slug(slug) {
        return Err(auth_error());
    }
    if account.limited {
        return Err(usage_limit());
    }
    Ok(Selection {
        account: account.id,
        revision: account.revision,
        label: account.label,
        slug: slug.into(),
    })
}

pub(crate) use responses::Session;

pub fn clear_usage_limit(db: &Db, id: &str) -> AppResult<()> {
    db.with(|c| {
        account(c, id)?;
        c.execute(
            "UPDATE chatgpt_accounts SET limited = 0 WHERE id = ?1",
            [id],
        )?;
        Ok(())
    })
}

fn usage_limit() -> AppError {
    AppError::coded(
        "CHATGPT_USAGE_LIMIT",
        "已達 ChatGPT 用量限制，請查看方案或本程式的限制",
    )
}

fn mark_usage_limit(db: &Db, selection: &Selection) -> AppResult<()> {
    db.with(|c| {
        c.execute(
            "UPDATE chatgpt_accounts SET limited = 1 WHERE id = ?1 AND revision = ?2",
            params![selection.account, selection.revision],
        )?;
        Ok(())
    })
}

fn valid_slug(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 160
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.:-".contains(&byte))
}

fn client_id_is_issued(value: &str) -> bool {
    value.strip_prefix("oaiapp_").is_some_and(|id| {
        !id.is_empty()
            && id.len() <= 160
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
    })
}

fn bearer(token: &str) -> AppResult<ureq::http::HeaderValue> {
    let mut header =
        ureq::http::HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| auth_error())?;
    header.set_sensitive(true);
    Ok(header)
}

fn http_agent(timeout: Duration) -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_connect(Some(Duration::from_secs(8)))
        .timeout_global(Some(timeout))
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into()
}

fn bounded_json<T: DeserializeOwned>(response: ureq::http::Response<ureq::Body>) -> AppResult<T> {
    let mut body = Vec::new();
    response
        .into_body()
        .into_reader()
        .take(MAX_JSON + 1)
        .read_to_end(&mut body)
        .map_err(|_| network_error())?;
    if body.len() as u64 > MAX_JSON {
        return Err(auth_error());
    }
    serde_json::from_slice(&body).map_err(|_| auth_error())
}

fn read_json<T: DeserializeOwned>(response: ureq::http::Response<ureq::Body>) -> AppResult<T> {
    if !response.status().is_success() {
        return Err(responses::http_error(response));
    }
    bounded_json(response)
}

fn token_request<'a>(
    params: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> AppResult<TokenResponse> {
    let response = http_agent(Duration::from_secs(15))
        .post(oauth::TOKEN_URL)
        .send_form(params)
        .map_err(transport_error)?;
    if response.status().is_success() {
        return bounded_json(response);
    }
    let status = response.status();
    let data = bounded_json::<serde_json::Value>(response).ok();
    if let Some(code) = data.as_ref().and_then(|data| data["error"].as_str()) {
        if matches!(
            code,
            "invalid_grant"
                | "invalid_refresh_token"
                | "token_expired"
                | "refresh_token_expired"
                | "refresh_token_invalidated"
                | "refresh_token_reused"
        ) {
            return Err(AppError::coded(
                "CHATGPT_TOKEN_EXPIRED",
                "ChatGPT 授權已失效，請重新登入",
            ));
        }
        if code == "invalid_client" {
            return Err(AppError::coded(
                "CHATGPT_INVALID_CLIENT",
                "OpenAI 拒絕了這個 ChatGPT 用戶端註冊",
            ));
        }
    }
    if status.is_server_error() {
        return Err(network_error());
    }
    Err(auth_error())
}

fn auth_error() -> AppError {
    AppError::coded(
        "CHATGPT_AUTH",
        "無法驗證 ChatGPT 登入，請到模型管理確認帳號與權限",
    )
}
fn storage_error() -> AppError {
    AppError::coded("CHATGPT_STORAGE", "無法存取 ChatGPT 的 Windows 認證")
}
fn network_error() -> AppError {
    AppError::coded("CHATGPT_NETWORK", "無法完成與 OpenAI 的連線，請稍後再試")
}
fn transport_error(error: ureq::Error) -> AppError {
    if matches!(error, ureq::Error::Timeout(_)) {
        AppError::coded("CHATGPT_TIMEOUT", "ChatGPT 服務逾時，請稍後再試")
    } else {
        network_error()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issued(scope: Option<&str>) -> TokenResponse {
        TokenResponse {
            access_token: Some("fixture-access".into()),
            refresh_token: Some("fixture-refresh".into()),
            id_token: Some("verified-id-fixture".into()),
            token_type: Some("Bearer".into()),
            expires_in: Some(3600),
            scope: scope.map(str::to_owned),
            earliest_refresh_at: None,
        }
    }

    #[test]
    fn plan_use_requires_direct_and_resource_scopes_and_renewal_rotates_the_record() {
        let identity_only = Tokens::from_response(
            issued(Some("openid email resource.invoke")),
            "client",
            "subject",
            None,
        )
        .unwrap();
        assert!(!identity_only.has_plan());
        let granted = issued(Some("resource.invoke openid chatgpt.tokens.use.direct"));
        let saved = Tokens::from_response(granted, "client", "subject", None).unwrap();
        assert!(saved.has_plan());
        let mut renewal = issued(None);
        renewal.id_token = None;
        renewal.refresh_token = Some("replacement-refresh".into());
        let refreshed = Tokens::from_response(renewal, "client", "subject", Some(&saved)).unwrap();
        assert_eq!(refreshed.refresh.as_deref(), Some("replacement-refresh"));
        assert_eq!(refreshed.id_token, saved.id_token);
        assert!(refreshed.has_plan());
    }

    #[test]
    fn model_selection_is_bound_to_active_registration_and_pauses_on_usage_limits() {
        let db = Db::open_in_memory().unwrap();
        let id = db::new_id();
        let model_id = format!("chatgpt:{id}:fixture-model");
        db.with(|c| {
            c.execute(
                "INSERT INTO chatgpt_accounts (id, client_id, subject, label, revision, active)
                 VALUES (?1,'oaiapp_fixture','fixture-subject','Fixture','verified',1)",
                [&id],
            )?;
            let selection = resolve(c, &model_id)?;
            assert_eq!(selection.revision, "verified");
            assert_eq!(selection.slug, "fixture-model");
            Ok(())
        })
        .unwrap();
        let selection = db.with(|c| resolve(c, &model_id)).unwrap();
        mark_usage_limit(&db, &selection).unwrap();
        let limited = db
            .with(|c| Ok(resolve(c, &model_id).err().unwrap().code().to_owned()))
            .unwrap();
        assert_eq!(limited, "CHATGPT_USAGE_LIMIT");
        clear_usage_limit(&db, &id).unwrap();
        db.with(|c| {
            assert!(resolve(c, &model_id).is_ok());
            c.execute("UPDATE chatgpt_accounts SET active = 0", [])?;
            assert!(resolve(c, &model_id).is_err());
            Ok(())
        })
        .unwrap();
    }
}
