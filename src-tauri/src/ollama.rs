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
