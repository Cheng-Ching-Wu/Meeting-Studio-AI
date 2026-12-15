//! Ollama provider (local only). This module only talks to 127.0.0.1; meeting
//! data never leaves the machine through it.

use std::io::{BufRead, BufReader, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::error::{AppError, AppResult};
use crate::jobs::{self, JobContext, JobHandler};
use crate::models::catalog::{self, CatalogEntry, ModelKind, Provider};

pub const BASE_URL: &str = "http://127.0.0.1:11434";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase", tag = "state")]
pub enum OllamaStatus {
    /// Server answered.
    Running { version: String, models: Vec<OllamaModel> },
    /// Nothing is listening (not installed or not started).
    NotRunning { message: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OllamaModel {
    pub name: String,
    pub size: u64,
    #[serde(default)]
    pub details: Option<OllamaModelDetails>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OllamaModelDetails {
    #[serde(default)]
    pub parameter_size: Option<String>,
    #[serde(default)]
    pub quantization_level: Option<String>,
}

#[derive(Deserialize)]
struct VersionResp {
    version: String,
}

#[derive(Deserialize)]
struct TagsResp {
    models: Vec<OllamaModel>,
}

fn agent() -> ureq::Agent {
    local_agent(Some(Duration::from_secs(3)))
}

fn local_agent(timeout: Option<Duration>) -> ureq::Agent {
    ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(3)))
        .timeout_global(timeout)
        .build()
        .into()
}

pub fn status() -> OllamaStatus {
    let a = agent();
    let version = match a.get(format!("{BASE_URL}/api/version")).call() {
        Ok(mut r) if r.status().is_success() => match r.body_mut().read_json::<VersionResp>() {
            Ok(v) => v.version,
            Err(e) => return OllamaStatus::NotRunning { message: format!("Ollama 回應格式無法辨識：{e}") },
        },
        _ => {
            return OllamaStatus::NotRunning { message: "無法連線到 Ollama（127.0.0.1:11434），請確認已安裝並啟動".into() };
        }
    };
    let models = a
        .get(format!("{BASE_URL}/api/tags"))
        .call()
        .ok()
        .filter(|r| r.status().is_success())
        .and_then(|mut r| r.body_mut().read_json::<TagsResp>().ok())
        .map(|t| t.models)
        .unwrap_or_default();
    OllamaStatus::Running { version, models }
}

pub fn summary_model(id: &str) -> AppResult<&'static CatalogEntry> {
    catalog::find(id)
        .filter(|entry| entry.kind == ModelKind::Summary && entry.provider == Provider::Ollama)
        .ok_or_else(|| AppError::InvalidInput("請選擇 Ollama 摘要模型".into()))
}

#[derive(Deserialize)]
struct ModelInfo {
    remote_host: Option<String>,
    remote_model: Option<String>,
    details: Option<LocalModelDetails>,
}

#[derive(Deserialize)]
struct LocalModelDetails {
    format: Option<String>,
}

fn check_local_model(name: &str) -> AppResult<()> {
    let mut response = agent()
        .post(format!("{BASE_URL}/api/show"))
        .send_json(json!({ "model": name }))
        .map_err(|_| AppError::coded("OLLAMA_UNAVAILABLE", "無法連線到 Ollama，請確認已啟動"))?;
    check_response(response.status().as_u16())?;
    let model: ModelInfo = response.body_mut().read_json().map_err(|_| invalid_response())?;
    if [model.remote_host, model.remote_model].into_iter().flatten().any(|field| !field.is_empty())
        || model.details.and_then(|details| details.format).as_deref() != Some("gguf")
    {
        return Err(AppError::coded("OLLAMA_REMOTE_MODEL", "請選擇已安裝的本機 Ollama 模型"));
    }
    Ok(())
}

fn check_response(status: u16) -> AppResult<()> {
    match status {
        200 => Ok(()),
        404 => Err(AppError::coded("OLLAMA_MODEL_MISSING", "Ollama 找不到這個模型，請確認模型已安裝")),
        _ => Err(AppError::coded("OLLAMA_ERROR", format!("Ollama 回應錯誤（HTTP {status}）"))),
    }
}

pub(crate) fn invalid_response() -> AppError {
    AppError::coded("OLLAMA_RESPONSE", "Ollama 未傳回完整的生成結果")
}

#[derive(Deserialize)]
struct ChatChunk {
    #[serde(default)]
    done: bool,
    done_reason: Option<String>,
    message: Option<ChatMessage>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct ChatMessage {
    #[serde(default)]
    content: String,
}

fn read_chat(reader: impl Read, cancel: &AtomicBool) -> AppResult<String> {
    let mut text = String::new();
    // Bound the response, including any thinking output or malformed lines.
    for line in BufReader::new(reader.take(1024 * 1024)).lines() {
        if cancel.load(Ordering::Relaxed) {
            return Err(jobs::cancelled());
        }
        let line = line.map_err(|e| {
            if e.kind() == std::io::ErrorKind::TimedOut
                || matches!(e.get_ref().and_then(|inner| inner.downcast_ref::<ureq::Error>()), Some(ureq::Error::Timeout(_)))
            {
                AppError::coded("OLLAMA_TIMEOUT", "Ollama 生成逾時")
            } else {
                AppError::coded("OLLAMA_INTERRUPTED", "與 Ollama 的連線中斷，生成尚未完成")
            }
        })?;
        let chunk: ChatChunk = serde_json::from_str(&line).map_err(|_| invalid_response())?;
        if chunk.error.is_some() {
            return Err(AppError::coded("OLLAMA_ERROR", "Ollama 生成失敗，請確認模型可以在本機載入"));
        }
        if let Some(message) = chunk.message {
            text.push_str(&message.content);
        }
        if chunk.done {
            return if text.trim().is_empty() || chunk.done_reason.as_deref() == Some("length") {
                Err(invalid_response())
            } else {
                Ok(text)
            };
        }
    }
    if cancel.load(Ordering::Relaxed) { Err(jobs::cancelled()) } else { Err(invalid_response()) }
}

struct ChatOptions {
    context: usize,
    output: usize,
    keep_alive: u32,
    timeout: Duration,
}

fn chat(name: &str, system: &str, input: &str, format: serde_json::Value, options: ChatOptions, cancel: &AtomicBool) -> AppResult<String> {
    if cancel.load(Ordering::Relaxed) {
        return Err(jobs::cancelled());
    }
    let client = local_agent(Some(options.timeout));
    let result = client.post(format!("{BASE_URL}/api/chat")).send_json(json!({
        "model": name,
        "messages": [{ "role": "system", "content": system }, { "role": "user", "content": input }],
        "format": format,
        "stream": true,
        "think": false,
        "keep_alive": options.keep_alive,
        "options": { "num_ctx": options.context, "num_predict": options.output, "temperature": 0 }
    }));
    if cancel.load(Ordering::Relaxed) {
        return Err(jobs::cancelled());
    }
    let response = result.map_err(|error| match error {
        ureq::Error::Timeout(_) => AppError::coded("OLLAMA_TIMEOUT", "Ollama 生成逾時"),
        _ => AppError::coded("OLLAMA_UNAVAILABLE", "無法連線到 Ollama，請確認已啟動"),
    })?;
    check_response(response.status().as_u16())?;
    read_chat(response.into_body().into_reader(), cancel)
}

pub(crate) struct SummarySession<'a>(&'a str);

impl<'a> SummarySession<'a> {
    pub fn open(name: &'a str) -> AppResult<Self> {
        check_local_model(name)?;
        Ok(Self(name))
    }
}

impl crate::summaries::SummaryModel for SummarySession<'_> {
    fn generate(&self, system: &str, input: &str, schema: serde_json::Value, context: usize, output: usize, cancel: &AtomicBool) -> AppResult<String> {
        chat(self.0, system, input, schema, ChatOptions {
            context, output, keep_alive: 30, timeout: Duration::from_secs(180),
        }, cancel)
    }
}

impl Drop for SummarySession<'_> {
    fn drop(&mut self) {
        let result = local_agent(Some(Duration::from_secs(5)))
            .post(format!("{BASE_URL}/api/generate"))
            .send_json(json!({ "model": self.0, "keep_alive": 0, "stream": false }));
        if !result.is_ok_and(|response| response.status().is_success()) {
            tracing::warn!(code = "OLLAMA_UNLOAD", "summary model unload did not complete");
        }
    }
}

fn generate_test(name: &str, cancel: &AtomicBool) -> AppResult<()> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct TestSummary {
        summary: String,
    }

    let output = chat(
        name,
        "用一句繁體中文摘要虛構會議紀錄，將這句話填入 JSON 物件的 summary 欄位。",
        "測試會議：團隊決定將展示延到週五，並保留原本的地點。",
        json!({
            "type": "object",
            "properties": { "summary": { "type": "string" } },
            "required": ["summary"],
            "additionalProperties": false
        }),
        ChatOptions { context: 4096, output: 256, keep_alive: 0, timeout: Duration::from_secs(90) },
        cancel,
    )?;
    let parsed: TestSummary = serde_json::from_str(&output).map_err(|_| invalid_response())?;
    if parsed.summary.trim().is_empty() { Err(invalid_response()) } else { Ok(()) }
}

pub struct GenerationTestJob;

impl JobHandler for GenerationTestJob {
    fn run(&self, ctx: &JobContext) -> AppResult<()> {
        let model = summary_model(ctx.model_id.as_deref().unwrap_or_default())?;
        ctx.check_cancelled()?;
        ctx.progress("ollama_check", None);
        check_local_model(model.source)?;
        ctx.check_cancelled()?;
        ctx.progress("ollama_test", None);
        let result = generate_test(model.source, ctx.cancel_flag());
        ctx.check_cancelled()?;
        if result.as_ref().is_err_and(|error| matches!(error.code(), "OLLAMA_INTERRUPTED" | "OLLAMA_RESPONSE")) {
            ctx.progress("ollama_retry", None);
            generate_test(model.source, ctx.cancel_flag())?;
        } else {
            result?;
        }
        ctx.check_cancelled()
    }
}

#[derive(Deserialize)]
struct PullLine {
    #[serde(default)]
    status: String,
    #[serde(default)]
    digest: Option<String>,
    #[serde(default)]
    total: Option<u64>,
    #[serde(default)]
    completed: Option<u64>,
    #[serde(default)]
    error: Option<String>,
}

/// Pull a model through Ollama's API (Ollama itself downloads from its
/// registry and resumes partial layers). Reports (completed, total) bytes
/// summed over layers. Cancelling drops the connection, which stops the pull.
pub fn pull(
    name: &str,
    cancel: &std::sync::atomic::AtomicBool,
    on_progress: &mut dyn FnMut(u64, u64),
) -> Result<(), crate::error::AppError> {
    use std::collections::HashMap;
    use std::io::BufRead;
    use std::sync::atomic::Ordering;

    use crate::error::AppError;

    // No global timeout: a pull can take many minutes. Connecting is local.
    let agent = local_agent(None);
    let resp = agent
        .post(format!("{BASE_URL}/api/pull"))
        .send_json(serde_json::json!({ "model": name, "stream": true }))
        .map_err(|_| AppError::coded("OLLAMA_UNAVAILABLE", "無法連線到 Ollama，請確認已啟動"))?;
    if !resp.status().is_success() {
        return Err(AppError::coded("OLLAMA_ERROR", format!("Ollama 回應錯誤（HTTP {}）", resp.status().as_u16())));
    }
    let mut layers: HashMap<String, (u64, u64)> = HashMap::new();
    let reader = std::io::BufReader::new(resp.into_body().into_reader());
    for line in reader.lines() {
        if cancel.load(Ordering::Relaxed) {
            return Err(AppError::coded("CANCELLED", "已取消"));
        }
        let line = line.map_err(|_| AppError::coded("NETWORK", "與 Ollama 的連線中斷"))?;
        let Ok(msg) = serde_json::from_str::<PullLine>(&line) else { continue };
        if let Some(err) = msg.error {
            tracing::warn!("ollama pull failed: {err}");
            return Err(AppError::coded("OLLAMA_ERROR", format!("Ollama 下載失敗：{err}")));
        }
        if let (Some(d), Some(total)) = (msg.digest, msg.total) {
            layers.insert(d, (msg.completed.unwrap_or(0), total));
            let (done, all) = layers.values().fold((0, 0), |(a, b), (c, t)| (a + c, b + t));
            on_progress(done, all);
        }
        if msg.status == "success" {
            return Ok(());
        }
    }
    Err(AppError::coded("NETWORK", "Ollama 下載未完成"))
}

pub fn delete(name: &str) -> Result<(), crate::error::AppError> {
    use crate::error::AppError;
    let agent = local_agent(Some(Duration::from_secs(30)));
    let resp = agent
        .delete(format!("{BASE_URL}/api/delete"))
        .force_send_body()
        .send_json(serde_json::json!({ "model": name }))
        .map_err(|_| AppError::coded("OLLAMA_UNAVAILABLE", "無法連線到 Ollama，請確認已啟動"))?;
    match resp.status().as_u16() {
        200 | 404 => Ok(()),
        s => Err(AppError::coded("OLLAMA_ERROR", format!("Ollama 刪除失敗（HTTP {s}）"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_requires_a_complete_nonempty_answer() {
        let cancel = AtomicBool::new(false);
        let first = r#"{"message":{"thinking":"hidden","content":"範例"},"done":false}"#;
        let last = r#"{"message":{"content":"摘要"},"done":true,"done_reason":"stop"}"#;
        let response = format!("{first}\n{last}\n");
        assert_eq!(read_chat(response.as_bytes(), &cancel).unwrap(), "範例摘要");
        for invalid in [first, r#"{"done":true}"#, r#"{"message":{"content":"partial"},"done":true,"done_reason":"length"}"#] {
            assert_eq!(read_chat(invalid.as_bytes(), &cancel).unwrap_err().code(), "OLLAMA_RESPONSE");
        }
        assert_eq!(read_chat(response.as_bytes(), &AtomicBool::new(true)).unwrap_err().code(), "CANCELLED");
    }

    #[test]
    fn chat_errors_omit_server_text() {
        let response = br#"{"error":"private response text"}"#;
        let error = read_chat(&response[..], &AtomicBool::new(false)).unwrap_err();
        assert_eq!(error.code(), "OLLAMA_ERROR");
        assert!(!error.to_string().contains("private response text"));
    }

    #[test]
    #[ignore = "requires a running Ollama and an installed catalog model"]
    fn e2e_local_generation() {
        let id = std::env::var("MEETING_STUDIO_OLLAMA_TEST_MODEL").expect("set MEETING_STUDIO_OLLAMA_TEST_MODEL");
        let model = summary_model(&id).unwrap();
        check_local_model(model.source).unwrap();
        generate_test(model.source, &AtomicBool::new(false)).unwrap();
    }
}
