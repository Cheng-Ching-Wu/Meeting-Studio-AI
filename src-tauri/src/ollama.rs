//! Ollama provider (local only). This module only talks to 127.0.0.1; meeting
//! data never leaves the machine through it.

use std::time::Duration;

use serde::{Deserialize, Serialize};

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
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(3))).build().into()
}

pub fn status() -> OllamaStatus {
    let a = agent();
    let version = match a.get(format!("{BASE_URL}/api/version")).call() {
        Ok(mut r) => match r.body_mut().read_json::<VersionResp>() {
            Ok(v) => v.version,
            Err(e) => return OllamaStatus::NotRunning { message: format!("Ollama 回應格式無法辨識：{e}") },
        },
        Err(e) => {
            tracing::debug!("ollama not reachable: {e}");
            return OllamaStatus::NotRunning { message: "無法連線到 Ollama（127.0.0.1:11434），請確認已安裝並啟動".into() };
        }
    };
    let models = a
        .get(format!("{BASE_URL}/api/tags"))
        .call()
        .ok()
        .and_then(|mut r| r.body_mut().read_json::<TagsResp>().ok())
        .map(|t| t.models)
        .unwrap_or_default();
    OllamaStatus::Running { version, models }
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
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(3)))
        .http_status_as_error(false)
        .build()
        .into();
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
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .http_status_as_error(false)
        .build()
        .into();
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
