//! Model management: what is installed, downloads with resume and
//! verification, deletion, defaults. Catalog in `catalog.rs`, status in the
//! `models` table, files under `<data>/models/<id>/`.
//!
//! A download stages files in `<id>.partial/` and only moves them into
//! `<id>/` after every file has been verified, so a model directory is either
//! complete and verified or absent.

pub mod catalog;
pub mod hf;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::credentials;
use crate::db::Db;
use crate::error::{AppError, AppResult};
use crate::jobs::{JobContext, JobHandler};
use crate::ollama::{self, OllamaStatus};
use catalog::{CATALOG, CatalogEntry, ModelKind, Provider};
use hf::{HfClient, HfError, RemoteFile};

/// Keep this much free beyond the download itself.
const DISK_MARGIN: u64 = 500_000_000;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);
const MANIFEST: &str = "manifest.json";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelStatus {
    NotDownloaded,
    Downloading,
    Paused,
    Ready,
    Error,
    /// Bundled with the engine: always present.
    Bundled,
    /// Managed by Ollama, which is not running: status unknown.
    Unavailable,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelView {
    #[serde(flatten)]
    pub entry: &'static CatalogEntry,
    pub page_url: Option<String>,
    pub status: ModelStatus,
    pub size_bytes: Option<u64>,
    pub downloaded_bytes: Option<u64>,
    pub revision: Option<String>,
    pub path: Option<String>,
    pub is_default: bool,
    pub load_test: Option<Value>,
    pub last_error: Option<ModelError>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelError {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ModelEvent {
    #[serde(rename_all = "camelCase")]
    Progress { id: String, downloaded_bytes: u64, total_bytes: u64, bytes_per_sec: u64 },
    /// Status changed: the UI should reload the list.
    Changed { id: String },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    repo: String,
    revision: String,
    files: Vec<ManifestFile>,
    downloaded_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestFile {
    path: String,
    size: u64,
    sha256: Option<String>,
    git_oid: String,
}

impl From<&ManifestFile> for RemoteFile {
    fn from(f: &ManifestFile) -> Self {
        RemoteFile { path: f.path.clone(), size: f.size, sha256: f.sha256.clone(), git_oid: f.git_oid.clone() }
    }
}

type Emit = Box<dyn Fn(&ModelEvent) + Send + Sync>;

pub struct ModelManager {
    hf: HfClient,
    models_dir: PathBuf,
    db: Arc<Db>,
    emit: Emit,
}

fn catalog_entry(id: &str) -> AppResult<&'static CatalogEntry> {
    catalog::find(id).ok_or_else(|| AppError::NotFound("此模型".into()))
}

fn hf_app_error(e: &HfError, entry: &CatalogEntry) -> AppError {
    let message = match e {
        HfError::TokenRequired => "此模型需要 Hugging Face Token，請先在上方設定".to_string(),
        HfError::Unauthorized => "Hugging Face Token 無效或已過期，請重新設定".to_string(),
        HfError::TermsNotAccepted => format!(
            "尚未接受此模型的使用條款。請以設定 Token 的帳號登入 {}，填寫並接受條款後再試",
            entry.page_url().unwrap_or_default()
        ),
        HfError::Network(_) => "網路連線中斷，已下載的部分會保留，可稍後繼續下載".to_string(),
        HfError::Integrity(f) => format!("檔案校驗失敗（{f}），已刪除損毀的檔案，請重新下載"),
        HfError::Io(e) => format!("檔案寫入失敗：{e}"),
        other => other.to_string(),
    };
    AppError::coded(e.code(), message)
}

impl ModelManager {
    pub fn new(models_dir: PathBuf, db: Arc<Db>, emit: Emit) -> AppResult<Arc<Self>> {
        let m = Arc::new(Self { hf: HfClient::default(), models_dir, db, emit });
        m.db.with(|c| m.sync_catalog(c))?;
        Ok(m)
    }

    fn model_dir(&self, id: &str) -> PathBuf {
        self.models_dir.join(id)
    }

    fn staging_dir(&self, id: &str) -> PathBuf {
        self.models_dir.join(format!("{id}.partial"))
    }

    /// Insert catalog rows, recover downloads interrupted by a crash or
    /// shutdown, and notice model folders that disappeared.
    fn sync_catalog(&self, c: &Connection) -> AppResult<()> {
        for e in CATALOG {
            c.execute(
                "INSERT INTO models (id, kind, name, provider, source, license, status)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(id) DO UPDATE SET kind = excluded.kind, name = excluded.name,
                   provider = excluded.provider, source = excluded.source, license = excluded.license",
                params![
                    e.id,
                    e.kind.as_db(),
                    e.name,
                    e.provider.as_db(),
                    e.source,
                    e.license,
                    if e.provider == Provider::Bundled { "ready" } else { "not_downloaded" }
                ],
            )?;
        }
        let interrupted = c.execute(
            "UPDATE models SET status = 'paused', updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now')
             WHERE status = 'downloading'",
            [],
        )?;
        if interrupted > 0 {
            tracing::info!(interrupted, "downloads interrupted by the last shutdown are now paused");
        }
        for e in CATALOG.iter().filter(|e| e.provider == Provider::Huggingface) {
            if !self.model_dir(e.id).join(MANIFEST).is_file() {
                c.execute(
                    "UPDATE models SET status = 'not_downloaded', path = NULL, load_test_json = NULL, is_default = 0
                     WHERE id = ?1 AND status = 'ready'",
                    [e.id],
                )?;
            }
        }
        Ok(())
    }

    /// `downloading`: models with an unfinished download job.
    pub fn list(&self, ollama: Option<&OllamaStatus>, downloading: &[String]) -> AppResult<Vec<ModelView>> {
        let active = downloading;
        self.db.with(|c| {
            let mut out = Vec::with_capacity(CATALOG.len());
            for e in CATALOG {
                let row = c
                    .query_row(
                        "SELECT status, size_bytes, downloaded_bytes, revision, path, is_default, load_test_json,
                                last_error_code, last_error_message
                         FROM models WHERE id = ?1",
                        [e.id],
                        |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, Option<i64>>(1)?,
                                r.get::<_, Option<i64>>(2)?,
                                r.get::<_, Option<String>>(3)?,
                                r.get::<_, Option<String>>(4)?,
                                r.get::<_, bool>(5)?,
                                r.get::<_, Option<String>>(6)?,
                                r.get::<_, Option<String>>(7)?,
                                r.get::<_, Option<String>>(8)?,
                            ))
                        },
                    )
                    .optional()?;
                let Some((status, size, downloaded, revision, path, is_default, load_test, err_code, err_msg)) = row else {
                    continue;
                };
                let mut view = ModelView {
                    entry: e,
                    page_url: e.page_url(),
                    status: match status.as_str() {
                        "ready" => ModelStatus::Ready,
                        "downloading" => ModelStatus::Downloading,
                        "paused" => ModelStatus::Paused,
                        "error" => ModelStatus::Error,
                        _ => ModelStatus::NotDownloaded,
                    },
                    size_bytes: size.map(|v| v as u64),
                    downloaded_bytes: downloaded.map(|v| v as u64),
                    revision,
                    path,
                    is_default,
                    load_test: load_test.and_then(|s| serde_json::from_str(&s).ok()),
                    last_error: err_code.zip(err_msg).map(|(code, message)| ModelError { code, message }),
                };
                match e.provider {
                    Provider::Bundled => view.status = ModelStatus::Bundled,
                    Provider::Ollama => self.apply_ollama(&mut view, ollama, active.iter().any(|a| a == e.id)),
                    Provider::Huggingface => {}
                }
                out.push(view);
            }
            Ok(out)
        })
    }

    /// Ollama owns its models: status comes from its tag list, not the DB.
    fn apply_ollama(&self, view: &mut ModelView, ollama: Option<&OllamaStatus>, pulling: bool) {
        if pulling {
            view.status = ModelStatus::Downloading;
            return;
        }
        match ollama {
            Some(OllamaStatus::Running { models, .. }) => {
                let installed = models.iter().find(|m| m.name == view.entry.source);
                match installed {
                    Some(m) => {
                        view.status = ModelStatus::Ready;
                        view.size_bytes = Some(m.size);
                    }
                    None if matches!(view.status, ModelStatus::Error) => {}
                    None => view.status = ModelStatus::NotDownloaded,
                }
            }
            _ => view.status = ModelStatus::Unavailable,
        }
    }

    fn set_status(&self, id: &str, status: &str, error: Option<&AppError>) {
        let res = self.db.with(|c| {
            c.execute(
                "UPDATE models SET status = ?2, last_error_code = ?3, last_error_message = ?4,
                   updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id = ?1",
                params![id, status, error.map(|e| e.code().to_string()), error.map(|e| e.to_string())],
            )?;
            Ok(())
        });
        if let Err(e) = res {
            tracing::error!(id, "model status update failed: {e}");
        }
        (self.emit)(&ModelEvent::Changed { id: id.to_string() });
    }

    /// Checks that need no network, done before queueing a download job.
    pub fn check_downloadable(&self, id: &str) -> AppResult<&'static CatalogEntry> {
        let entry = catalog_entry(id)?;
        if entry.provider == Provider::Bundled {
            return Err(AppError::InvalidInput("此模型已內建，不需要下載".into()));
        }
        if entry.provider == Provider::Huggingface && entry.gated && credentials::hf_token()?.is_none() {
            return Err(hf_app_error(&HfError::TokenRequired, entry));
        }
        Ok(entry)
    }

    /// Mark a model as waiting for / in download (shown while queued too).
    pub fn mark_downloading(&self, id: &str) {
        self.set_status(id, "downloading", None);
    }

    /// The download itself; runs on a job thread. `report` gets a stage key
    /// and progress (see JobContext::progress).
    pub fn run_download(
        &self,
        entry: &'static CatalogEntry,
        cancel: &AtomicBool,
        report: &dyn Fn(&str, Option<f64>),
    ) -> AppResult<()> {
        self.set_status(entry.id, "downloading", None);
        match entry.provider {
            Provider::Huggingface => {
                let token = credentials::hf_token()?;
                if entry.gated && token.is_none() {
                    return Err(hf_app_error(&HfError::TokenRequired, entry));
                }
                self.download_hf(entry, token.as_deref(), cancel, report)
            }
            Provider::Ollama => self.pull_ollama(entry, cancel, report),
            Provider::Bundled => Ok(()),
        }
    }

    /// Record how the download ended on the model itself.
    pub fn finish_download(&self, entry: &CatalogEntry, result: &AppResult<()>) {
        let ollama = entry.provider == Provider::Ollama;
        match result {
            Ok(()) => {
                tracing::info!(id = entry.id, "model ready");
                // Ollama models: installed state comes from Ollama itself.
                self.set_status(entry.id, if ollama { "not_downloaded" } else { "ready" }, None);
            }
            Err(e) if e.code() == "CANCELLED" => {
                tracing::info!(id = entry.id, "download paused");
                self.set_status(entry.id, if ollama { "not_downloaded" } else { "paused" }, None);
            }
            Err(e) => {
                tracing::warn!(id = entry.id, code = e.code(), "download failed");
                self.set_status(entry.id, "error", Some(e));
            }
        }
    }

    fn download_hf(
        &self,
        entry: &CatalogEntry,
        token: Option<&str>,
        cancel: &AtomicBool,
        report: &dyn Fn(&str, Option<f64>),
    ) -> AppResult<()> {
        let err = |e: HfError| hf_app_error(&e, entry);
        report("resolve", None);
        let (revision, files) = self.hf.resolve(entry.source, entry.files, token).map_err(err)?;
        let total: u64 = files.iter().map(|f| f.size).sum();
        let staging = self.staging_dir(entry.id);
        fs::create_dir_all(&staging)?;

        // A paused download of an older revision cannot be resumed.
        let rev_file = staging.join(".revision");
        if fs::read_to_string(&rev_file).ok().as_deref() != Some(revision.as_str()) {
            fs::remove_dir_all(&staging)?;
            fs::create_dir_all(&staging)?;
            fs::write(&rev_file, &revision)?;
        }

        let on_disk = |f: &RemoteFile| -> u64 {
            let done = staging.join(&f.path);
            if done.is_file() {
                return f.size;
            }
            fs::metadata(part_path(&staging, &f.path)).map(|m| m.len().min(f.size)).unwrap_or(0)
        };
        let mut downloaded: u64 = files.iter().map(on_disk).sum();
        let needed = total.saturating_sub(downloaded);
        if let Some(free) = crate::hardware::free_space(&self.models_dir) {
            if free < needed + DISK_MARGIN {
                return Err(AppError::coded(
                    "DISK_FULL",
                    format!(
                        "磁碟空間不足：還需要 {:.1} GB，目前可用 {:.1} GB",
                        (needed + DISK_MARGIN) as f64 / 1e9,
                        free as f64 / 1e9
                    ),
                ));
            }
        }
        self.db.with(|c| {
            c.execute(
                "UPDATE models SET revision = ?2, size_bytes = ?3, downloaded_bytes = ?4 WHERE id = ?1",
                params![entry.id, revision, total as i64, downloaded as i64],
            )?;
            Ok(())
        })?;

        let started = Instant::now();
        let start_bytes = downloaded;
        let mut last_emit = Instant::now() - PROGRESS_INTERVAL;
        for file in &files {
            let done = staging.join(&file.path);
            if done.is_file() {
                continue;
            }
            let part = part_path(&staging, &file.path);
            let mut on_bytes = |delta: i64| {
                downloaded = downloaded.saturating_add_signed(delta);
                report("download", (total > 0).then(|| downloaded as f64 / total as f64));
                if last_emit.elapsed() >= PROGRESS_INTERVAL {
                    last_emit = Instant::now();
                    let secs = started.elapsed().as_secs_f64().max(0.001);
                    (self.emit)(&ModelEvent::Progress {
                        id: entry.id.to_string(),
                        downloaded_bytes: downloaded,
                        total_bytes: total,
                        bytes_per_sec: (downloaded.saturating_sub(start_bytes) as f64 / secs) as u64,
                    });
                }
            };
            let result = self.hf.download(entry.source, &revision, file, &part, token, cancel, &mut on_bytes);
            self.record_progress(entry.id, downloaded);
            result.map_err(err)?;
            report("verify", (total > 0).then(|| downloaded as f64 / total as f64));
            if let Err(e) = hf::verify(&part, file) {
                let _ = fs::remove_file(&part);
                return Err(err(e));
            }
            fs::rename(&part, &done)?;
        }

        // Every file verified: publish the model directory in one step.
        report("finalize", Some(1.0));
        let manifest = Manifest {
            repo: entry.source.to_string(),
            revision: revision.clone(),
            files: files
                .iter()
                .map(|f| ManifestFile { path: f.path.clone(), size: f.size, sha256: f.sha256.clone(), git_oid: f.git_oid.clone() })
                .collect(),
            downloaded_at: chrono::Utc::now().to_rfc3339(),
        };
        let _ = fs::remove_file(&rev_file);
        fs::write(staging.join(MANIFEST), serde_json::to_vec_pretty(&manifest).unwrap_or_default())?;
        let dest = self.model_dir(entry.id);
        if dest.exists() {
            fs::remove_dir_all(&dest)?;
        }
        fs::rename(&staging, &dest)?;
        let integrity = serde_json::to_string(&manifest.files).unwrap_or_default();
        self.db.with(|c| {
            c.execute(
                "UPDATE models SET path = ?2, integrity_json = ?3, downloaded_bytes = size_bytes, load_test_json = NULL
                 WHERE id = ?1",
                params![entry.id, format!("models/{}", entry.id), integrity],
            )?;
            Ok(())
        })
    }

    fn record_progress(&self, id: &str, downloaded: u64) {
        let _ = self.db.with(|c| {
            c.execute("UPDATE models SET downloaded_bytes = ?2 WHERE id = ?1", params![id, downloaded as i64])?;
            Ok(())
        });
    }

    fn pull_ollama(&self, entry: &CatalogEntry, cancel: &AtomicBool, report: &dyn Fn(&str, Option<f64>)) -> AppResult<()> {
        let started = Instant::now();
        let mut last_emit = Instant::now() - PROGRESS_INTERVAL;
        report("pull", None);
        ollama::pull(entry.source, cancel, &mut |done, total| {
            report("pull", (total > 0).then(|| done as f64 / total as f64));
            if last_emit.elapsed() >= PROGRESS_INTERVAL {
                last_emit = Instant::now();
                let secs = started.elapsed().as_secs_f64().max(0.001);
                (self.emit)(&ModelEvent::Progress {
                    id: entry.id.to_string(),
                    downloaded_bytes: done,
                    total_bytes: total,
                    // Includes layers Ollama already had; an upper bound on speed.
                    bytes_per_sec: (done as f64 / secs) as u64,
                });
            }
        })
    }

    /// Re-hash every file against the manifest written at download time.
    pub fn verify(&self, id: &str) -> AppResult<()> {
        let entry = catalog_entry(id)?;
        if entry.provider != Provider::Huggingface {
            return Err(AppError::InvalidInput("此模型不需要校驗".into()));
        }
        let dir = self.model_dir(id);
        let manifest: Manifest = fs::read(dir.join(MANIFEST))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .ok_or_else(|| AppError::coded("NOT_DOWNLOADED", "找不到模型檔案，請重新下載"))?;
        for f in &manifest.files {
            if let Err(e) = hf::verify(&dir.join(&f.path), &RemoteFile::from(f)) {
                let message = match e {
                    HfError::Io(_) => format!("缺少檔案：{}，請重新下載", f.path),
                    _ => format!("檔案校驗失敗：{}，檔案可能已損毀，請重新下載", f.path),
                };
                let err = AppError::coded("INTEGRITY", message);
                self.set_status(id, "error", Some(&err));
                return Err(err);
            }
        }
        self.set_status(id, "ready", None);
        Ok(())
    }

    /// `downloading`: whether a download job for it is still unfinished.
    pub fn delete(&self, id: &str, downloading: bool) -> AppResult<()> {
        let entry = catalog_entry(id)?;
        if downloading {
            return Err(AppError::coded("BUSY", "下載尚未結束，請先暫停下載再刪除"));
        }
        match entry.provider {
            Provider::Bundled => return Err(AppError::InvalidInput("內建模型無法刪除".into())),
            Provider::Ollama => ollama::delete(entry.source)?,
            Provider::Huggingface => {
                for dir in [self.model_dir(id), self.staging_dir(id)] {
                    if dir.exists() {
                        fs::remove_dir_all(&dir)?;
                    }
                }
            }
        }
        self.db.with(|c| {
            c.execute(
                "UPDATE models SET status = 'not_downloaded', path = NULL, revision = NULL, integrity_json = NULL,
                   load_test_json = NULL, downloaded_bytes = NULL, is_default = 0,
                   last_error_code = NULL, last_error_message = NULL WHERE id = ?1",
                [id],
            )?;
            Ok(())
        })?;
        tracing::info!(id, "model deleted");
        (self.emit)(&ModelEvent::Changed { id: id.to_string() });
        Ok(())
    }

    /// One default per kind (per language for alignment).
    pub fn set_default(&self, id: &str) -> AppResult<()> {
        let entry = catalog_entry(id)?;
        let peers: Vec<&str> = CATALOG
            .iter()
            .filter(|e| e.kind == entry.kind && e.language == entry.language)
            .map(|e| e.id)
            .collect();
        self.db.with(|c| {
            let tx = c.unchecked_transaction()?;
            for p in &peers {
                tx.execute("UPDATE models SET is_default = (id = ?2) WHERE id = ?1", params![p, id])?;
            }
            tx.commit()?;
            Ok(())
        })?;
        (self.emit)(&ModelEvent::Changed { id: id.to_string() });
        Ok(())
    }

    /// Absolute folder of a downloaded model, for the engine.
    pub fn ready_dir(&self, id: &str) -> AppResult<PathBuf> {
        let dir = self.model_dir(id);
        if !dir.join(MANIFEST).is_file() {
            return Err(AppError::coded("NOT_DOWNLOADED", "模型尚未下載完成"));
        }
        Ok(dir)
    }

    /// Parameters for the engine's `load_test` on `device` ("cuda" or "cpu").
    pub fn load_test_params(&self, id: &str, device: &str) -> AppResult<Value> {
        let entry = catalog_entry(id)?;
        if !matches!(device, "cuda" | "cpu") {
            return Err(AppError::InvalidInput("不支援的運算裝置".into()));
        }
        if entry.provider != Provider::Huggingface {
            return Err(AppError::InvalidInput("此模型不需要載入測試".into()));
        }
        let path = self.ready_dir(id)?;
        // Phase 0 defaults: int8_float16 on the GPU, int8 on the CPU.
        let compute = match (entry.kind, device) {
            (ModelKind::Asr, "cuda") => Some("int8_float16"),
            (ModelKind::Asr, _) => Some("int8"),
            _ => None,
        };
        Ok(serde_json::json!({
            "kind": entry.kind.as_db(),
            "path": path,
            "device": device,
            "computeType": compute,
            "language": entry.language,
        }))
    }

    pub fn save_load_test(&self, id: &str, result: &Value) -> AppResult<()> {
        self.db.with(|c| {
            c.execute(
                "UPDATE models SET load_test_json = ?2, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id = ?1",
                params![id, result.to_string()],
            )?;
            Ok(())
        })?;
        (self.emit)(&ModelEvent::Changed { id: id.to_string() });
        Ok(())
    }

    pub fn hf(&self) -> &HfClient {
        &self.hf
    }
}

/// Runs model downloads on the job queue's IO lane.
pub struct DownloadJob(pub Arc<ModelManager>);

impl JobHandler for DownloadJob {
    fn run(&self, ctx: &JobContext) -> AppResult<()> {
        let id = ctx.model_id.as_deref().ok_or_else(|| AppError::InvalidInput("作業缺少模型".into()))?;
        let entry = catalog_entry(id)?;
        self.0.run_download(entry, ctx.cancel_flag(), &|stage, p| ctx.progress(stage, p))
    }

    fn finished(&self, ctx: &JobContext, result: &AppResult<()>) {
        if let Some(entry) = ctx.model_id.as_deref().and_then(catalog::find) {
            self.0.finish_download(entry, result);
        }
    }

    fn dropped(&self, model_id: Option<&str>, _meeting_id: Option<&str>) {
        if let Some(entry) = model_id.and_then(catalog::find) {
            self.0.finish_download(entry, &Err(crate::jobs::cancelled()));
        }
    }
}

fn part_path(staging: &Path, rel: &str) -> PathBuf {
    staging.join(format!("{rel}.part"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manager() -> (Arc<ModelManager>, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(Db::open(&dir.path().join("t.db")).unwrap());
        let m = ModelManager::new(dir.path().join("models"), db, Box::new(|_: &ModelEvent| {})).unwrap();
        (m, dir)
    }

    #[test]
    fn catalog_rows_and_recovery() {
        let (m, _dir) = manager();
        let list = m.list(None, &[]).unwrap();
        assert_eq!(list.len(), CATALOG.len());
        let vad = list.iter().find(|v| v.entry.id == "vad-silero").unwrap();
        assert!(matches!(vad.status, ModelStatus::Bundled));
        let qwen = list.iter().find(|v| v.entry.id == "summary-qwen3-4b").unwrap();
        assert!(matches!(qwen.status, ModelStatus::Unavailable));

        // A download cut off by a crash comes back paused; a "ready" model
        // whose folder vanished comes back as not downloaded.
        m.db.with(|c| {
            c.execute("UPDATE models SET status = 'downloading' WHERE id = 'asr-small'", [])?;
            c.execute("UPDATE models SET status = 'ready', is_default = 1 WHERE id = 'asr-large-v3'", [])?;
            Ok(())
        })
        .unwrap();
        m.db.with(|c| m.sync_catalog(c)).unwrap();
        let list = m.list(None, &[]).unwrap();
        let small = list.iter().find(|v| v.entry.id == "asr-small").unwrap();
        assert!(matches!(small.status, ModelStatus::Paused));
        let large = list.iter().find(|v| v.entry.id == "asr-large-v3").unwrap();
        assert!(matches!(large.status, ModelStatus::NotDownloaded));
        assert!(!large.is_default);
    }

    #[test]
    fn one_default_per_kind_and_language() {
        let (m, _dir) = manager();
        m.set_default("asr-large-v3").unwrap();
        m.set_default("asr-large-v3-turbo").unwrap();
        m.set_default("align-zh").unwrap();
        m.set_default("align-en").unwrap();
        let list = m.list(None, &[]).unwrap();
        let defaults: Vec<_> = list.iter().filter(|v| v.is_default).map(|v| v.entry.id).collect();
        assert_eq!(defaults, ["asr-large-v3-turbo", "align-zh", "align-en"]);
    }

    #[test]
    fn verify_detects_tampering() {
        let (m, _dir) = manager();
        let dir = m.model_dir("asr-small");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.json"), b"hello\n").unwrap();
        let manifest = Manifest {
            repo: "x/y".into(),
            revision: "abc".into(),
            files: vec![ManifestFile {
                path: "config.json".into(),
                size: 6,
                sha256: None,
                git_oid: "ce013625030ba8dba906f756967f9e9ca394464a".into(),
            }],
            downloaded_at: String::new(),
        };
        fs::write(dir.join(MANIFEST), serde_json::to_vec(&manifest).unwrap()).unwrap();
        m.verify("asr-small").unwrap();
        fs::write(dir.join("config.json"), b"hellO\n").unwrap();
        assert_eq!(m.verify("asr-small").unwrap_err().code(), "INTEGRITY");
        let small = m.list(None, &[]).unwrap().into_iter().find(|v| v.entry.id == "asr-small").unwrap();
        assert!(matches!(small.status, ModelStatus::Error));
        m.delete("asr-small", false).unwrap();
        assert!(!dir.exists());
    }
}
