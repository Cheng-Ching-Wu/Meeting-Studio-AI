use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use ureq::http::{HeaderValue, Uri};

use crate::db;
use crate::error::{AppError, AppResult};
use crate::summaries::SummaryModel;

const MAX_RESPONSE_BYTES: u64 = 2 * 1024 * 1024;
const TOOL_NAME: &str = "meeting_summary";
const COLUMNS: &str = "id, name, provider, endpoint, model, context, output, revision";

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Provider {
    OpenAi,
    Anthropic,
}

impl Provider {
    fn as_str(self) -> &'static str {
        match self {
            Self::OpenAi => "open_ai",
            Self::Anthropic => "anthropic",
        }
    }
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ModelInput {
    pub name: String,
    provider: Provider,
    pub endpoint: String,
    pub model: String,
    pub context: usize,
    pub output: usize,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub id: String,
    #[serde(flatten)]
    pub input: ModelInput,
    #[serde(skip)]
    pub revision: String,
    pub has_key: bool,
}

// Keep an old credential from following a restored or edited model to another endpoint.
fn credential_target(input: &ModelInput) -> String {
    hex::encode(Sha256::digest(format!(
        "{}\n{}",
        input.provider.as_str(),
        input.endpoint
    )))
}

fn matching_key(stored: Option<&str>, input: &ModelInput) -> Option<String> {
    let (target, key): (String, String) = serde_json::from_str(stored?).ok()?;
    (target == credential_target(input)).then_some(key)
}

fn invalid(message: &str) -> AppError {
    AppError::InvalidInput(message.into())
}

fn authenticate_error() -> AppError {
    AppError::coded("CLOUD_AUTH", "API 金鑰無效或沒有權限，請到模型管理更新設定")
}

fn endpoint(input: &str) -> AppResult<Uri> {
    let uri: Uri = input
        .parse()
        .map_err(|_| invalid("請輸入有效的 API 端點網址"))?;
    let Some(host) = uri.host() else {
        return Err(invalid("請輸入完整的 API 端點網址"));
    };
    if input.contains('#') || uri.authority().is_some_and(|a| a.as_str().contains('@')) {
        return Err(invalid("端點網址不能包含帳號資訊或片段"));
    }
    if uri.scheme_str() != Some("https") && !(uri.scheme_str() == Some("http") && loopback(host)) {
        return Err(invalid("雲端端點須使用 HTTPS，本機端點可使用 HTTP"));
    }
    // Azure deployment endpoints accept one non-secret API version parameter.
    if uri.query().is_some_and(|query| {
        !query.strip_prefix("api-version=").is_some_and(|version| {
            !version.is_empty()
                && version
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
        })
    }) {
        return Err(invalid("端點網址只接受 Azure 的 api-version 參數"));
    }
    Ok(uri)
}

fn loopback(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || matches!(host, "127.0.0.1" | "[::1]")
}

fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Model> {
    let provider = if row.get::<_, String>(2)? == "open_ai" {
        Provider::OpenAi
    } else {
        Provider::Anthropic
    };
    Ok(Model {
        id: row.get(0)?,
        input: ModelInput {
            name: row.get(1)?,
            provider,
            endpoint: row.get(3)?,
            model: row.get(4)?,
            context: row.get::<_, i64>(5)? as usize,
            output: row.get::<_, i64>(6)? as usize,
        },
        revision: row.get(7)?,
        has_key: false,
    })
}

pub fn find(c: &Connection, id: &str) -> AppResult<Model> {
    c.query_row(
        &format!("SELECT {COLUMNS} FROM cloud_summary_models WHERE id = ?1"),
        [id],
        from_row,
    )
    .optional()?
    .ok_or_else(|| AppError::NotFound("雲端摘要模型".into()))
}

pub fn list(c: &Connection) -> AppResult<Vec<Model>> {
    let mut stmt = c.prepare(&format!(
        "SELECT {COLUMNS} FROM cloud_summary_models ORDER BY name, id"
    ))?;
    stmt.query_map([], from_row)?
        .map(|model| {
            let mut model = model?;
            let stored = crate::credentials::cloud_key(&model.id)?;
            model.has_key = matching_key(stored.as_deref(), &model.input).is_some();
            Ok(model)
        })
        .collect()
}

pub fn save(
    c: &mut Connection,
    id: Option<&str>,
    mut input: ModelInput,
    key: Option<&str>,
    consent: bool,
) -> AppResult<Model> {
    input.name = input.name.trim().to_owned();
    input.endpoint = input.endpoint.trim().to_owned();
    input.model = input.model.trim().to_owned();
    if [&input.name, &input.model]
        .iter()
        .any(|s| s.is_empty() || s.chars().count() > 120 || s.chars().any(char::is_control))
        || input.endpoint.len() > 2048
        || !(4096..=2_000_000).contains(&input.context)
        || !(256..=128_000).contains(&input.output)
        || input.output > input.context.saturating_sub(2304)
    {
        return Err(invalid("請檢查模型名稱、端點網址、上下文長度與輸出上限"));
    }
    let uri = endpoint(&input.endpoint)?;
    let existing = id.map(|id| find(c, id)).transpose()?;
    let destination_changed = existing.as_ref().is_none_or(|saved| {
        saved.input.endpoint != input.endpoint || saved.input.provider != input.provider
    });
    if destination_changed && !consent {
        return Err(invalid("請先同意雲端摘要的資料傳送說明"));
    }
    let key = key.map(str::trim).filter(|s| !s.is_empty());
    if key.is_some_and(|s| s.len() > 1024 || !s.bytes().all(|b| b.is_ascii_graphic())) {
        return Err(invalid("API 金鑰格式不正確"));
    }
    let id = existing
        .as_ref()
        .map(|saved| saved.id.clone())
        .unwrap_or_else(|| format!("cloud-{}", db::new_id()));
    let previous_key = crate::credentials::cloud_key(&id)?;
    if key.is_none() && destination_changed && previous_key.is_some() {
        return Err(invalid("變更端點或服務後，請重新輸入 API 金鑰"));
    }
    let existing_key = matching_key(previous_key.as_deref(), &input);
    let new_key = key.or(existing_key.as_deref());
    if new_key.is_none() && !loopback(uri.host().unwrap_or_default()) {
        return Err(invalid("請輸入 API 金鑰"));
    }
    // Prevent an accidentally pasted key from entering the database in a metadata field.
    if new_key.is_some_and(|key| {
        [&input.name, &input.model, &input.endpoint]
            .iter()
            .any(|field| field.contains(key))
    }) {
        return Err(invalid("API 金鑰只能輸入在金鑰欄位"));
    }
    let revision = db::new_id();
    let tx = c.transaction()?;
    tx.execute(
        "INSERT INTO cloud_summary_models (id, name, provider, endpoint, model, context, output, revision)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT (id) DO UPDATE SET name=excluded.name, provider=excluded.provider, endpoint=excluded.endpoint,
           model=excluded.model, context=excluded.context, output=excluded.output, revision=excluded.revision",
        params![id, input.name, input.provider.as_str(), input.endpoint, input.model, input.context as i64, input.output as i64, revision],
    )?;
    if let Some(key) = key {
        crate::credentials::set_cloud_key(
            &id,
            &json!([credential_target(&input), key]).to_string(),
        )?;
    }
    if let Err(error) = tx.commit() {
        if key.is_some() {
            let _ = match &previous_key {
                Some(previous) => crate::credentials::set_cloud_key(&id, previous),
                None => crate::credentials::delete_cloud_key(&id),
            };
        }
        return Err(error.into());
    }
    Ok(Model {
        id,
        input,
        revision,
        has_key: new_key.is_some(),
    })
}

pub fn delete(c: &mut Connection, id: &str) -> AppResult<()> {
    find(c, id)?;
    let previous_key = crate::credentials::cloud_key(id)?;
    let tx = c.transaction()?;
    tx.execute("DELETE FROM cloud_summary_models WHERE id = ?1", [id])?;
    crate::credentials::delete_cloud_key(id)?;
    if let Err(error) = tx.commit() {
        if let Some(previous) = previous_key {
            let _ = crate::credentials::set_cloud_key(id, &previous);
        }
        return Err(error.into());
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ModelChoice {
    pub id: String,
    pub name: Option<String>,
    pub context: Option<usize>,
    pub output: Option<usize>,
}

/// Reads the model list of an endpoint before the model is saved. A key typed in the dialog
/// wins; otherwise the saved key of `id` is used, and only if it belongs to this same endpoint.
pub fn list_models(
    c: &Connection,
    id: Option<&str>,
    mut input: ModelInput,
    key: Option<&str>,
) -> AppResult<Vec<ModelChoice>> {
    input.endpoint = input.endpoint.trim().to_owned();
    if input.endpoint.len() > 2048 {
        return Err(invalid("請輸入有效的 API 端點網址"));
    }
    let key = match key.map(str::trim).filter(|s| !s.is_empty()) {
        Some(key) if key.len() > 1024 || !key.bytes().all(|b| b.is_ascii_graphic()) => {
            return Err(invalid("API 金鑰格式不正確"));
        }
        Some(key) => Some(key.to_owned()),
        None => match id {
            Some(id) => {
                find(c, id)?;
                let stored = crate::credentials::cloud_key(id)?;
                matching_key(stored.as_deref(), &input)
            }
            None => None,
        },
    };
    Session::new(input, key, Duration::from_secs(20))?.models()
}

fn models_unsupported() -> AppError {
    AppError::coded(
        "CLOUD_MODELS_UNSUPPORTED",
        "這個端點沒有提供模型清單，請直接輸入模型代號",
    )
}

/// The models path next to a chat endpoint: `/v1/messages` → `/v1/models`,
/// `/v1/chat/completions` → `/v1/models`. Azure deployments have no such list.
fn models_path(provider: Provider, path: &str, azure: bool) -> Option<String> {
    let path = path.trim_end_matches('/');
    let prefix = match provider {
        Provider::Anthropic => path.strip_suffix("/messages")?,
        Provider::OpenAi if azure => return None,
        Provider::OpenAi => path.strip_suffix("/chat/completions")?,
    };
    Some(format!("{prefix}/models"))
}

// Ids an OpenAI-compatible list returns that cannot write a summary.
const NOT_CHAT: [&str; 11] = [
    "embed", "tts", "whisper", "dall-e", "moderation", "transcribe", "image", "audio",
    "realtime", "davinci", "babbage",
];

fn parse_models(provider: Provider, data: &Value) -> Option<Vec<ModelChoice>> {
    let size = |item: &Value, keys: &[&str]| {
        keys.iter()
            .find_map(|key| item.get(*key).and_then(Value::as_u64))
            .map(|n| n as usize)
    };
    let list = data.get("data")?.as_array()?;
    Some(
        list.iter()
            .filter_map(|item| {
                let id = item.get("id")?.as_str()?.trim();
                if id.is_empty() || id.chars().count() > 120 || id.chars().any(char::is_control) {
                    return None;
                }
                let lower = id.to_ascii_lowercase();
                if provider == Provider::OpenAi && NOT_CHAT.iter().any(|word| lower.contains(word)) {
                    return None;
                }
                let name = item
                    .get("display_name")
                    .or_else(|| item.get("name"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|name| !name.is_empty() && *name != id && name.chars().count() <= 120)
                    .map(str::to_owned);
                Some(ModelChoice {
                    id: id.to_owned(),
                    name,
                    context: size(item, &["max_input_tokens", "context_length", "context_window"]),
                    output: match provider {
                        Provider::Anthropic => size(item, &["max_tokens"]),
                        Provider::OpenAi => None,
                    },
                })
            })
            .collect(),
    )
}

pub struct Session {
    input: ModelInput,
    uri: Uri,
    key: Option<String>,
    agent: ureq::Agent,
}

impl Session {
    pub fn open(model: &Model) -> AppResult<Self> {
        let stored = crate::credentials::cloud_key(&model.id)?;
        Self::new(
            model.input.clone(),
            matching_key(stored.as_deref(), &model.input),
            Duration::from_secs(180),
        )
    }

    fn new(input: ModelInput, key: Option<String>, timeout: Duration) -> AppResult<Self> {
        let uri = endpoint(&input.endpoint)?;
        if key.is_none() && !loopback(uri.host().unwrap_or_default()) {
            return Err(authenticate_error());
        }
        let mut builder = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_connect(Some(timeout.min(Duration::from_secs(15))))
            .timeout_global(Some(timeout))
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .provider(ureq::tls::TlsProvider::NativeTls)
                    .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                    .build(),
            );
        if loopback(uri.host().unwrap_or_default()) {
            builder = builder.proxy(None);
        }
        Ok(Self {
            input,
            uri,
            key,
            agent: builder.build().into(),
        })
    }

    fn send(&self, body: &Value, cancel: &AtomicBool) -> AppResult<WireResponse> {
        check_cancelled(cancel)?;
        let mut req = self.agent.post(self.uri.clone());
        if self.input.provider == Provider::Anthropic {
            req = req.header("anthropic-version", "2023-06-01");
        }
        if let Some((header, value)) = self.auth_header()? {
            req = req.header(header, value);
        }
        let started = Instant::now();
        let response = req.send_json(body);
        check_cancelled(cancel)?;
        let response = response.map_err(transport_error)?;
        let status = response.status().as_u16();
        let retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok())
            .and_then(retry_delay);
        let mut raw = Vec::new();
        response
            .into_body()
            .into_reader()
            .take(MAX_RESPONSE_BYTES + 1)
            .read_to_end(&mut raw)
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::TimedOut
                    || matches!(
                        error
                            .get_ref()
                            .and_then(|error| error.downcast_ref::<ureq::Error>()),
                        Some(ureq::Error::Timeout(_))
                    )
                {
                    timeout_error()
                } else {
                    network_error()
                }
            })?;
        check_cancelled(cancel)?;
        let data = if raw.len() as u64 <= MAX_RESPONSE_BYTES {
            serde_json::from_slice(&raw).ok()
        } else {
            None
        };
        if let Some(data) = &data {
            let data: &Value = data;
            tracing::info!(
                provider = self.input.provider.as_str(),
                status,
                elapsed_ms = started.elapsed().as_millis() as u64,
                input_tokens = data
                    .pointer("/usage/prompt_tokens")
                    .or_else(|| data.pointer("/usage/input_tokens"))
                    .and_then(|value| value.as_u64()),
                output_tokens = data
                    .pointer("/usage/completion_tokens")
                    .or_else(|| data.pointer("/usage/output_tokens"))
                    .and_then(|value| value.as_u64()),
                "cloud summary response"
            );
        }
        Ok(WireResponse {
            status,
            retry_after,
            data,
        })
    }

    fn azure(&self) -> bool {
        self.uri.host().is_some_and(|h| {
            let host = h.to_ascii_lowercase();
            host.ends_with(".openai.azure.com") || host.ends_with(".cognitiveservices.azure.com")
        })
    }

    fn auth_header(&self) -> AppResult<Option<(&'static str, HeaderValue)>> {
        let Some(key) = &self.key else {
            return Ok(None);
        };
        let (header, value) = match (self.input.provider, self.azure()) {
            (Provider::Anthropic, _) => ("x-api-key", key.clone()),
            (Provider::OpenAi, true) => ("api-key", key.clone()),
            (Provider::OpenAi, false) => ("authorization", format!("Bearer {key}")),
        };
        let mut value = HeaderValue::from_str(&value).map_err(|_| authenticate_error())?;
        value.set_sensitive(true);
        Ok(Some((header, value)))
    }

    /// Lists the models the endpoint offers, for the picker in the model dialog.
    fn models(&self) -> AppResult<Vec<ModelChoice>> {
        let base = models_path(self.input.provider, self.uri.path(), self.azure())
            .ok_or_else(models_unsupported)?;
        let authority = self.uri.authority().map(|a| a.as_str()).unwrap_or_default();
        let scheme = self.uri.scheme_str().unwrap_or("https");
        let mut choices = Vec::new();
        let mut after: Option<String> = None;
        // Anthropic pages with after_id; five pages of 1000 is far more than any account has.
        for _ in 0..5 {
            let query = match (self.input.provider, &after) {
                (Provider::Anthropic, Some(id)) => format!("?limit=1000&after_id={id}"),
                (Provider::Anthropic, None) => "?limit=1000".to_owned(),
                (Provider::OpenAi, _) => String::new(),
            };
            let uri: Uri = format!("{scheme}://{authority}{base}{query}")
                .parse()
                .map_err(|_| models_unsupported())?;
            let mut req = self.agent.get(uri);
            if self.input.provider == Provider::Anthropic {
                req = req.header("anthropic-version", "2023-06-01");
            }
            if let Some((header, value)) = self.auth_header()? {
                req = req.header(header, value);
            }
            let response = req.call().map_err(transport_error)?;
            let status = response.status().as_u16();
            match status {
                200..=299 => {}
                401 | 403 => return Err(authenticate_error()),
                404 | 405 => return Err(models_unsupported()),
                429 => {
                    return Err(AppError::coded("CLOUD_RATE_LIMIT", "雲端服務請求過多，請稍後再試"));
                }
                status => {
                    return Err(AppError::coded(
                        "CLOUD_HTTP",
                        format!("雲端服務回應錯誤（HTTP {status}）"),
                    ));
                }
            }
            let mut raw = Vec::new();
            response
                .into_body()
                .into_reader()
                .take(MAX_RESPONSE_BYTES + 1)
                .read_to_end(&mut raw)
                .map_err(|_| network_error())?;
            if raw.len() as u64 > MAX_RESPONSE_BYTES {
                return Err(models_unsupported());
            }
            let data: Value = serde_json::from_slice(&raw).map_err(|_| models_unsupported())?;
            let page = parse_models(self.input.provider, &data).ok_or_else(models_unsupported)?;
            let last = page.last().map(|choice| choice.id.clone());
            choices.extend(page);
            let more = data.get("has_more").and_then(Value::as_bool) == Some(true);
            if self.input.provider != Provider::Anthropic || !more || last.is_none() {
                break;
            }
            after = data
                .get("last_id")
                .and_then(Value::as_str)
                .filter(|id| id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')))
                .map(str::to_owned);
            if after.is_none() {
                break;
            }
        }
        if self.input.provider == Provider::OpenAi {
            choices.sort_by(|a, b| a.id.cmp(&b.id));
        }
        choices.dedup_by(|a, b| a.id == b.id);
        Ok(choices)
    }

    fn body(
        &self,
        system: &str,
        input: &str,
        schema: &Value,
        output: usize,
        structured: bool,
    ) -> Value {
        let system = if structured {
            system.to_owned()
        } else {
            format!("{system}\n只輸出符合此 JSON schema 的 JSON，省略 Markdown。\n{schema}")
        };
        match self.input.provider {
            Provider::OpenAi => {
                let mut body = json!({
                    "model": self.input.model, "max_completion_tokens": output,
                    "messages": [{"role": "system", "content": system}, {"role": "user", "content": input}],
                });
                if structured {
                    body["response_format"] = json!({
                        "type": "json_schema",
                        "json_schema": {"name": TOOL_NAME, "schema": schema, "strict": false},
                    });
                }
                body
            }
            Provider::Anthropic => {
                let mut body = json!({
                    "model": self.input.model, "max_tokens": output, "system": system,
                    "messages": [{"role": "user", "content": input}],
                });
                if structured {
                    body["tools"] = json!([{"name": TOOL_NAME, "description": "回傳摘要 JSON", "input_schema": schema}]);
                    body["tool_choice"] = json!({"type": "tool", "name": TOOL_NAME});
                }
                body
            }
        }
    }

    pub fn test(&self) -> AppResult<()> {
        let schema = json!({"type": "object", "required": ["ok"], "properties": {"ok": {"type": "boolean"}}, "additionalProperties": false});
        let output = self.generate(
            "只回傳一個 ok 為 true 的 JSON 物件。",
            "測試連線。",
            schema,
            self.input.context,
            256,
            &AtomicBool::new(false),
        )?;
        if serde_json::from_str::<Value>(&output)
            .ok()
            .and_then(|v| v.get("ok").and_then(Value::as_bool))
            != Some(true)
        {
            return Err(invalid_response());
        }
        Ok(())
    }
}

fn check_cancelled(cancel: &AtomicBool) -> AppResult<()> {
    if cancel.load(Ordering::Relaxed) {
        Err(crate::jobs::cancelled())
    } else {
        Ok(())
    }
}

fn retry_delay(value: &str) -> Option<Duration> {
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let date = chrono::DateTime::parse_from_rfc2822(value).ok()?;
    Some(
        SystemTime::from(date)
            .duration_since(SystemTime::now())
            .unwrap_or_default(),
    )
}

fn wait_to_retry(delay: Duration, cancel: &AtomicBool) -> AppResult<()> {
    let start = Instant::now();
    while let Some(remaining) = delay.checked_sub(start.elapsed()) {
        check_cancelled(cancel)?;
        std::thread::sleep(remaining.min(Duration::from_millis(100)));
    }
    Ok(())
}

struct WireResponse {
    status: u16,
    retry_after: Option<Duration>,
    data: Option<Value>,
}

impl WireResponse {
    fn error_code(&self) -> Option<&str> {
        let error = self.data.as_ref()?.get("error")?;
        error
            .get("code")
            .and_then(Value::as_str)
            .or_else(|| error.get("type").and_then(Value::as_str))
    }

    fn is_billing_error(&self) -> bool {
        self.status == 402
            || billing(self.error_code())
            || (self.status == 400
                && self
                    .data
                    .as_ref()
                    .and_then(|data| data.pointer("/error/message"))
                    .and_then(Value::as_str)
                    .is_some_and(|message| {
                        message
                            .to_ascii_lowercase()
                            .contains("credit balance is too low")
                    }))
    }

    fn rejects_setting(&self, keys: &[&str]) -> bool {
        if !matches!(self.status, 400 | 422) {
            return false;
        }
        let error = self.data.as_ref().and_then(|data| data.get("error"));
        // Compare known feature/parameter names locally. Never expose the remote error string.
        let field = error
            .and_then(|err| err.get("param"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let message = error
            .and_then(|err| err.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        let unsupported = [
            "not support",
            "unsupported",
            "unknown",
            "unrecognized",
            "invalid parameter",
            "extra inputs",
            "unexpected field",
            "not permitted",
        ]
        .iter()
        .any(|phrase| message.contains(phrase));
        keys.iter()
            // Newer Claude models answer a forced tool_choice with a 400 that names the field
            // but may not use any of the phrases above; fall back to plain JSON for it too.
            .any(|key| {
                field == *key || ((unsupported || *key == "tool_choice") && message.contains(key))
            })
    }
}

impl SummaryModel for Session {
    fn generate(
        &self,
        system: &str,
        input: &str,
        schema: Value,
        _context: usize,
        output: usize,
        cancel: &AtomicBool,
    ) -> AppResult<String> {
        let mut structured = true;
        let mut legacy_limit = false;
        let mut rate_retry = false;
        loop {
            let mut body = self.body(system, input, &schema, output, structured);
            if legacy_limit {
                body.as_object_mut()
                    .unwrap()
                    .remove("max_completion_tokens");
                body["max_tokens"] = json!(output);
            }
            let response = self.send(&body, cancel)?;
            if response.status == 429 && !rate_retry && !response.is_billing_error() {
                let delay = response.retry_after.unwrap_or(Duration::from_secs(1));
                if delay <= Duration::from_secs(120) {
                    rate_retry = true;
                    wait_to_retry(delay, cancel)?;
                    continue;
                }
            }
            if self.input.provider == Provider::OpenAi
                && !legacy_limit
                && response.rejects_setting(&["max_completion_tokens"])
            {
                legacy_limit = true;
                continue;
            }
            if structured
                && response.rejects_setting(&[
                    "response_format",
                    "json_schema",
                    "tools",
                    "tool_choice",
                ])
            {
                structured = false;
                continue;
            }
            return parse_response(self.input.provider, response, structured);
        }
    }
}

fn invalid_response() -> AppError {
    AppError::coded("CLOUD_RESPONSE", "雲端模型未傳回有效的摘要 JSON")
}

fn timeout_error() -> AppError {
    AppError::coded("CLOUD_TIMEOUT", "雲端摘要逾時，可以重試")
}

fn network_error() -> AppError {
    AppError::coded("CLOUD_NETWORK", "無法完成與雲端服務的連線，可以重試")
}

fn transport_error(error: ureq::Error) -> AppError {
    if matches!(error, ureq::Error::Timeout(_)) {
        timeout_error()
    } else {
        network_error()
    }
}

fn billing(code: Option<&str>) -> bool {
    matches!(
        code,
        Some(
            "insufficient_quota"
                | "billing_hard_limit_reached"
                | "billing_not_active"
                | "credit_balance_too_low"
        )
    )
}

fn filtered() -> AppError {
    AppError::coded(
        "CLOUD_CONTENT_FILTER",
        "雲端服務的安全篩選拒絕了內容，可改用本機模型",
    )
}

fn truncated() -> AppError {
    AppError::coded("CLOUD_TRUNCATED", "雲端摘要已被截斷，請檢查模型的輸出上限")
}

fn parse_response(
    provider: Provider,
    response: WireResponse,
    structured: bool,
) -> AppResult<String> {
    let error = response.error_code();
    if response.is_billing_error() {
        return Err(AppError::coded(
            "CLOUD_QUOTA",
            "服務的額度不足或帳單未啟用，請在供應商帳戶確認",
        ));
    }
    if matches!(
        error.map(str::to_ascii_lowercase).as_deref(),
        Some("content_filter" | "content_policy_violation" | "responsibleaipolicyviolation")
    ) {
        return Err(filtered());
    }
    match response.status {
        200..=299 => {}
        401 | 403 => return Err(authenticate_error()),
        429 => {
            return Err(AppError::coded(
                "CLOUD_RATE_LIMIT",
                "雲端服務請求過多，請稍後再試",
            ));
        }
        status => {
            return Err(AppError::coded(
                "CLOUD_HTTP",
                format!("雲端服務回應錯誤（HTTP {status}）"),
            ));
        }
    }
    let data = response.data.ok_or_else(invalid_response)?;
    match provider {
        Provider::OpenAi => {
            let choice = data.pointer("/choices/0").ok_or_else(invalid_response)?;
            if choice
                .pointer("/message/refusal")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty())
            {
                return Err(filtered());
            }
            match choice.get("finish_reason").and_then(Value::as_str) {
                Some("length") => return Err(truncated()),
                Some("content_filter") => return Err(filtered()),
                Some("stop") => {}
                _ => return Err(invalid_response()),
            }
            choice
                .pointer("/message/content")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(clean_json_text)
                .ok_or_else(invalid_response)
        }
        Provider::Anthropic => {
            let reason = data.get("stop_reason").and_then(Value::as_str);
            match reason {
                Some("max_tokens" | "model_context_window_exceeded") => return Err(truncated()),
                Some("refusal") => return Err(filtered()),
                Some("tool_use") if structured => {}
                Some("end_turn") if !structured => {}
                _ => return Err(invalid_response()),
            }
            let blocks = data
                .get("content")
                .and_then(Value::as_array)
                .ok_or_else(invalid_response)?;
            if structured {
                return blocks
                    .iter()
                    .find(|b| b["type"] == "tool_use" && b["name"] == TOOL_NAME)
                    .and_then(|b| b.get("input"))
                    .filter(|v| v.is_object())
                    .map(Value::to_string)
                    .ok_or_else(invalid_response);
            }
            let text: String = blocks
                .iter()
                .filter(|b| b["type"] == "text")
                .filter_map(|b| b["text"].as_str())
                .collect();
            if text.trim().is_empty() {
                Err(invalid_response())
            } else {
                Ok(clean_json_text(&text))
            }
        }
    }
}

fn clean_json_text(text: &str) -> String {
    let trimmed = text.trim();
    trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .and_then(|s| s.strip_suffix("```"))
        .map_or(trimmed, str::trim)
        .to_owned()
}

#[cfg(test)]
pub(crate) mod tests;
