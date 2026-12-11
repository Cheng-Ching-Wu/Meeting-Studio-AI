//! Tauri commands: the only surface the frontend can call. Inputs are
//! validated here; heavy work runs off the async runtime.

use serde::Serialize;
use serde_json::Value;
use tauri::State;

use crate::db::{self, settings};
use crate::error::{AppError, AppResult};
use crate::hardware::{self, HardwareReport, ResourceUsage};
use crate::ollama::{self, OllamaStatus};
use crate::state::AppState;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub version: &'static str,
    pub schema_version: i64,
    pub data_dir: String,
    pub database: String,
}

#[tauri::command]
pub fn app_info(state: State<'_, AppState>) -> AppInfo {
    AppInfo {
        version: env!("CARGO_PKG_VERSION"),
        schema_version: db::SCHEMA_VERSION,
        data_dir: state.paths.data_dir.display().to_string(),
        database: state.paths.database.display().to_string(),
    }
}

/// Full hardware detection (WMI is slow-ish: run on a blocking thread).
/// The latest report is cached so other services can use it without re-probing.
#[tauri::command]
pub async fn hardware_detect(state: State<'_, AppState>) -> AppResult<HardwareReport> {
    let report = tauri::async_runtime::spawn_blocking(hardware::detect)
        .await
        .map_err(|e| AppError::Internal(format!("硬體偵測中斷：{e}")))?;
    if let Ok(mut slot) = state.hardware.write() {
        *slot = Some(report.clone());
    }
    Ok(report)
}

#[tauri::command]
pub async fn hardware_usage() -> AppResult<ResourceUsage> {
    tauri::async_runtime::spawn_blocking(hardware::usage)
        .await
        .map_err(|e| AppError::Internal(format!("資源讀取中斷：{e}")))
}

#[tauri::command]
pub fn settings_get_all(state: State<'_, AppState>) -> AppResult<serde_json::Map<String, Value>> {
    state.db.with(|c| settings::get_all(c))
}

#[tauri::command]
pub fn settings_set(state: State<'_, AppState>, key: String, value: Value) -> AppResult<()> {
    state.db.with(|c| settings::set(c, &key, &value))
}

#[tauri::command]
pub async fn ollama_status() -> AppResult<OllamaStatus> {
    tauri::async_runtime::spawn_blocking(ollama::status)
        .await
        .map_err(|e| AppError::Internal(format!("Ollama 狀態查詢中斷：{e}")))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OverviewStats {
    pub meeting_count: i64,
    pub total_duration_ms: i64,
    pub active_jobs: i64,
    pub summarized_count: i64,
}

/// Every number comes from the database; an empty database shows zeros.
#[tauri::command]
pub fn overview_stats(state: State<'_, AppState>) -> AppResult<OverviewStats> {
    state.db.with(|c| {
        Ok(c.query_row(
            "SELECT
               (SELECT count(*) FROM meetings WHERE is_archived = 0),
               (SELECT COALESCE(sum(duration_ms), 0) FROM meetings WHERE is_archived = 0),
               (SELECT count(*) FROM processing_jobs WHERE status IN ('queued','running')),
               (SELECT count(*) FROM meetings WHERE is_archived = 0 AND summary_status = 'done')",
            [],
            |r| {
                Ok(OverviewStats {
                    meeting_count: r.get(0)?,
                    total_duration_ms: r.get(1)?,
                    active_jobs: r.get(2)?,
                    summarized_count: r.get(3)?,
                })
            },
        )?)
    })
}
