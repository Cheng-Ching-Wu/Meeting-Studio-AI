//! Background jobs (F-15): persisted in `processing_jobs`, run by kind on
//! one of two lanes.
//!
//! - GPU lane: one job at a time. Recognition, diarization and summaries
//!   each need most of a small card's VRAM (docs/PHASE0_REPORT.md 4.7).
//! - IO lane: downloads, imports, exports; a few in parallel.
//!
//! A job that was running when the app stopped is marked `interrupted` on
//! the next start and waits for the user to resume it; it is never re-run
//! silently. Retrying keeps the job's checkpoint, so handlers can continue
//! where they stopped.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;
use serde_json::Value;

use crate::db::{self, Db};
use crate::error::{AppError, AppResult};

/// Progress is written to the database at most this often; events are sent more often.
const PERSIST_INTERVAL: Duration = Duration::from_secs(1);
const EVENT_INTERVAL: Duration = Duration::from_millis(250);
const IO_SLOTS: usize = 2;
const GPU_SLOTS: usize = 1;
/// Finished jobs kept in the list.
const RECENT_LIMIT: i64 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    Import,
    Transcribe,
    Diarize,
    Summarize,
    ModelDownload,
    Export,
    Backup,
}

impl JobKind {
    pub fn as_db(self) -> &'static str {
        match self {
            JobKind::Import => "import",
            JobKind::Transcribe => "transcribe",
            JobKind::Diarize => "diarize",
            JobKind::Summarize => "summarize",
            JobKind::ModelDownload => "model_download",
            JobKind::Export => "export",
            JobKind::Backup => "backup",
        }
    }

    fn from_db(s: &str) -> Option<Self> {
        Some(match s {
            "import" => JobKind::Import,
            "transcribe" => JobKind::Transcribe,
            "diarize" => JobKind::Diarize,
            "summarize" => JobKind::Summarize,
            "model_download" => JobKind::ModelDownload,
            "export" => JobKind::Export,
            "backup" => JobKind::Backup,
            _ => return None,
        })
    }

    pub fn lane(self) -> Lane {
        match self {
            JobKind::Transcribe | JobKind::Diarize | JobKind::Summarize => Lane::Gpu,
            _ => Lane::Io,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lane {
    Gpu,
    Io,
}

impl Lane {
    fn slots(self) -> usize {
        match self {
            Lane::Gpu => GPU_SLOTS,
            Lane::Io => IO_SLOTS,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobView {
    pub id: String,
    pub kind: JobKind,
    pub status: String,
    pub stage: Option<String>,
    /// 0..1, or None when the work cannot be measured (indeterminate).
    pub progress: Option<f64>,
    pub meeting_id: Option<String>,
    /// For labelling the job; None once the meeting is gone.
    pub meeting_title: Option<String>,
    pub model_id: Option<String>,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    pub attempts: i64,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub is_preview: bool,
    /// A `backup` job copying the data for a move.
    pub is_relocate: bool,
    pub is_merge_import: bool,
    pub is_track_import: bool,
    /// An `export` job saving the meeting's audio.
    pub is_audio_export: bool,
}

const VIEW_COLUMNS: &str = "id, kind, status, stage, progress, meeting_id, model_id, error_code, error_message,
     attempts, created_at, started_at, finished_at,
     (SELECT title FROM meetings WHERE meetings.id = processing_jobs.meeting_id),
     CASE WHEN kind = 'summarize' AND json_valid(params_json)
       THEN json_type(params_json, '$.preview') IS NOT NULL ELSE 0 END,
     CASE WHEN kind = 'backup' AND json_valid(params_json)
       THEN json_extract(params_json, '$.mode') IS 'relocate' ELSE 0 END,
     CASE WHEN kind = 'import' AND json_valid(params_json)
       THEN coalesce(json_extract(params_json, '$.mode') = 'merge', 0) ELSE 0 END,
     CASE WHEN kind = 'import' AND json_valid(params_json)
       THEN coalesce(json_extract(params_json, '$.mode') = 'tracks', 0) ELSE 0 END,
     CASE WHEN kind = 'export' AND json_valid(params_json)
       THEN json_type(params_json, '$.audio') IS NOT NULL ELSE 0 END";

fn view_from_row(r: &Row<'_>) -> rusqlite::Result<JobView> {
    let kind: String = r.get(1)?;
    Ok(JobView {
        id: r.get(0)?,
        kind: JobKind::from_db(&kind).unwrap_or(JobKind::Import),
        status: r.get(2)?,
        stage: r.get(3)?,
        progress: r.get(4)?,
        meeting_id: r.get(5)?,
        model_id: r.get(6)?,
        error_code: r.get(7)?,
        error_message: r.get(8)?,
        attempts: r.get(9)?,
        created_at: r.get(10)?,
        started_at: r.get(11)?,
        finished_at: r.get(12)?,
        meeting_title: r.get(13)?,
        is_preview: r.get(14)?,
        is_relocate: r.get(15)?,
        is_merge_import: r.get(16)?,
        is_track_import: r.get(17)?,
        is_audio_export: r.get(18)?,
    })
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum JobEvent {
    Changed { job: JobView },
}

/// What a handler sees while it runs.
pub struct JobContext {
    pub id: String,
    pub kind: JobKind,
    pub meeting_id: Option<String>,
    pub model_id: Option<String>,
    pub params: Value,
    /// Saved by an earlier attempt, if any.
    pub checkpoint: Option<Value>,
    cancel: Arc<AtomicBool>,
    queue: Arc<JobQueue>,
    last_persist: Mutex<Instant>,
    last_event: Mutex<Instant>,
    last_stage: Mutex<Option<String>>,
}

impl JobContext {
    pub fn cancel_flag(&self) -> &AtomicBool {
        &self.cancel
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn check_cancelled(&self) -> AppResult<()> {
        if self.is_cancelled() { Err(cancelled()) } else { Ok(()) }
    }

    /// Report the current stage and progress (None = indeterminate).
    /// Throttled; a new stage is always recorded.
    pub fn progress(&self, stage: &str, fraction: Option<f64>) {
        let fraction = fraction.map(|f| f.clamp(0.0, 1.0));
        let now = Instant::now();
        let stage_changed = {
            let mut last = self.last_stage.lock().unwrap_or_else(|e| e.into_inner());
            let changed = last.as_deref() != Some(stage);
            if changed {
                *last = Some(stage.to_string());
            }
            changed
        };
        let persist = stage_changed || {
            let mut last = self.last_persist.lock().unwrap_or_else(|e| e.into_inner());
            let due = now.duration_since(*last) >= PERSIST_INTERVAL;
            if due {
                *last = now;
            }
            due
        };
        let emit = persist || {
            let mut last = self.last_event.lock().unwrap_or_else(|e| e.into_inner());
            let due = now.duration_since(*last) >= EVENT_INTERVAL;
            if due {
                *last = now;
            }
            due
        };
        if persist {
            let _ = self.queue.db.with(|c| {
                c.execute(
                    "UPDATE processing_jobs SET stage = ?2, progress = ?3, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now')
                     WHERE id = ?1",
                    params![self.id, stage, fraction],
                )?;
                Ok(())
            });
        }
        if emit {
            if let Ok(mut job) = self.queue.get(&self.id) {
                // Between persists the row lags behind; send what we know now.
                job.stage = Some(stage.to_string());
                job.progress = fraction;
                (self.queue.emit)(&JobEvent::Changed { job });
            }
        }
    }

    /// Persist resumable state; a retry receives it as `checkpoint`.
    pub fn save_checkpoint(&self, checkpoint: &Value) -> AppResult<()> {
        self.queue.db.with(|c| write_checkpoint(c, &self.id, checkpoint))
    }

    /// Announce a successor only after the transaction that queued it has committed.
    pub(crate) fn announce_queued(&self, job: &JobView) {
        self.queue.announce_queued(job);
    }
}

pub(crate) fn write_checkpoint(c: &Connection, id: &str, checkpoint: &Value) -> AppResult<()> {
    c.execute(
        "UPDATE processing_jobs SET checkpoint_json = ?2 WHERE id = ?1",
        params![id, checkpoint.to_string()],
    )?;
    Ok(())
}

pub fn cancelled() -> AppError {
    AppError::coded("CANCELLED", "已取消")
}

pub trait JobHandler: Send + Sync {
    /// Runs on its own thread. Return `cancelled()` when stopping early.
    fn run(&self, ctx: &JobContext) -> AppResult<()>;
    /// Called after the job ends in any way (success, failure, cancel).
    fn finished(&self, _ctx: &JobContext, _result: &AppResult<()>) {}
    /// Called when a job that is not running (queued or interrupted) is
    /// cancelled, so whatever it was for can drop its "in progress" state.
    fn dropped(&self, _model_id: Option<&str>, _meeting_id: Option<&str>) {}
}

type Emit = Box<dyn Fn(&JobEvent) + Send + Sync>;

#[derive(Default)]
struct Running {
    jobs: HashMap<String, (Lane, Arc<AtomicBool>)>,
    shutting_down: bool,
}

pub struct JobQueue {
    db: Arc<Db>,
    handlers: Mutex<HashMap<JobKind, Arc<dyn JobHandler>>>,
    running: Mutex<Running>,
    wake: Condvar,
    emit: Emit,
}

impl JobQueue {
    pub fn new(db: Arc<Db>, emit: Emit) -> AppResult<Arc<Self>> {
        let q = Arc::new(Self {
            db,
            handlers: Mutex::default(),
            running: Mutex::default(),
            wake: Condvar::new(),
            emit,
        });
        q.db.with(recover_interrupted)?;
        Ok(q)
    }

    pub fn register(&self, kind: JobKind, handler: Arc<dyn JobHandler>) {
        if let Ok(mut h) = self.handlers.lock() {
            h.insert(kind, handler);
        }
    }

    /// Start the scheduler thread. Call after all handlers are registered.
    pub fn start(self: &Arc<Self>) {
        let this = Arc::clone(self);
        let _ = std::thread::Builder::new().name("job-scheduler".into()).spawn(move || this.schedule_loop());
    }

    /// Stop starting new jobs and ask running ones to stop (app exit).
    /// Jobs left running are marked interrupted on the next start.
    pub fn shutdown(&self) {
        let mut r = self.running.lock().unwrap_or_else(|e| e.into_inner());
        r.shutting_down = true;
        for (_, flag) in r.jobs.values() {
            flag.store(true, Ordering::Relaxed);
        }
        self.wake.notify_all();
    }

    pub fn enqueue(
        &self,
        kind: JobKind,
        meeting_id: Option<&str>,
        model_id: Option<&str>,
        params: &Value,
    ) -> AppResult<JobView> {
        let job = self.db.with(|c| Self::insert_queued(c, kind, meeting_id, model_id, params))?;
        self.announce_queued(&job);
        Ok(job)
    }

    pub(crate) fn insert_queued(
        c: &Connection,
        kind: JobKind,
        meeting_id: Option<&str>,
        model_id: Option<&str>,
        params: &Value,
    ) -> AppResult<JobView> {
        let id = db::new_id();
        c.execute(
            "INSERT INTO processing_jobs (id, kind, meeting_id, model_id, params_json) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, kind.as_db(), meeting_id, model_id, params.to_string()],
        )?;
        Self::get_record(c, &id)
    }

    fn announce_queued(&self, job: &JobView) {
        tracing::info!(job = %job.id, kind = job.kind.as_db(), "job queued");
        (self.emit)(&JobEvent::Changed { job: job.clone() });
        self.wake.notify_all();
    }

    pub fn get(&self, id: &str) -> AppResult<JobView> {
        self.db.with(|c| Self::get_record(c, id))
    }

    fn get_record(c: &Connection, id: &str) -> AppResult<JobView> {
        c.query_row(&format!("SELECT {VIEW_COLUMNS} FROM processing_jobs WHERE id = ?1"), [id], view_from_row)
            .optional()?
            .ok_or_else(|| AppError::NotFound("此作業".into()))
    }

    /// Any job queued or running (the mini window has something to show).
    pub fn has_active(&self) -> AppResult<bool> {
        self.db.with(|c| {
            let n: i64 =
                c.query_row("SELECT COUNT(*) FROM processing_jobs WHERE status IN ('queued','running')", [], |r| r.get(0))?;
            Ok(n > 0)
        })
    }

    /// Models with an unfinished (queued or running) job of `kind`.
    pub fn busy_models(&self, kind: JobKind) -> AppResult<Vec<String>> {
        self.db.with(|c| {
            let mut s = c.prepare(
                "SELECT DISTINCT model_id FROM processing_jobs
                 WHERE kind = ?1 AND model_id IS NOT NULL AND status IN ('queued','running')",
            )?;
            let ids = s.query_map([kind.as_db()], |r| r.get(0))?.collect::<Result<Vec<String>, _>>()?;
            Ok(ids)
        })
    }

    /// Unfinished jobs first (oldest first), then recent finished ones.
    pub fn list(&self) -> AppResult<Vec<JobView>> {
        self.db.with(|c| {
            let mut out = Vec::new();
            let mut active = c.prepare(&format!(
                "SELECT {VIEW_COLUMNS} FROM processing_jobs
                 WHERE status IN ('queued','running','paused','interrupted') ORDER BY created_at"
            ))?;
            for j in active.query_map([], view_from_row)? {
                out.push(j?);
            }
            let mut done = c.prepare(&format!(
                "SELECT {VIEW_COLUMNS} FROM processing_jobs
                 WHERE status IN ('succeeded','failed','cancelled') ORDER BY COALESCE(finished_at, updated_at) DESC LIMIT ?1"
            ))?;
            for j in done.query_map([RECENT_LIMIT], view_from_row)? {
                out.push(j?);
            }
            Ok(out)
        })
    }

    /// The most recent job of `kind` for this model, if any.
    pub fn latest_for_model(&self, kind: JobKind, model_id: &str) -> AppResult<Option<JobView>> {
        self.db.with(|c| {
            Ok(c.query_row(
                &format!(
                    "SELECT {VIEW_COLUMNS} FROM processing_jobs
                     WHERE kind = ?1 AND model_id = ?2 ORDER BY created_at DESC LIMIT 1"
                ),
                params![kind.as_db(), model_id],
                view_from_row,
            )
            .optional()?)
        })
    }

    pub fn cancel(&self, id: &str) -> AppResult<()> {
        let r = self.running.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, flag)) = r.jobs.get(id) {
            flag.store(true, Ordering::Relaxed);
            tracing::info!(job = %id, "cancel requested");
            return Ok(());
        }
        drop(r);
        let changed = self.db.with(|c| {
            Ok(c.execute(
                "UPDATE processing_jobs SET status = 'cancelled', finished_at = strftime('%Y-%m-%dT%H:%M:%fZ','now'),
                   updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now')
                 WHERE id = ?1 AND status IN ('queued','paused','interrupted')",
                [id],
            )?)
        })?;
        if changed == 0 {
            return Err(AppError::InvalidInput("此作業已結束，無法取消".into()));
        }
        if let Ok(job) = self.get(id) {
            if let Some(h) = self.handlers.lock().ok().and_then(|h| h.get(&job.kind).cloned()) {
                h.dropped(job.model_id.as_deref(), job.meeting_id.as_deref());
            }
        }
        self.after_change(id);
        Ok(())
    }

    /// Queue a failed, cancelled or interrupted job again, keeping its checkpoint.
    pub fn retry(&self, id: &str) -> AppResult<()> {
        let changed = self.db.with(|c| {
            Ok(c.execute(
                "UPDATE processing_jobs SET status = 'queued', error_code = NULL, error_message = NULL,
                   finished_at = NULL, progress = NULL, stage = NULL,
                   updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now')
                 WHERE id = ?1 AND status IN ('failed','cancelled','interrupted')",
                [id],
            )?)
        })?;
        if changed == 0 {
            return Err(AppError::InvalidInput("只有失敗、已取消或中斷的作業可以重試".into()));
        }
        tracing::info!(job = %id, "job requeued");
        self.after_change(id);
        self.wake.notify_all();
        Ok(())
    }

    /// Remove a finished job from the list.
    pub fn dismiss(&self, id: &str) -> AppResult<()> {
        let n = self.db.with(|c| {
            Ok(c.execute(
                "DELETE FROM processing_jobs WHERE id = ?1 AND status IN ('succeeded','failed','cancelled')",
                [id],
            )?)
        })?;
        if n == 0 {
            return Err(AppError::InvalidInput("進行中的作業無法移除".into()));
        }
        Ok(())
    }

    /// Remove every finished job from the list; returns how many were removed.
    pub fn dismiss_finished(&self) -> AppResult<usize> {
        self.db.with(|c| {
            Ok(c.execute(
                "DELETE FROM processing_jobs WHERE status IN ('succeeded','failed','cancelled')",
                [],
            )?)
        })
    }

    fn after_change(&self, id: &str) {
        if let Ok(job) = self.get(id) {
            (self.emit)(&JobEvent::Changed { job });
        }
    }

    fn schedule_loop(self: Arc<Self>) {
        loop {
            let mut r = self.running.lock().unwrap_or_else(|e| e.into_inner());
            if r.shutting_down {
                return;
            }
            let started = self.start_ready(&mut r);
            if !started {
                // Woken by enqueue/retry/completion; the timeout is a safety net.
                let (guard, _) = self.wake.wait_timeout(r, Duration::from_secs(10)).unwrap_or_else(|e| e.into_inner());
                drop(guard);
            }
        }
    }

    /// Start every queued job that has a free slot on its lane. Returns
    /// whether anything started.
    fn start_ready(self: &Arc<Self>, r: &mut Running) -> bool {
        let queued: Vec<(String, String)> = match self.db.with(|c| {
            let mut s = c.prepare("SELECT id, kind FROM processing_jobs WHERE status = 'queued' ORDER BY created_at")?;
            let rows = s.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        }) {
            Ok(q) => q,
            Err(e) => {
                tracing::error!("job queue read failed: {e}");
                return false;
            }
        };
        let mut started = false;
        for (id, kind) in queued {
            let Some(kind) = JobKind::from_db(&kind) else { continue };
            let lane = kind.lane();
            if r.jobs.values().filter(|(l, _)| *l == lane).count() >= lane.slots() {
                continue;
            }
            let handler = self.handlers.lock().ok().and_then(|h| h.get(&kind).cloned());
            let Some(handler) = handler else {
                self.fail_unhandled(&id);
                continue;
            };
            match self.claim(&id) {
                Ok(Some(ctx_parts)) => {
                    let cancel = Arc::new(AtomicBool::new(false));
                    r.jobs.insert(id.clone(), (lane, cancel.clone()));
                    self.spawn(id, kind, ctx_parts, cancel, handler);
                    started = true;
                }
                Ok(None) => {}
                Err(e) => tracing::error!(job = %id, "job claim failed: {e}"),
            }
        }
        started
    }

    /// Mark queued → running; returns the job's inputs.
    fn claim(&self, id: &str) -> AppResult<Option<(Option<String>, Option<String>, Value, Option<Value>)>> {
        self.db.with(|c| {
            let n = c.execute(
                "UPDATE processing_jobs SET status = 'running', attempts = attempts + 1,
                   started_at = strftime('%Y-%m-%dT%H:%M:%fZ','now'), updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now')
                 WHERE id = ?1 AND status = 'queued'",
                [id],
            )?;
            if n == 0 {
                return Ok(None);
            }
            Ok(Some(c.query_row(
                "SELECT meeting_id, model_id, params_json, checkpoint_json FROM processing_jobs WHERE id = ?1",
                [id],
                |r| {
                    let params: Option<String> = r.get(2)?;
                    let checkpoint: Option<String> = r.get(3)?;
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        params.and_then(|p| serde_json::from_str(&p).ok()).unwrap_or(Value::Null),
                        checkpoint.and_then(|p| serde_json::from_str(&p).ok()),
                    ))
                },
            )?))
        })
    }

    fn spawn(
        self: &Arc<Self>,
        id: String,
        kind: JobKind,
        (meeting_id, model_id, params, checkpoint): (Option<String>, Option<String>, Value, Option<Value>),
        cancel: Arc<AtomicBool>,
        handler: Arc<dyn JobHandler>,
    ) {
        let queue = Arc::clone(self);
        let past = Instant::now() - PERSIST_INTERVAL;
        let ctx = JobContext {
            id: id.clone(),
            kind,
            meeting_id,
            model_id,
            params,
            checkpoint,
            cancel,
            queue: Arc::clone(self),
            last_persist: Mutex::new(past),
            last_event: Mutex::new(past),
            last_stage: Mutex::new(None),
        };
        let spawned = std::thread::Builder::new().name(format!("job-{}", kind.as_db())).spawn(move || {
            tracing::info!(job = %ctx.id, kind = kind.as_db(), "job started");
            queue.after_change(&ctx.id);
            let started = Instant::now();
            // A panicking handler must not take the queue down with it.
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handler.run(&ctx)))
                .unwrap_or_else(|_| Err(AppError::Internal("作業發生未預期的錯誤".into())));
            handler.finished(&ctx, &result);
            queue.complete(&ctx, &result, started.elapsed());
        });
        if let Err(e) = spawned {
            tracing::error!(job = %id, "job thread spawn failed: {e}");
        }
    }

    fn complete(&self, ctx: &JobContext, result: &AppResult<()>, elapsed: Duration) {
        let shutting_down = self.running.lock().map(|r| r.shutting_down).unwrap_or(false);
        let (status, err) = match result {
            Ok(()) => ("succeeded", None),
            // Stopped by app exit: leave it running so the next start marks it interrupted.
            Err(e) if e.code() == "CANCELLED" && shutting_down => ("running", None),
            Err(e) if e.code() == "CANCELLED" => ("cancelled", None),
            Err(e) => ("failed", Some(e)),
        };
        tracing::info!(job = %ctx.id, status, code = err.map(|e| e.code()), elapsed_ms = elapsed.as_millis() as u64, "job ended");
        if status != "running" {
            let res = self.db.with(|c| {
                c.execute(
                    "UPDATE processing_jobs SET status = ?2, error_code = ?3, error_message = ?4,
                       progress = CASE WHEN ?2 = 'succeeded' THEN 1.0 ELSE progress END,
                       finished_at = strftime('%Y-%m-%dT%H:%M:%fZ','now'), updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now')
                     WHERE id = ?1",
                    params![ctx.id, status, err.map(|e| e.code().to_string()), err.map(|e| e.to_string())],
                )?;
                Ok(())
            });
            if let Err(e) = res {
                tracing::error!(job = %ctx.id, "job status update failed: {e}");
            }
            self.after_change(&ctx.id);
        }
        let mut r = self.running.lock().unwrap_or_else(|e| e.into_inner());
        r.jobs.remove(&ctx.id);
        self.wake.notify_all();
    }

    fn fail_unhandled(&self, id: &str) {
        tracing::error!(job = %id, "no handler for job kind");
        let _ = self.db.with(|c| {
            c.execute(
                "UPDATE processing_jobs SET status = 'failed', error_code = 'UNSUPPORTED',
                   error_message = '此版本無法執行這類作業', finished_at = strftime('%Y-%m-%dT%H:%M:%fZ','now')
                 WHERE id = ?1",
                [id],
            )?;
            Ok(())
        });
        self.after_change(id);
    }
}

/// Jobs still `running` belonged to a process that is gone.
fn recover_interrupted(c: &mut Connection) -> AppResult<()> {
    let n = c.execute(
        "UPDATE processing_jobs SET status = 'interrupted', error_code = 'INTERRUPTED',
           error_message = '應用程式在處理途中關閉，可以繼續執行',
           updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now')
         WHERE status = 'running'",
        [],
    )?;
    if n > 0 {
        tracing::info!(count = n, "jobs interrupted by the last shutdown");
    }
    Ok(())
}

#[cfg(test)]
mod tests;
