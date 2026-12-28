//! Tauri commands: the only surface the frontend can call. Inputs are
//! validated here; heavy work runs off the async runtime.

use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_opener::OpenerExt;

use crate::credentials;
use crate::db::{self, settings};
use crate::engine::{EngineInfo, EngineState, ProbeReport};
use crate::ffmpeg::{self, FfmpegStatus};
use crate::backup::{self, BackupInfo, BackupRequest, RestoreResult};
use crate::error::{AppError, AppResult};
use crate::overview::{self, OverviewStats};
use crate::audio_export::{self, AudioExportOptions, AudioExportRequest, Content};
use crate::export::template::{Template as ExportTemplate, TemplateInput as ExportTemplateInput};
use crate::export::{self, ExportOptions, ExportPreview, ExportRequest};
use crate::hardware::{self, HardwareReport, ResourceUsage};
use crate::jobs::{JobKind, JobView};
use crate::meetings::library::{self, LibraryPage, LibraryQuery, TagCount};
use crate::meetings::manage::{self, DeletePlan, DeleteReport, MeetingUpdate};
use crate::meetings::retranscribe::{self, RetranscribeApply, RetranscribePreview};
use crate::meetings::segments::{self, SegmentsReplace};
use crate::meetings::speakers::{self, SegmentSpeaker, SpeakerMerge, SpeakerUpdate};
use crate::meetings::versions::{self, DictionaryApply, DictionaryPreview, VersionSummary};
use crate::meetings::view::{self, MeetingDetail, MeetingSummary, Peaks, SegmentEdit, SpeakerView, TranscriptView};
use crate::meetings::{self, AudioInspection, ImportRequest, SpeakerHint};
use crate::models::ModelView;
use crate::ollama::{self, OllamaStatus};
use crate::recording::capture::{self as rec_capture, DeviceChoice, DeviceList};
use crate::recording::manager::{MonitorFailure, RecordingView, StartRequest, StopReport};
use crate::recording::store::{self as rec_store, SessionInfo};
use crate::location::{self, MovePreview, MoveResult};
use crate::state::{AppState, RecoveryState};
use crate::summaries::{self, PreviewRequest, PreviewView, SectionEdit, SummaryRequest, SummaryVersion, SummaryView};
use crate::templates::{self, Template, TemplateInput};
use crate::vocabulary::{self, Dictionary, EntryInput, ImportReport};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub version: &'static str,
    pub schema_version: i64,
    pub data_dir: String,
    pub database: String,
    pub meetings_dir: String,
    pub models_dir: String,
    pub logs_dir: String,
    /// Free space on the data folder's drive, if it can be read.
    pub data_free_bytes: Option<u64>,
}

#[tauri::command]
pub fn app_info(state: State<'_, AppState>) -> AppInfo {
    AppInfo {
        version: env!("CARGO_PKG_VERSION"),
        schema_version: db::SCHEMA_VERSION,
        data_dir: state.paths.data_dir.display().to_string(),
        database: state.paths.database.display().to_string(),
        meetings_dir: state.paths.meetings_dir.display().to_string(),
        models_dir: state.paths.models_dir.display().to_string(),
        logs_dir: state.paths.logs_dir.display().to_string(),
        data_free_bytes: hardware::free_space(&state.paths.data_dir),
    }
}

/// Open one of the app's own folders in Explorer. Only these fixed folders:
/// the frontend never passes a path.
#[tauri::command]
pub fn open_folder(app: AppHandle, state: State<'_, AppState>, which: String) -> AppResult<()> {
    let p = &state.paths;
    let dir = match which.as_str() {
        "data" => &p.data_dir,
        "meetings" => &p.meetings_dir,
        "models" => &p.models_dir,
        "logs" => &p.logs_dir,
        _ => return Err(AppError::InvalidInput(format!("不支援的資料夾：{which}"))),
    };
    app.opener().open_path(dir.display().to_string(), None::<&str>).map_err(|e| {
        tracing::warn!("open folder failed: {e}");
        AppError::Internal("無法開啟資料夾".into())
    })
}

#[tauri::command]
pub async fn ffmpeg_status(app: AppHandle) -> AppResult<FfmpegStatus> {
    let resources = app.path().resource_dir().ok();
    blocking("FFmpeg 檢查", move || Ok(ffmpeg::status(resources.as_deref()))).await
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

#[tauri::command]
pub async fn ollama_generation_test(state: State<'_, AppState>, id: String) -> AppResult<JobView> {
    let queue = state.jobs.clone();
    blocking("Ollama 摘要生成測試", move || {
        ollama::summary_model(&id)?;
        queue.enqueue(JobKind::Summarize, None, Some(&id), &Value::Null)
    })
    .await
}

/// Counts from the database, sizes from the data folder (F-13).
#[tauri::command]
pub async fn overview_stats(state: State<'_, AppState>) -> AppResult<OverviewStats> {
    let (db, paths) = (state.db.clone(), state.paths.clone());
    blocking("總覽統計", move || {
        let month = chrono::Local::now().format("%Y-%m").to_string();
        let counts = db.with(|c| overview::counts(c, &month))?;
        Ok(OverviewStats { counts, storage: overview::storage(&paths) })
    })
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineStatus {
    pub engine: EngineState,
    /// Result of the last compatibility probe in this session, if any.
    pub probe: Option<ProbeReport>,
}

#[tauri::command]
pub fn engine_status(state: State<'_, AppState>) -> EngineStatus {
    EngineStatus { engine: state.engine.state(), probe: state.engine.last_probe() }
}

#[tauri::command]
pub async fn engine_restart(state: State<'_, AppState>) -> AppResult<EngineInfo> {
    let engine = state.engine.clone();
    tauri::async_runtime::spawn_blocking(move || engine.restart())
        .await
        .map_err(|e| AppError::Internal(format!("AI 引擎重新啟動中斷：{e}")))?
}

#[tauri::command]
pub fn engine_setup_status(state: State<'_, AppState>) -> crate::engine::setup::SetupState {
    state.engine_setup.state()
}

/// Download and install the engine runtime (progress as `engine://setup`).
#[tauri::command]
pub fn engine_setup_start(state: State<'_, AppState>) -> AppResult<()> {
    state.engine_setup.start()
}

#[tauri::command]
pub fn engine_setup_cancel(state: State<'_, AppState>) {
    state.engine_setup.cancel();
}

/// Run real work on each device to see what this machine can do (seconds).
#[tauri::command]
pub async fn engine_probe(state: State<'_, AppState>) -> AppResult<ProbeReport> {
    let engine = state.engine.clone();
    tauri::async_runtime::spawn_blocking(move || engine.probe())
        .await
        .map_err(|e| AppError::Internal(format!("相容性測試中斷：{e}")))?
}

async fn blocking<T: Send + 'static>(what: &str, f: impl FnOnce() -> AppResult<T> + Send + 'static) -> AppResult<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| AppError::Internal(format!("{what}中斷：{e}")))?
}

#[tauri::command]
pub async fn models_list(state: State<'_, AppState>) -> AppResult<Vec<ModelView>> {
    let models = state.models.clone();
    let jobs = state.jobs.clone();
    blocking("模型清單讀取", move || {
        let ollama = ollama::status();
        let busy = jobs.busy_models(JobKind::ModelDownload)?;
        models.list(Some(&ollama), &busy)
    })
    .await
}

/// Queue a download. A paused, failed or interrupted download of the same
/// model is resumed (same job, files already on disk are kept).
#[tauri::command]
pub fn model_download(state: State<'_, AppState>, id: String) -> AppResult<JobView> {
    state.models.check_downloadable(&id)?;
    let job = match state.jobs.latest_for_model(JobKind::ModelDownload, &id)? {
        Some(j) if matches!(j.status.as_str(), "queued" | "running") => {
            return Err(AppError::coded("BUSY", "此模型已在下載佇列中"));
        }
        Some(j) if matches!(j.status.as_str(), "interrupted" | "failed" | "cancelled") => {
            state.jobs.retry(&j.id)?;
            state.jobs.get(&j.id)?
        }
        _ => state.jobs.enqueue(JobKind::ModelDownload, None, Some(&id), &Value::Null)?,
    };
    state.models.mark_downloading(&id);
    Ok(job)
}

#[tauri::command]
pub fn model_cancel(state: State<'_, AppState>, id: String) -> AppResult<()> {
    match state.jobs.latest_for_model(JobKind::ModelDownload, &id)? {
        Some(j) if matches!(j.status.as_str(), "queued" | "running") => state.jobs.cancel(&j.id),
        _ => Err(AppError::InvalidInput("此模型沒有進行中的下載".into())),
    }
}

#[tauri::command]
pub async fn model_delete(state: State<'_, AppState>, id: String) -> AppResult<()> {
    let models = state.models.clone();
    let jobs = state.jobs.clone();
    blocking("模型刪除", move || {
        let downloading = jobs.busy_models(JobKind::ModelDownload)?.contains(&id);
        models.delete(&id, downloading)
    })
    .await
}

#[tauri::command]
pub async fn model_verify(state: State<'_, AppState>, id: String) -> AppResult<()> {
    let models = state.models.clone();
    blocking("模型校驗", move || models.verify(&id)).await
}

#[tauri::command]
pub fn model_set_default(state: State<'_, AppState>, id: String) -> AppResult<()> {
    state.models.set_default(&id)
}

/// Load the model in the engine and run it on a few seconds of synthetic
/// audio. The result is stored with the model.
#[tauri::command]
pub async fn model_load_test(state: State<'_, AppState>, id: String, device: String) -> AppResult<Value> {
    let models = state.models.clone();
    let engine = state.engine.clone();
    blocking("載入測試", move || {
        let params = models.load_test_params(&id, &device)?;
        let result = engine.request("load_test", params, crate::engine::LOAD_TEST_TIMEOUT, &mut |_, _| {})?;
        models.save_load_test(&id, &result)?;
        Ok(result)
    })
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HfTokenStatus {
    pub configured: bool,
}

/// Whether a token is stored. The token itself never leaves the backend.
#[tauri::command]
pub fn hf_token_status() -> AppResult<HfTokenStatus> {
    Ok(HfTokenStatus { configured: credentials::hf_token()?.is_some() })
}

/// Check the token with Hugging Face, then store it. Returns the account name.
#[tauri::command]
pub async fn hf_token_set(state: State<'_, AppState>, token: String) -> AppResult<String> {
    let token = token.trim().to_string();
    if !credentials::looks_like_hf_token(&token) {
        return Err(AppError::coded("HF_TOKEN_FORMAT", "Token 格式不正確，應以 hf_ 開頭"));
    }
    let models = state.models.clone();
    blocking("Token 驗證", move || {
        let name = models.hf().whoami(&token).map_err(|e| match e {
            crate::models::hf::HfError::Unauthorized | crate::models::hf::HfError::TokenRequired => {
                AppError::coded("HF_TOKEN_INVALID", "Hugging Face 拒絕此 Token，請確認是否複製完整或已被撤銷")
            }
            crate::models::hf::HfError::Network(_) => AppError::coded("NETWORK", "無法連線到 Hugging Face，請檢查網路"),
            other => AppError::coded(other.code(), other.to_string()),
        })?;
        credentials::set_hf_token(&token)?;
        tracing::info!("hugging face token stored");
        Ok(name)
    })
    .await
}

#[tauri::command]
pub fn hf_token_delete() -> AppResult<()> {
    credentials::delete_hf_token()?;
    tracing::info!("hugging face token removed");
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAsrProviderView {
    pub id: &'static str,
    pub name: &'static str,
    pub has_key: bool,
    pub price: crate::cloud_asr::pricing::Price,
    /// Separates speakers (the OpenAI-compatible endpoint does not).
    pub diarization: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAsrStatus {
    /// Whether new transcriptions run in the cloud (`processing.mode`).
    pub cloud: bool,
    pub provider: &'static str,
    pub providers: Vec<CloudAsrProviderView>,
    /// `"first"` or `"always"` (`cloud_asr.confirm`).
    pub confirm: String,
    /// The first upload has been confirmed.
    pub confirmed: bool,
    /// The dictionary has terms that are sent as key terms (priced extra).
    pub keyterms: bool,
    /// Finished recordings are transcribed on their own (`recording.auto_transcribe`).
    pub auto_transcribe: bool,
    /// The language used for automatic transcription of recordings.
    pub recording_language: String,
    /// The user agreed that those recordings upload without asking.
    pub auto_consent: bool,
    /// The OpenAI-compatible endpoint's settings, once entered.
    pub compat: Option<crate::cloud_asr::CompatConfig>,
}

/// Cloud transcription setup. Keys never leave the backend.
#[tauri::command]
pub fn cloud_asr_status(state: State<'_, AppState>) -> AppResult<CloudAsrStatus> {
    use crate::cloud_asr::{self, pricing, AUTO_CONSENT_KEY, AUTO_TRANSCRIBE_KEY, CONFIRMED_KEY, CONFIRM_KEY};
    let (cloud, provider, confirm, confirmed, keyterms, auto_transcribe, recording_language, auto_consent, compat, prices) =
        state.db.with(|c| {
            let text = |key| Ok::<_, AppError>(settings::get(c, key)?.and_then(|v| v.as_str().map(str::to_string)));
            let flag = |key| Ok::<_, AppError>(settings::get(c, key)?.and_then(|v| v.as_bool()).unwrap_or(false));
            Ok((
                cloud_asr::cloud_selected(c)?,
                cloud_asr::selected_provider(c)?,
                text(CONFIRM_KEY)?.filter(|v| v == "always").unwrap_or_else(|| "first".into()),
                flag(CONFIRMED_KEY)?,
                !Dictionary::load(c)?.prompt_terms.is_empty(),
                flag(AUTO_TRANSCRIBE_KEY)?,
                crate::recording::finalize::default_language(c)?,
                flag(AUTO_CONSENT_KEY)?,
                cloud_asr::compat_config(c)?,
                cloud_asr::ProviderId::ALL.iter().map(|p| pricing::price_for(c, *p)).collect::<AppResult<Vec<_>>>()?,
            ))
        })?;
    let providers = cloud_asr::ProviderId::ALL
        .iter()
        .zip(prices)
        .map(|(p, price)| {
            Ok(CloudAsrProviderView { id: p.as_str(), name: p.name(), has_key: cloud_asr::has_key(*p)?, price, diarization: p.diarization() })
        })
        .collect::<AppResult<Vec<_>>>()?;
    Ok(CloudAsrStatus {
        cloud, provider: provider.as_str(), providers, confirm, confirmed, keyterms, auto_transcribe, recording_language, auto_consent, compat,
    })
}

/// Check a key with the provider, then store it.
#[tauri::command]
pub async fn cloud_asr_set_key(state: State<'_, AppState>, provider: String, key: String) -> AppResult<()> {
    let provider = crate::cloud_asr::ProviderId::parse(&provider)?;
    let db = state.db.clone();
    blocking("金鑰驗證", move || {
        let key = key.trim().to_string();
        let compat = db.with(|c| crate::cloud_asr::compat_config(c))?;
        crate::cloud_asr::open_with_key(provider, &key, std::time::Duration::from_secs(30), compat.as_ref())?.test()?;
        credentials::set_asr_key(provider.as_str(), &key)?;
        tracing::info!(provider = provider.as_str(), "cloud transcription key stored");
        Ok(())
    })
    .await
}

/// Check the stored key with the provider.
#[tauri::command]
pub async fn cloud_asr_test(state: State<'_, AppState>, provider: String) -> AppResult<()> {
    let provider = crate::cloud_asr::ProviderId::parse(&provider)?;
    let db = state.db.clone();
    blocking("連線測試", move || {
        let compat = db.with(|c| crate::cloud_asr::compat_config(c))?;
        crate::cloud_asr::open(provider, std::time::Duration::from_secs(30), compat.as_ref())?.test()
    })
    .await
}

/// Store the OpenAI-compatible endpoint's settings, once they are valid.
#[tauri::command]
pub fn cloud_asr_set_compat(state: State<'_, AppState>, config: crate::cloud_asr::CompatConfig) -> AppResult<()> {
    config.validate()?;
    let config = crate::cloud_asr::CompatConfig { endpoint: config.base(), model: config.model.trim().to_string(), ..config };
    let value = serde_json::to_value(&config).map_err(|e| AppError::Internal(e.to_string()))?;
    state.db.with(|c| settings::set(c, crate::cloud_asr::COMPAT_KEY, &value))
}

#[tauri::command]
pub fn cloud_asr_delete_key(provider: String) -> AppResult<()> {
    let provider = crate::cloud_asr::ProviderId::parse(&provider)?;
    credentials::delete_asr_key(provider.as_str())?;
    tracing::info!(provider = provider.as_str(), "cloud transcription key removed");
    Ok(())
}

#[tauri::command]
pub fn jobs_list(state: State<'_, AppState>) -> AppResult<Vec<JobView>> {
    state.jobs.list()
}

#[tauri::command]
pub fn job_cancel(state: State<'_, AppState>, id: String) -> AppResult<()> {
    state.jobs.cancel(&id)
}

#[tauri::command]
pub fn job_retry(state: State<'_, AppState>, id: String) -> AppResult<()> {
    let job = state.jobs.get(&id)?;
    if job.kind == JobKind::ModelDownload {
        if let Some(model) = &job.model_id {
            state.models.check_downloadable(model)?;
            state.jobs.retry(&id)?;
            state.models.mark_downloading(model);
            return Ok(());
        }
    }
    state.jobs.retry(&id)
}

#[tauri::command]
pub fn job_dismiss(state: State<'_, AppState>, id: String) -> AppResult<()> {
    state.jobs.dismiss(&id)
}

/// Remove all succeeded, failed and cancelled jobs from the list.
#[tauri::command]
pub fn jobs_dismiss_finished(state: State<'_, AppState>) -> AppResult<usize> {
    state.jobs.dismiss_finished()
}

/// Read a file the user picked (format, length, duplicates) before import.
/// Only reads the file.
#[tauri::command]
pub async fn audio_inspect(app: AppHandle, state: State<'_, AppState>, path: String) -> AppResult<AudioInspection> {
    let resources = app.path().resource_dir().ok();
    let db = state.db.clone();
    blocking("音訊檢查", move || {
        let ffmpeg = ffmpeg::require(resources.as_deref())?;
        meetings::inspect(&ffmpeg, &db, std::path::Path::new(&path))
    })
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    pub meeting_id: String,
    pub job: JobView,
}

/// Create a meeting from an audio file and queue its transcription.
#[tauri::command]
pub async fn meeting_import(app: AppHandle, state: State<'_, AppState>, mut request: ImportRequest) -> AppResult<ImportResult> {
    let resources = app.path().resource_dir().ok();
    let (db, paths, jobs) = (state.db.clone(), state.paths.clone(), state.jobs.clone());
    blocking("匯入", move || {
        if let Some(options) = request.options.auto_summary.as_mut() {
            db.with(|c| options.prepare_auto(c))?;
        }
        let ffmpeg = ffmpeg::require(resources.as_deref())?;
        let meeting_id = meetings::import(&paths, &ffmpeg, &db, &request)?;
        let params = serde_json::to_value(&request.options).map_err(|e| AppError::Internal(e.to_string()))?;
        match jobs.enqueue(JobKind::Transcribe, Some(&meeting_id), None, &params) {
            Ok(job) => Ok(ImportResult { meeting_id, job }),
            Err(e) => {
                let _ = db.with(|c| meetings::store::settle_status(c, &meeting_id, true));
                Err(e)
            }
        }
    })
    .await
}

/// Queue an import that creates one meeting from several sequential files.
#[tauri::command]
pub async fn meeting_import_parts(
    app: AppHandle,
    state: State<'_, AppState>,
    mut request: meetings::import_parts::ImportPartsRequest,
) -> AppResult<JobView> {
    let resources = app.path().resource_dir().ok();
    let (db, paths, jobs) = (state.db.clone(), state.paths.clone(), state.jobs.clone());
    blocking("匯入多個音檔", move || {
        if let Some(summary) = request.options.auto_summary.as_mut() {
            db.with(|c| summary.prepare_auto(c))?;
        }
        let ffmpeg = ffmpeg::require(resources.as_deref())?;
        meetings::import_parts::enqueue(&paths, &ffmpeg, &db, &jobs, request)
    })
    .await
}

/// Queue recognition of a meeting that has no transcript yet (a finished
/// recording waits for this unless automatic recognition is on).
#[tauri::command]
pub async fn meeting_transcribe(
    state: State<'_, AppState>,
    meeting_id: String,
    options: meetings::TranscribeOptions,
) -> AppResult<JobView> {
    let (db, jobs) = (state.db.clone(), state.jobs.clone());
    blocking("排入辨識", move || queue_transcription(&db, &jobs, &meeting_id, options)).await
}

/// After a cloud recognition failed: recognise the meeting on this computer
/// instead, with the failed job's settings.
#[tauri::command]
pub async fn meeting_transcribe_locally(state: State<'_, AppState>, job_id: String) -> AppResult<JobView> {
    let (db, jobs) = (state.db.clone(), state.jobs.clone());
    blocking("改用本機辨識", move || {
        let (meeting_id, params): (String, String) = db
            .with(|c| {
                Ok(rusqlite::OptionalExtension::optional(c.query_row(
                    "SELECT meeting_id, params_json FROM processing_jobs
                     WHERE id = ?1 AND kind = 'transcribe' AND status = 'failed' AND meeting_id IS NOT NULL",
                    [&job_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                ))?)
            })?
            .ok_or_else(|| AppError::NotFound("這個失敗的辨識作業".into()))?;
        let mut options: meetings::TranscribeOptions =
            serde_json::from_str(&params).map_err(|_| AppError::InvalidInput("這個作業的辨識設定無法沿用，請重新開始辨識".into()))?;
        if options.rediarize {
            return Err(AppError::InvalidInput("重跑講者分離的作業不能改用本機辨識".into()));
        }
        options.engine = Some("local".into());
        queue_transcription(&db, &jobs, &meeting_id, options)
    })
    .await
}

fn queue_transcription(
    db: &std::sync::Arc<crate::db::Db>,
    jobs: &std::sync::Arc<crate::jobs::JobQueue>,
    meeting_id: &str,
    mut options: meetings::TranscribeOptions,
) -> AppResult<JobView> {
    {
        if let Some(summary) = options.auto_summary.as_mut() {
            db.with(|c| summary.prepare_auto(c))?;
        }
        options.validate(None)?;
        let claimed = db.with(|c| {
            Ok(c.execute(
                "UPDATE meetings SET transcript_status = 'queued', language = ?2,
                   updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now')
                 WHERE id = ?1 AND transcript_status IN ('none','failed')
                   AND NOT EXISTS (SELECT 1 FROM transcript_versions WHERE meeting_id = ?1)",
                rusqlite::params![meeting_id, options.language],
            )?)
        })?;
        if claimed == 0 {
            return Err(AppError::InvalidInput("這場會議已經有逐字稿或正在辨識".into()));
        }
        let params = serde_json::to_value(&options).map_err(|e| AppError::Internal(e.to_string()))?;
        jobs.enqueue(JobKind::Transcribe, Some(meeting_id), None, &params).inspect_err(|_| {
            let _ = db.with(|c| meetings::store::settle_status(c, meeting_id, false));
        })
    }
}

#[tauri::command]
pub async fn meetings_list(state: State<'_, AppState>, limit: Option<u32>) -> AppResult<Vec<MeetingSummary>> {
    let db = state.db.clone();
    blocking("會議清單讀取", move || db.with(|c| view::list(c, limit.unwrap_or(50)))).await
}

/// The history page: filters, sorting and full-text search (F-10).
#[tauri::command]
pub async fn meetings_search(state: State<'_, AppState>, query: LibraryQuery) -> AppResult<LibraryPage> {
    let db = state.db.clone();
    blocking("會議搜尋", move || db.with(|c| library::search(c, &query))).await
}

#[tauri::command]
pub async fn tags_list(state: State<'_, AppState>) -> AppResult<Vec<TagCount>> {
    let db = state.db.clone();
    blocking("標籤讀取", move || db.with(|c| library::tags(c))).await
}

#[tauri::command]
pub async fn meeting_set_last_tab(state: State<'_, AppState>, meeting_id: String, tab: String) -> AppResult<()> {
    let db = state.db.clone();
    blocking("會議分頁記錄", move || db.with(|c| library::set_last_tab(c, &meeting_id, &tab))).await
}

#[tauri::command]
pub async fn meeting_update(state: State<'_, AppState>, id: String, update: MeetingUpdate) -> AppResult<()> {
    let db = state.db.clone();
    blocking("會議資訊儲存", move || db.with(|c| manage::update(c, &id, &update))).await
}

#[tauri::command]
pub async fn meetings_set_flags(
    state: State<'_, AppState>,
    ids: Vec<String>,
    favorite: Option<bool>,
    archived: Option<bool>,
) -> AppResult<usize> {
    let db = state.db.clone();
    blocking("會議標記", move || db.with(|c| manage::set_flags(c, &ids, favorite, archived))).await
}

#[tauri::command]
pub async fn meetings_add_tags(state: State<'_, AppState>, ids: Vec<String>, tags: Vec<String>) -> AppResult<()> {
    let db = state.db.clone();
    blocking("加入標籤", move || db.with(|c| manage::add_tags(c, &ids, &tags))).await
}

/// Returns the new meeting's id. Audio files are shared with the original.
#[tauri::command]
pub async fn meeting_duplicate(state: State<'_, AppState>, id: String) -> AppResult<String> {
    let db = state.db.clone();
    blocking("複製會議", move || db.with(|c| manage::duplicate(c, &id))).await
}

#[tauri::command]
pub async fn meetings_delete_preview(state: State<'_, AppState>, ids: Vec<String>) -> AppResult<DeletePlan> {
    let (db, paths) = (state.db.clone(), state.paths.clone());
    blocking("刪除前檢查", move || db.with(|c| manage::delete_plan(&paths, c, &ids))).await
}

#[tauri::command]
pub async fn meetings_delete(state: State<'_, AppState>, ids: Vec<String>) -> AppResult<DeleteReport> {
    let (db, paths) = (state.db.clone(), state.paths.clone());
    blocking("刪除會議", move || manage::delete(&paths, &db, &ids)).await
}

#[tauri::command]
pub async fn export_templates_list(state: State<'_, AppState>) -> AppResult<Vec<ExportTemplate>> {
    let db = state.db.clone();
    blocking("匯出範本讀取", move || db.with(|c| export::template::list(c))).await
}

#[tauri::command]
pub async fn export_template_save(state: State<'_, AppState>, id: Option<String>, input: ExportTemplateInput) -> AppResult<ExportTemplate> {
    let db = state.db.clone();
    blocking("匯出範本儲存", move || db.with(|c| export::template::save(c, id.as_deref(), input))).await
}

#[tauri::command]
pub async fn export_template_delete(state: State<'_, AppState>, id: String) -> AppResult<()> {
    let db = state.db.clone();
    blocking("匯出範本刪除", move || db.with(|c| export::template::delete(c, &id))).await
}

#[tauri::command]
pub async fn export_template_set_default(state: State<'_, AppState>, id: String) -> AppResult<()> {
    let db = state.db.clone();
    blocking("匯出範本預設", move || db.with(|c| export::template::set_default(c, &id))).await
}

#[tauri::command]
pub async fn export_template_import(state: State<'_, AppState>, path: String) -> AppResult<ExportTemplate> {
    let db = state.db.clone();
    blocking("匯出範本匯入", move || {
        let input = export::template::read_file(std::path::Path::new(&path))?;
        db.with(|c| export::template::save(c, None, input))
    })
    .await
}

#[tauri::command]
pub async fn export_template_export(state: State<'_, AppState>, id: String, path: String) -> AppResult<()> {
    let db = state.db.clone();
    blocking("匯出範本匯出", move || {
        let template = db.with(|c| export::template::get(c, &id))?;
        export::template::write_template(std::path::Path::new(&path), &template.definition)
    })
    .await
}

/// What the export will contain, with the suggested file name (F-11).
/// Without a meeting, a made-up one shows what a template looks like.
#[tauri::command]
pub async fn export_preview(state: State<'_, AppState>, meeting_id: Option<String>, options: ExportOptions) -> AppResult<ExportPreview> {
    let db = state.db.clone();
    blocking("匯出預覽", move || db.with(|c| export::preview(c, meeting_id.as_deref(), &options))).await
}

/// Queues the export; the path comes from the save dialog.
#[tauri::command]
pub async fn export_start(state: State<'_, AppState>, request: ExportRequest) -> AppResult<JobView> {
    let jobs = state.jobs.clone();
    blocking("匯出", move || {
        request.validate()?;
        let params = serde_json::to_value(&request).map_err(|e| AppError::Internal(e.to_string()))?;
        jobs.enqueue(JobKind::Export, Some(&request.meeting_id), None, &params)
    })
    .await
}

/// Shows a finished export in Explorer. Takes the job, not a path, so only
/// files this app wrote can be revealed.
#[tauri::command]
pub async fn export_reveal(app: AppHandle, state: State<'_, AppState>, job_id: String) -> AppResult<()> {
    let db = state.db.clone();
    let path = blocking("匯出檔案位置", move || {
        db.with(|c| {
            let params: Option<String> = c
                .query_row(
                    "SELECT params_json FROM processing_jobs WHERE id = ?1 AND kind = 'export' AND status = 'succeeded'",
                    [&job_id],
                    |r| r.get(0),
                )
                .map_err(|_| AppError::NotFound("匯出作業".into()))?;
            let params: Value = serde_json::from_str(params.as_deref().unwrap_or_default())
                .map_err(|_| AppError::NotFound("匯出作業".into()))?;
            // Audio saved as separate tracks: open the folder they went to.
            if let Some(audio) = params.get("audio") {
                let request: AudioExportRequest =
                    serde_json::from_value(audio.clone()).map_err(|_| AppError::NotFound("匯出作業".into()))?;
                return Ok((request.path, request.content == Content::Tracks));
            }
            let request: ExportRequest = serde_json::from_value(params).map_err(|_| AppError::NotFound("匯出作業".into()))?;
            Ok((request.path, false))
        })
    })
    .await?;
    let (path, is_folder) = path;
    if !std::path::Path::new(&path).exists() {
        return Err(AppError::NotFound("匯出的檔案（可能已被移動或刪除）".into()));
    }
    let opened = if is_folder {
        app.opener().open_path(&path, None::<&str>)
    } else {
        app.opener().reveal_item_in_dir(&path)
    };
    opened.map_err(|e| {
        tracing::warn!("reveal failed: {e}");
        AppError::Internal("無法開啟檔案所在的資料夾".into())
    })
}

/// The files a meeting's audio can be saved as.
#[tauri::command]
pub async fn audio_export_options(state: State<'_, AppState>, meeting_id: String) -> AppResult<AudioExportOptions> {
    let (db, paths) = (state.db.clone(), state.paths.clone());
    blocking("音檔下載選項", move || db.with(|c| audio_export::options(&paths, c, &meeting_id))).await
}

/// Queues saving the meeting's audio; the path comes from the save or folder dialog.
#[tauri::command]
pub async fn audio_export_start(state: State<'_, AppState>, request: AudioExportRequest) -> AppResult<JobView> {
    let (db, paths, jobs) = (state.db.clone(), state.paths.clone(), state.jobs.clone());
    blocking("下載音檔", move || {
        db.with(|c| audio_export::check(&paths, c, &request))?;
        jobs.enqueue(JobKind::Export, Some(&request.meeting_id), None, &serde_json::json!({ "audio": request }))
    })
    .await
}

#[tauri::command]
pub async fn meeting_get(state: State<'_, AppState>, id: String) -> AppResult<MeetingDetail> {
    let (db, paths) = (state.db.clone(), state.paths.clone());
    blocking("會議讀取", move || db.with(|c| view::detail(&paths, c, &id))).await
}

/// The current transcript version, or null while there is none.
#[tauri::command]
pub async fn transcript_get(state: State<'_, AppState>, meeting_id: String) -> AppResult<Option<TranscriptView>> {
    let db = state.db.clone();
    blocking("逐字稿讀取", move || db.with(|c| view::transcript(c, &meeting_id))).await
}

#[tauri::command]
pub async fn chatgpt_accounts(state: State<'_, AppState>) -> AppResult<Vec<crate::chatgpt::AccountView>> {
    let db = state.db.clone();
    blocking("讀取 ChatGPT 帳號", move || crate::chatgpt::accounts(&db)).await
}

#[tauri::command]
pub async fn chatgpt_sign_in(app: AppHandle, state: State<'_, AppState>, id: Option<String>, consent: bool) -> AppResult<()> {
    let db = state.db.clone();
    blocking("ChatGPT 登入", move || crate::chatgpt::sign_in(&app, &db, id, consent)).await
}

#[tauri::command]
pub fn chatgpt_cancel_sign_in() {
    crate::chatgpt::cancel_sign_in();
}

#[tauri::command]
pub async fn chatgpt_select(state: State<'_, AppState>, id: String) -> AppResult<()> {
    let db = state.db.clone();
    blocking("切換 ChatGPT 帳號", move || crate::chatgpt::select(&db, &id)).await
}

#[tauri::command]
pub async fn chatgpt_sign_out(state: State<'_, AppState>, id: String) -> AppResult<bool> {
    let db = state.db.clone();
    blocking("登出 ChatGPT", move || crate::chatgpt::sign_out(&db, &id)).await
}

#[tauri::command]
pub async fn chatgpt_welcome_seen(state: State<'_, AppState>, id: String) -> AppResult<()> {
    let db = state.db.clone();
    blocking("已讀 ChatGPT 方案提示", move || crate::chatgpt::seen_welcome(&db, &id)).await
}

#[tauri::command]
pub async fn chatgpt_models(state: State<'_, AppState>) -> AppResult<Vec<crate::chatgpt::ModelChoice>> {
    let db = state.db.clone();
    blocking("讀取 ChatGPT 方案模型", move || crate::chatgpt::models(&db)).await
}

#[tauri::command]
pub async fn chatgpt_clear_usage_limit(state: State<'_, AppState>, id: String) -> AppResult<()> {
    let db = state.db.clone();
    blocking("重新開放 ChatGPT 摘要", move || crate::chatgpt::clear_usage_limit(&db, &id)).await
}

#[tauri::command]
pub async fn cloud_models_list(state: State<'_, AppState>) -> AppResult<Vec<crate::cloud_summary::Model>> {
    let db = state.db.clone();
    blocking("讀取雲端模型", move || db.with(|c| crate::cloud_summary::list(c))).await
}

#[tauri::command]
pub async fn cloud_model_save(
    state: State<'_, AppState>, id: Option<String>, input: crate::cloud_summary::ModelInput,
    key: Option<String>, consent: bool,
) -> AppResult<crate::cloud_summary::Model> {
    let db = state.db.clone();
    blocking("儲存雲端模型", move || db.with(|c| crate::cloud_summary::save(c, id.as_deref(), input, key.as_deref(), consent))).await
}

#[tauri::command]
pub async fn cloud_model_delete(state: State<'_, AppState>, id: String) -> AppResult<()> {
    let db = state.db.clone();
    blocking("刪除雲端模型", move || db.with(|c| crate::cloud_summary::delete(c, &id))).await
}

#[tauri::command]
pub async fn cloud_model_list_choices(
    state: State<'_, AppState>, id: Option<String>, input: crate::cloud_summary::ModelInput,
    key: Option<String>,
) -> AppResult<Vec<crate::cloud_summary::ModelChoice>> {
    let db = state.db.clone();
    blocking("讀取模型清單", move || db.with(|c| crate::cloud_summary::list_models(c, id.as_deref(), input, key.as_deref()))).await
}

#[tauri::command]
pub async fn cloud_model_test(state: State<'_, AppState>, id: String) -> AppResult<()> {
    let db = state.db.clone();
    blocking("測試雲端模型", move || {
        let session = db.with(|c| crate::cloud_summary::Session::open(&crate::cloud_summary::find(c, &id)?))?;
        session.test()
    }).await
}

#[tauri::command]
pub async fn summary_cloud_preview(
    state: State<'_, AppState>, request: SummaryRequest, anonymize_speakers: bool,
) -> AppResult<summaries::cloud::Preview> {
    let db = state.db.clone();
    blocking("預覽摘要送出內容", move || db.with(|c| summaries::cloud::preview(c, &request, anonymize_speakers))).await
}

#[tauri::command]
pub async fn summary_generate(
    state: State<'_, AppState>, mut request: SummaryRequest,
    cloud_confirmation: Option<summaries::cloud::Confirmation>,
) -> AppResult<JobView> {
    let jobs = state.jobs.clone();
    let db = state.db.clone();
    blocking("產生摘要", move || {
        if let Some(approval) = cloud_confirmation {
            return summaries::cloud::enqueue(&db, &jobs, request, approval);
        }
        if request.options.model_id.starts_with("cloud-") || request.options.model_id.starts_with("chatgpt:") {
            return Err(summaries::cloud::consent_required());
        }
        ollama::summary_model(&request.options.model_id)?;
        db.with(|c| request.options.freeze_template(c))?;
        jobs.enqueue(JobKind::Summarize, Some(&request.meeting_id), Some(&request.options.model_id), &serde_json::json!(request))
    }).await
}

#[tauri::command]
pub async fn summary_get(state: State<'_, AppState>, meeting_id: String, summary_id: Option<String>) -> AppResult<Option<SummaryView>> {
    let db = state.db.clone();
    blocking("會議摘要讀取", move || db.with(|c| summaries::get(c, &meeting_id, summary_id.as_deref()))).await
}

#[tauri::command]
pub async fn summary_versions(state: State<'_, AppState>, meeting_id: String) -> AppResult<Vec<SummaryVersion>> {
    let db = state.db.clone();
    blocking("摘要版本讀取", move || db.with(|c| summaries::versions(c, &meeting_id))).await
}

#[tauri::command]
pub async fn summary_section_edit(state: State<'_, AppState>, edit: SectionEdit) -> AppResult<()> {
    let db = state.db.clone();
    blocking("摘要區塊儲存", move || db.with(|c| summaries::edit_section(c, &edit))).await
}

#[tauri::command]
pub async fn templates_list(state: State<'_, AppState>) -> AppResult<Vec<Template>> {
    let db = state.db.clone();
    blocking("摘要範本讀取", move || db.with(|c| templates::list(c))).await
}

#[tauri::command]
pub async fn template_save(state: State<'_, AppState>, id: Option<String>, input: TemplateInput) -> AppResult<Template> {
    let db = state.db.clone();
    blocking("摘要範本儲存", move || db.with(|c| templates::save(c, id.as_deref(), input))).await
}

#[tauri::command]
pub async fn template_delete(state: State<'_, AppState>, id: String) -> AppResult<()> {
    let db = state.db.clone();
    blocking("摘要範本刪除", move || db.with(|c| templates::delete(c, &id))).await
}

#[tauri::command]
pub async fn template_set_default(state: State<'_, AppState>, id: String) -> AppResult<()> {
    let db = state.db.clone();
    blocking("摘要範本預設", move || db.with(|c| templates::set_default(c, &id))).await
}

#[tauri::command]
pub async fn template_import(state: State<'_, AppState>, path: String) -> AppResult<Template> {
    let db = state.db.clone();
    blocking("摘要範本匯入", move || {
        let input = templates::read_file(std::path::Path::new(&path))?;
        db.with(|c| templates::save(c, None, input))
    }).await
}

#[tauri::command]
pub async fn template_export(state: State<'_, AppState>, id: String, path: String) -> AppResult<()> {
    let db = state.db.clone();
    blocking("摘要範本匯出", move || {
        let template = db.with(|c| templates::get(c, Some(&id)))?;
        templates::write_file(std::path::Path::new(&path), template.definition)
    }).await
}

#[tauri::command]
pub async fn template_preview(state: State<'_, AppState>, mut request: PreviewRequest) -> AppResult<JobView> {
    let jobs = state.jobs.clone();
    blocking("摘要範本預覽", move || {
        ollama::summary_model(&request.model_id)?;
        request.input = templates::validate(request.input)?;
        jobs.enqueue(JobKind::Summarize, None, Some(&request.model_id), &serde_json::json!({"preview": request}))
    }).await
}

#[tauri::command]
pub fn template_preview_get(state: State<'_, AppState>, id: String) -> AppResult<PreviewView> {
    state.summary_previews.get(&id)
}

#[tauri::command]
pub async fn segment_edit(state: State<'_, AppState>, edit: SegmentEdit) -> AppResult<()> {
    let db = state.db.clone();
    blocking("逐字稿儲存", move || db.with(|c| view::edit_segment(c, &edit))).await
}

/// Waveform outline for the player; null until the audio has been decoded.
#[tauri::command]
pub async fn meeting_peaks(state: State<'_, AppState>, meeting_id: String) -> AppResult<Option<Peaks>> {
    let (db, paths) = (state.db.clone(), state.paths.clone());
    blocking("波形讀取", move || db.with(|c| view::peaks(&paths, c, &meeting_id))).await
}

#[tauri::command]
pub async fn speaker_update(state: State<'_, AppState>, update: SpeakerUpdate) -> AppResult<()> {
    let db = state.db.clone();
    blocking("講者儲存", move || db.with(|c| speakers::update(c, &update))).await
}

#[tauri::command]
pub async fn speaker_add(state: State<'_, AppState>, meeting_id: String, display_name: Option<String>) -> AppResult<SpeakerView> {
    let db = state.db.clone();
    blocking("新增講者", move || db.with(|c| speakers::add(c, &meeting_id, display_name.as_deref()))).await
}

#[tauri::command]
pub async fn segment_set_speaker(state: State<'_, AppState>, change: SegmentSpeaker) -> AppResult<()> {
    let db = state.db.clone();
    blocking("講者指派", move || db.with(|c| speakers::set_segment_speaker(c, &change))).await
}

/// Returns the new current version (the one before the merge is kept).
#[tauri::command]
pub async fn speakers_merge(state: State<'_, AppState>, merge: SpeakerMerge) -> AppResult<String> {
    let db = state.db.clone();
    blocking("合併講者", move || db.with(|c| speakers::merge(c, &merge))).await
}

/// Keep the current state as a version; editing continues in a new one.
#[tauri::command]
pub async fn transcript_create_version(state: State<'_, AppState>, meeting_id: String, note: Option<String>) -> AppResult<String> {
    let db = state.db.clone();
    blocking("建立版本", move || db.with(|c| speakers::create_version(c, &meeting_id, note.as_deref()))).await
}

#[tauri::command]
pub async fn versions_list(state: State<'_, AppState>, meeting_id: String) -> AppResult<Vec<VersionSummary>> {
    let db = state.db.clone();
    blocking("版本記錄讀取", move || db.with(|c| versions::list(c, &meeting_id))).await
}

#[tauri::command]
pub async fn transcript_get_version(
    state: State<'_, AppState>,
    meeting_id: String,
    version_id: String,
) -> AppResult<Option<TranscriptView>> {
    let db = state.db.clone();
    blocking("逐字稿讀取", move || db.with(|c| view::transcript_version(c, &meeting_id, version_id))).await
}

/// Returns the new current version; the one it replaces is kept.
#[tauri::command]
pub async fn version_restore(state: State<'_, AppState>, meeting_id: String, version_id: String) -> AppResult<String> {
    let db = state.db.clone();
    blocking("還原版本", move || db.with(|c| versions::restore(c, &meeting_id, &version_id))).await
}

#[tauri::command]
pub async fn vocabulary_list(state: State<'_, AppState>) -> AppResult<Vec<vocabulary::Entry>> {
    let db = state.db.clone();
    blocking("專有名詞讀取", move || db.with(|c| vocabulary::list(c))).await
}

#[tauri::command]
pub async fn vocabulary_save(state: State<'_, AppState>, entry: EntryInput) -> AppResult<vocabulary::Entry> {
    let db = state.db.clone();
    blocking("專有名詞儲存", move || db.with(|c| vocabulary::save(c, &entry))).await
}

#[tauri::command]
pub async fn vocabulary_delete(state: State<'_, AppState>, ids: Vec<String>) -> AppResult<usize> {
    let db = state.db.clone();
    blocking("專有名詞刪除", move || db.with(|c| vocabulary::delete(c, &ids))).await
}

/// `path` comes from the open-file dialog.
#[tauri::command]
pub async fn vocabulary_import(state: State<'_, AppState>, path: String) -> AppResult<ImportReport> {
    let db = state.db.clone();
    blocking("專有名詞匯入", move || db.with(|c| vocabulary::import(c, std::path::Path::new(&path)))).await
}

/// `path` comes from the save-file dialog; .csv or .json.
#[tauri::command]
pub async fn vocabulary_export(state: State<'_, AppState>, path: String) -> AppResult<usize> {
    let db = state.db.clone();
    blocking("專有名詞匯出", move || db.with(|c| vocabulary::export(c, std::path::Path::new(&path)))).await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VocabularyPreview {
    /// The text after conversion and the enabled rules.
    pub text: String,
    /// What recognition gets as its prompt.
    pub prompt: Option<String>,
    pub prompt_terms: usize,
    pub prompt_used: usize,
}

const PREVIEW_MAX_CHARS: usize = 5_000;

/// Run the enabled dictionary over `text` the way a transcription would.
#[tauri::command]
pub async fn vocabulary_preview(state: State<'_, AppState>, text: String) -> AppResult<VocabularyPreview> {
    if text.chars().count() > PREVIEW_MAX_CHARS {
        return Err(AppError::InvalidInput(format!("預覽文字最多 {PREVIEW_MAX_CHARS} 字")));
    }
    let (db, engine) = (state.db.clone(), state.engine.clone());
    blocking("預覽", move || {
        let (dict, cloud) = db.with(|c| Ok((Dictionary::load(c)?, crate::cloud_asr::cloud_selected(c)?)))?;
        let (prompt, used) = dict.prompt();
        let normalized = if text.trim().is_empty() {
            String::new()
        } else {
            normalize_preview_texts(&engine, cloud, &[&text], &dict.rules, true, 15)?.pop().unwrap_or_default()
        };
        Ok(VocabularyPreview { text: normalized, prompt, prompt_terms: dict.prompt_terms.len(), prompt_used: used })
    })
    .await
}

/// Start the engine if needed and wait (briefly) until it can take requests.
fn wait_for_engine(engine: &std::sync::Arc<crate::engine::EngineManager>) -> AppResult<()> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let mut started = false;
    loop {
        match engine.state() {
            EngineState::Ready { .. } => return Ok(()),
            EngineState::NotInstalled { message } => return Err(AppError::coded("ENGINE_NOT_INSTALLED", message)),
            EngineState::Stopped | EngineState::Failed { .. } if !started => {
                started = true;
                engine.start()?;
            }
            EngineState::Stopped | EngineState::Failed { .. } => {
                return Err(AppError::coded("ENGINE_NOT_RUNNING", "AI 引擎無法啟動，請到「模型管理」查看"));
            }
            EngineState::Starting if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(200))
            }
            EngineState::Starting => {
                return Err(AppError::coded("ENGINE_NOT_RUNNING", "AI 引擎啟動逾時，請到「模型管理」重新啟動"));
            }
        }
    }
}

/// What the current dictionary would change in a meeting's transcript.
#[tauri::command]
pub async fn dictionary_preview(state: State<'_, AppState>, meeting_id: String) -> AppResult<DictionaryPreview> {
    let (db, engine) = (state.db.clone(), state.engine.clone());
    blocking("字典預覽", move || dictionary_preview_for(&db, &engine, &meeting_id)).await
}

pub(crate) fn dictionary_preview_for(
    db: &db::Db,
    engine: &std::sync::Arc<crate::engine::EngineManager>,
    meeting_id: &str,
) -> AppResult<DictionaryPreview> {
    let (raw, dict, cloud) = db.with(|c| {
        Ok((versions::raw_texts(c, meeting_id)?, Dictionary::load(c)?, crate::cloud_asr::cloud_selected(c)?))
    })?;
    let texts: Vec<&str> = raw.segments.iter().map(|s| s.3.as_str()).collect();
    let normalized = normalize_preview_texts(engine, cloud, &texts, &dict.rules, raw.convert, 120)?;
    Ok(versions::dictionary_changes(raw, &normalized))
}

fn normalize_preview_texts(
    engine: &std::sync::Arc<crate::engine::EngineManager>,
    cloud: bool,
    texts: &[&str],
    rules: &Value,
    convert: bool,
    timeout_secs: u64,
) -> AppResult<Vec<String>> {
    if texts.is_empty() {
        return Ok(Vec::new());
    }
    // Python's Unicode case-insensitive matching differs from Rust's. Keep
    // its behavior in local mode whenever the engine can take requests.
    if !cloud && wait_for_engine(engine).is_ok() {
        let response = engine.request(
            "normalize",
            serde_json::json!({ "texts": texts, "dictionary": rules, "convert": convert }),
            std::time::Duration::from_secs(timeout_secs),
            &mut |_, _| {},
        )?;
        let normalized: Option<Vec<String>> = response
            .get("texts")
            .and_then(Value::as_array)
            .and_then(|a| a.iter().map(|t| t.as_str().map(str::to_string)).collect());
        return normalized
            .filter(|a| a.len() == texts.len())
            .ok_or_else(|| AppError::Internal("AI 引擎回傳的預覽文字格式不正確".into()));
    }
    let dictionary = crate::textnorm::Dictionary::from_rules(rules);
    Ok(texts
        .iter()
        .map(|text| {
            let convert = convert && !matches!(crate::textnorm::script_language(text), Some("ja" | "ko"));
            crate::textnorm::normalize(text, &dictionary, convert)
        })
        .collect())
}

/// Returns the new current version; the one before is kept.
#[tauri::command]
pub async fn dictionary_apply(state: State<'_, AppState>, apply: DictionaryApply) -> AppResult<String> {
    let db = state.db.clone();
    blocking("套用字典", move || db.with(|c| versions::dictionary_apply(c, &apply))).await
}

/// Recognise one segment's stretch again in `language` (F-05). Nothing is
/// saved: the result is for the user to review.
#[tauri::command]
pub async fn segment_retranscribe(
    state: State<'_, AppState>,
    meeting_id: String,
    segment_id: String,
    language: String,
) -> AppResult<RetranscribePreview> {
    let (db, engine, pipeline) = (state.db.clone(), state.engine.clone(), state.pipeline.clone());
    blocking("單段重新辨識", move || {
        // Cloud mode sends the stretch to the provider: no engine, no model lock.
        if db.with(|c| crate::cloud_asr::cloud_selected(c))? {
            return retranscribe::run_cloud(&pipeline, &meeting_id, &segment_id, &language);
        }
        // A running transcription holds the model lock; waiting behind it
        // could take as long as the whole meeting.
        let busy: i64 = db.with(|c| {
            Ok(c.query_row(
                "SELECT count(*) FROM processing_jobs WHERE kind = ?1 AND status = 'running'",
                [JobKind::Transcribe.as_db()],
                |r| r.get(0),
            )?)
        })?;
        if busy > 0 {
            return Err(AppError::coded("BUSY", "目前有辨識作業正在執行，請等它完成後再重新辨識"));
        }
        wait_for_engine(&engine)?;
        retranscribe::run(&pipeline, &meeting_id, &segment_id, &language)
    })
    .await
}

/// Returns the new current version; the one before is kept.
#[tauri::command]
pub async fn segment_retranscribe_apply(state: State<'_, AppState>, apply: RetranscribeApply) -> AppResult<String> {
    let db = state.db.clone();
    blocking("套用重新辨識", move || db.with(|c| retranscribe::apply(c, &apply))).await
}

/// Run speaker diarization again with a new speaker hint, reusing the
/// recognition already done (F-06). The result is a new version.
#[tauri::command]
pub async fn meeting_rediarize(state: State<'_, AppState>, meeting_id: String, speakers: SpeakerHint) -> AppResult<JobView> {
    let (pipeline, jobs) = (state.pipeline.clone(), state.jobs.clone());
    blocking("重跑講者分離", move || {
        let opts = pipeline.rediarize_options(&meeting_id, speakers)?;
        if opts.engine.as_deref() == Some("cloud") {
            let provider = pipeline.db.with(|c| crate::cloud_asr::selected_provider(c))?;
            if !crate::cloud_asr::has_key(provider)? {
                return Err(AppError::coded("CLOUD_ASR_NO_KEY", format!("{} 還沒有 API 金鑰，請到系統設定填入", provider.name())));
            }
        }
        let params = serde_json::to_value(&opts).map_err(|e| AppError::Internal(e.to_string()))?;
        jobs.enqueue(JobKind::Transcribe, Some(&meeting_id), None, &params)
    })
    .await
}

/// Split, merge, delete, add or re-time segments of the current version
/// (F-08): remove some rows and insert others, in one transaction.
#[tauri::command]
pub async fn segments_replace(state: State<'_, AppState>, change: SegmentsReplace) -> AppResult<()> {
    let db = state.db.clone();
    blocking("段落修改", move || db.with(|c| segments::replace(c, &change))).await
}

/// Remove a speaker that no segment uses (F-06).
#[tauri::command]
pub async fn speaker_remove(state: State<'_, AppState>, speaker_id: String) -> AppResult<()> {
    let db = state.db.clone();
    blocking("移除講者", move || db.with(|c| speakers::remove(c, &speaker_id))).await
}

// -- backup and restore (F-12) -------------------------------------------------

#[tauri::command]
pub fn backup_suggested_name() -> String {
    backup::suggested_name()
}

fn no_active_jobs(jobs: &crate::jobs::JobQueue) -> AppResult<()> {
    if jobs.list()?.iter().any(|j| matches!(j.status.as_str(), "queued" | "running" | "paused")) {
        return Err(AppError::coded("JOBS_ACTIVE", "還有作業在排隊或執行中，請等它們完成或取消後再試"));
    }
    Ok(())
}

/// Queues a backup to `path` (from the save dialog).
#[tauri::command]
pub async fn backup_start(state: State<'_, AppState>, path: String) -> AppResult<JobView> {
    let jobs = state.jobs.clone();
    blocking("建立備份", move || {
        let params = serde_json::to_value(BackupRequest::Create { path }).map_err(|e| AppError::Internal(e.to_string()))?;
        jobs.enqueue(JobKind::Backup, None, None, &params)
    })
    .await
}

/// Reads and checks a backup's manifest; unpacks nothing.
#[tauri::command]
pub async fn backup_inspect(path: String) -> AppResult<BackupInfo> {
    blocking("檢查備份檔", move || backup::inspect(std::path::Path::new(&path))).await
}

/// Unpacks and verifies the backup; it replaces the data at the next start.
#[tauri::command]
pub async fn restore_start(state: State<'_, AppState>, path: String) -> AppResult<JobView> {
    no_active_recording(&state)?;
    let jobs = state.jobs.clone();
    if location::pending_target(&state.default_dir).is_some() {
        return Err(AppError::coded("MOVE_PENDING", "資料搬移正在等待重新啟動，請先重新啟動或取消搬移"));
    }
    blocking("準備還原", move || {
        no_active_jobs(&jobs)?;
        backup::inspect(std::path::Path::new(&path))?;
        let params = serde_json::to_value(BackupRequest::Restore { path }).map_err(|e| AppError::Internal(e.to_string()))?;
        jobs.enqueue(JobKind::Backup, None, None, &params)
    })
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreState {
    /// A verified backup waits for the restart.
    pub pending: bool,
    /// Folders holding the data from before earlier restores.
    pub kept: Vec<String>,
}

#[tauri::command]
pub fn restore_state(state: State<'_, AppState>) -> RestoreState {
    RestoreState { pending: backup::restore_pending(&state.paths), kept: backup::kept_copies(&state.paths) }
}

#[tauri::command]
pub fn restore_cancel(state: State<'_, AppState>) -> AppResult<()> {
    backup::cancel_pending(&state.paths)
}

/// The outcome of a restore applied at this start, reported once.
#[tauri::command]
pub fn restore_result_take(state: State<'_, AppState>) -> Option<RestoreResult> {
    backup::take_restore_result(&state.paths)
}

/// Restarts the app so a staged restore is applied. Refused while jobs run.
#[tauri::command]
pub fn app_restart(app: AppHandle, state: State<'_, AppState>) -> AppResult<()> {
    no_active_jobs(&state.jobs)?;
    no_active_recording(&state)?;
    tracing::info!("restarting for restore");
    app.restart()
}

// ---- Data location ----

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocationState {
    pub data_dir: String,
    pub default_dir: String,
    pub is_default: bool,
    /// A copied move waits for the restart.
    pub pending_target: Option<String>,
    /// The folder the data was moved away from, still holding its copy.
    pub previous: Option<String>,
}

#[tauri::command]
pub fn location_state(state: State<'_, AppState>) -> LocationState {
    LocationState {
        data_dir: state.paths.data_dir.display().to_string(),
        default_dir: state.default_dir.display().to_string(),
        is_default: location::same_path(&state.paths.data_dir, &state.default_dir),
        pending_target: location::pending_target(&state.default_dir).map(|p| p.display().to_string()),
        previous: location::previous(&state.default_dir).map(|p| p.display().to_string()),
    }
}

/// Checks a folder picked for the move: size, free space, warnings.
#[tauri::command]
pub async fn location_check(state: State<'_, AppState>, path: String) -> AppResult<MovePreview> {
    let current = state.paths.data_dir.clone();
    blocking("檢查新位置", move || location::check_target(&current, std::path::Path::new(&path))).await
}

/// Queues the copy; the switch happens at the next start.
#[tauri::command]
pub async fn location_move_start(state: State<'_, AppState>, path: String) -> AppResult<JobView> {
    no_active_recording(&state)?;
    if backup::restore_pending(&state.paths) {
        return Err(AppError::coded("RESTORE_PENDING", "有一個等待重新啟動的還原，請先重新啟動或取消還原"));
    }
    if matches!(state.engine_setup.state(), crate::engine::setup::SetupState::Running { .. }) {
        return Err(AppError::coded("ENGINE_SETUP_RUNNING", "AI 引擎正在安裝，請等安裝完成後再搬移"));
    }
    let (jobs, current, default_dir) = (state.jobs.clone(), state.paths.data_dir.clone(), state.default_dir.clone());
    blocking("準備搬移", move || {
        no_active_jobs(&jobs)?;
        if location::pending_target(&default_dir).is_some() {
            return Err(AppError::coded("MOVE_PENDING", "已經有一個等待重新啟動的搬移"));
        }
        location::check_target(&current, std::path::Path::new(&path))?;
        let params = serde_json::to_value(BackupRequest::Relocate { path }).map_err(|e| AppError::Internal(e.to_string()))?;
        jobs.enqueue(JobKind::Backup, None, None, &params)
    })
    .await
}

/// Drops a copied move and the copied files.
#[tauri::command]
pub async fn location_move_cancel(state: State<'_, AppState>) -> AppResult<()> {
    let default_dir = state.default_dir.clone();
    blocking("取消搬移", move || location::cancel_pending(&default_dir)).await
}

/// The outcome of a move finished at this start, reported once.
#[tauri::command]
pub fn location_result_take(state: State<'_, AppState>) -> Option<MoveResult> {
    location::take_result(&state.default_dir)
}

#[tauri::command]
pub async fn location_delete_previous(state: State<'_, AppState>) -> AppResult<()> {
    let (default_dir, current) = (state.default_dir.clone(), state.paths.data_dir.clone());
    blocking("刪除舊位置的資料", move || {
        location::delete_previous(&default_dir, &current)?;
        tracing::info!("old data folder removed");
        Ok(())
    })
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Recovery {
    /// The folder `location.json` names; None when it cannot be read.
    pub missing: Option<String>,
    pub default_dir: String,
}

/// Some when this start could not find the data folder (the window then
/// shows only the recovery screen).
#[tauri::command]
pub fn location_recovery(app: AppHandle) -> Option<Recovery> {
    let r = app.try_state::<RecoveryState>()?;
    Some(Recovery { missing: r.missing.as_ref().map(|p| p.display().to_string()), default_dir: r.default_dir.display().to_string() })
}

fn recovery(app: &AppHandle) -> AppResult<std::path::PathBuf> {
    app.try_state::<RecoveryState>()
        .map(|r| r.default_dir.clone())
        .ok_or_else(|| AppError::InvalidInput("目前沒有需要處理的資料位置問題".into()))
}

/// Uses a folder the user picked that already holds the data, then restarts.
#[tauri::command]
pub fn location_recover_use(app: AppHandle, path: String) -> AppResult<()> {
    location::use_existing(&recovery(&app)?, std::path::Path::new(&path))?;
    app.restart()
}

/// Goes back to the default folder, then restarts.
#[tauri::command]
pub fn location_recover_default(app: AppHandle) -> AppResult<()> {
    location::use_default(&recovery(&app)?)?;
    app.restart()
}

/// Restarts to look for the data folder again (a drive plugged back in).
#[tauri::command]
pub fn location_recover_retry(app: AppHandle) -> AppResult<()> {
    recovery(&app)?;
    app.restart()
}

fn no_active_recording(state: &AppState) -> AppResult<()> {
    if state.recording.is_active() {
        return Err(AppError::coded("RECORDING_ACTIVE", "錄音進行中，請先停止錄音"));
    }
    Ok(())
}

// ---- Recording (F-04) ----

#[tauri::command]
pub async fn recording_devices() -> AppResult<DeviceList> {
    blocking("讀取錄音裝置", rec_capture::list_devices).await
}

#[tauri::command]
pub async fn recording_monitor_start(
    state: State<'_, AppState>,
    mic: Option<DeviceChoice>,
    system: Option<DeviceChoice>,
) -> AppResult<Vec<MonitorFailure>> {
    let rec = state.recording.clone();
    blocking("開啟試聽", move || rec.monitor_start(mic, system)).await
}

#[tauri::command]
pub async fn recording_monitor_stop(state: State<'_, AppState>) -> AppResult<()> {
    let rec = state.recording.clone();
    blocking("關閉試聽", move || {
        rec.monitor_stop();
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn recording_start(state: State<'_, AppState>, request: StartRequest) -> AppResult<RecordingView> {
    let rec = state.recording.clone();
    blocking("開始錄音", move || rec.start(request)).await
}

#[tauri::command]
pub async fn recording_pause(state: State<'_, AppState>) -> AppResult<RecordingView> {
    let rec = state.recording.clone();
    blocking("暫停錄音", move || rec.pause()).await
}

#[tauri::command]
pub async fn recording_resume(state: State<'_, AppState>) -> AppResult<RecordingView> {
    let rec = state.recording.clone();
    blocking("繼續錄音", move || rec.resume()).await
}

#[tauri::command]
pub async fn recording_stop(state: State<'_, AppState>) -> AppResult<StopReport> {
    let rec = state.recording.clone();
    blocking("停止錄音", move || rec.stop()).await
}

#[tauri::command]
pub fn recording_status(state: State<'_, AppState>) -> Option<RecordingView> {
    state.recording.status()
}

/// Close-window confirmation: stop (keeping the audio), then quit.
#[tauri::command]
pub async fn recording_stop_and_exit(app: AppHandle, state: State<'_, AppState>) -> AppResult<()> {
    let rec = state.recording.clone();
    blocking("停止錄音", move || {
        rec.shutdown();
        Ok(())
    })
    .await?;
    app.exit(0);
    Ok(())
}

#[tauri::command]
pub async fn recording_pending(state: State<'_, AppState>) -> AppResult<Vec<SessionInfo>> {
    let rec = state.recording.clone();
    blocking("讀取未完成的錄音", move || rec.pending()).await
}

#[tauri::command]
pub async fn recording_finalize(state: State<'_, AppState>, id: String) -> AppResult<JobView> {
    let rec = state.recording.clone();
    blocking("整理錄音", move || rec.finalize(&id)).await
}

#[tauri::command]
pub async fn recording_discard(state: State<'_, AppState>, id: String) -> AppResult<()> {
    let (paths, db) = (state.paths.clone(), state.db.clone());
    blocking("捨棄錄音", move || rec_store::discard(&paths, &db, &id)).await
}
