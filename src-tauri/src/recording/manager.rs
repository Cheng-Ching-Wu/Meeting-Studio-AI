//! The app's single recording: starts the engine, keeps the session row and
//! chunk rows current, emits `recording://status` ten times a second, pauses
//! by itself when a device goes away, keeps Windows awake, and stops before
//! the disk runs out. Recording runs in the backend, independent of pages.
//! Stopping queues the finalize job ([`super::finalize`]).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use rusqlite::OptionalExtension;
use serde_json::json;

use super::capture::{DeviceChoice, DeviceInfo};
use super::session::{LostTrack, Monitor, Recorder, RecorderConfig, TrackReport, TrackStatus};
use super::store::{self, SessionInfo, Status};
use super::writer::{ChunkEvent, ChunkSink, Track};
use super::CHUNK_SECS;
use crate::db::{self, Db};
use crate::error::{AppError, AppResult};
use crate::jobs::{JobKind, JobQueue, JobView};
use crate::paths::AppPaths;

const TICK: Duration = Duration::from_millis(100);
const SAVE_EVERY: Duration = Duration::from_secs(10);
const DISK_EVERY: Duration = Duration::from_secs(5);
/// Warn below this much free space…
pub const DISK_LOW_BYTES: u64 = 1 << 30;
/// …and stop (keeping what was recorded) below this.
pub const DISK_STOP_BYTES: u64 = 300 << 20;

pub type Emitter = Arc<dyn Fn(&str, serde_json::Value) + Send + Sync>;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartRequest {
    /// `None`: do not record this track.
    pub mic: Option<DeviceChoice>,
    pub system: Option<DeviceChoice>,
}

/// Why the recording paused by itself.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Interruption {
    pub tracks: Vec<LostTrack>,
    pub message: String,
}

impl Interruption {
    fn device_lost(tracks: Vec<LostTrack>) -> Self {
        let message = tracks
            .iter()
            .map(|t| {
                let what = match t.track {
                    Track::Mic => "麥克風",
                    Track::System => "系統音訊的輸出裝置",
                };
                if t.follows_default {
                    format!("{what}「{}」已中斷，或 Windows 預設裝置已變更。按「繼續」會改錄目前的預設裝置。", t.device_name)
                } else {
                    format!("{what}「{}」已中斷，可能被拔除或停用。重新接上後按「繼續」。", t.device_name)
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        Self { tracks, message }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordingView {
    pub session_id: String,
    pub started_at: String,
    pub paused: bool,
    pub recorded_ms: u64,
    pub tracks: Vec<TrackStatus>,
    pub interruption: Option<Interruption>,
    pub disk_free_bytes: Option<u64>,
    pub disk_low: bool,
    /// Disk use of the raw chunks per hour, all tracks.
    pub bytes_per_hour: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StopReport {
    pub session_id: String,
    pub recorded_ms: u64,
    pub tracks: Vec<TrackReport>,
    /// Set when the app stopped the recording itself.
    pub reason: Option<String>,
    /// The finalize job; None when it could not be queued (the session then
    /// waits in the unfinished list).
    pub job: Option<JobView>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorFailure {
    pub track: Track,
    pub code: String,
    pub message: String,
}

struct Active {
    session_id: String,
    started_at: String,
    recorder: Recorder,
    interruption: Option<Interruption>,
    disk_free: Option<u64>,
    /// Tells the ticker of this session to quit.
    ended: Arc<AtomicBool>,
}

impl Active {
    fn view(&self, tracks: Vec<TrackStatus>, recorded_ms: u64, paused: bool) -> RecordingView {
        let bytes_per_hour = tracks.iter().map(|t| t.sample_rate as u64 * t.channels as u64 * 2 * 3600).sum();
        RecordingView {
            session_id: self.session_id.clone(),
            started_at: self.started_at.clone(),
            paused,
            recorded_ms,
            tracks,
            interruption: self.interruption.clone(),
            disk_free_bytes: self.disk_free,
            disk_low: self.disk_free.is_some_and(|f| f < DISK_LOW_BYTES),
            bytes_per_hour,
        }
    }

    fn snapshot(&self) -> RecordingView {
        let st = self.recorder.status();
        self.view(st.tracks, st.recorded_ms, st.paused)
    }
}

pub struct RecordingManager {
    paths: AppPaths,
    db: Arc<Db>,
    jobs: Arc<JobQueue>,
    emit: Emitter,
    active: Mutex<Option<Active>>,
    monitor: Mutex<Option<Monitor>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn not_recording() -> AppError {
    AppError::coded("RECORDING_NOT_ACTIVE", "目前沒有進行中的錄音")
}

impl RecordingManager {
    pub fn new(paths: AppPaths, db: Arc<Db>, jobs: Arc<JobQueue>, emit: Emitter) -> Arc<Self> {
        Arc::new(Self { paths, db, jobs, emit, active: Mutex::new(None), monitor: Mutex::new(None) })
    }

    pub fn is_active(&self) -> bool {
        lock(&self.active).is_some()
    }

    pub fn status(&self) -> Option<RecordingView> {
        lock(&self.active).as_ref().map(Active::snapshot)
    }

    /// Live levels for the chosen devices, sent as `recording://monitor`.
    pub fn monitor_start(&self, mic: Option<DeviceChoice>, system: Option<DeviceChoice>) -> AppResult<Vec<MonitorFailure>> {
        if self.is_active() {
            return Err(AppError::coded("RECORDING_ACTIVE", "錄音中無法試聽裝置"));
        }
        let mut slot = lock(&self.monitor);
        *slot = None; // release the previous devices first
        let emit = self.emit.clone();
        let (monitor, failed) = Monitor::start(
            mic.as_ref(),
            system.as_ref(),
            TICK,
            Box::new(move |levels| emit("recording://monitor", json!(levels))),
        );
        *slot = Some(monitor);
        Ok(failed
            .into_iter()
            .map(|(track, e)| MonitorFailure { track, code: e.code().to_string(), message: e.to_string() })
            .collect())
    }

    pub fn monitor_stop(&self) {
        *lock(&self.monitor) = None;
    }

    pub fn start(self: &Arc<Self>, req: StartRequest) -> AppResult<RecordingView> {
        let mut slot = lock(&self.active);
        if slot.is_some() {
            return Err(AppError::coded("RECORDING_ACTIVE", "已經在錄音中"));
        }
        self.monitor_stop();
        let free = crate::hardware::free_space(&self.paths.data_dir);
        if free.is_some_and(|f| f < DISK_STOP_BYTES) {
            return Err(AppError::coded("RECORDING_DISK_FULL", "資料磁碟的剩餘空間不足 300 MB，請先清出空間再錄音"));
        }

        let session_id = db::new_id();
        let meeting_id = db::new_id();
        self.db.with(|c| store::create(c, &session_id, &meeting_id, None, None))?;
        let sink: ChunkSink = {
            let (db, sid, mid) = (self.db.clone(), session_id.clone(), meeting_id.clone());
            Arc::new(move |ev: &ChunkEvent| {
                if let Err(e) = db.with(|c| store::record_chunk(c, &sid, &mid, ev)) {
                    tracing::warn!(code = e.code(), "recording chunk row not saved: {e}");
                }
            })
        };
        let dir = store::recording_dir(&self.paths, &meeting_id);
        let recorder = match Recorder::start(
            RecorderConfig { dir: dir.clone(), mic: req.mic, system: req.system, chunk_secs: CHUNK_SECS },
            sink,
        ) {
            Ok(r) => r,
            Err(e) => {
                // Nothing was recorded: leave no trace.
                let _ = self.db.with(|c| Ok(c.execute("DELETE FROM recording_sessions WHERE id = ?1", [&session_id])?));
                let _ = std::fs::remove_dir_all(self.paths.meetings_dir.join(&meeting_id));
                return Err(e);
            }
        };
        let st = recorder.status();
        let device = |t: Track| -> Option<DeviceInfo> { st.tracks.iter().find(|x| x.track == t).map(|x| x.device.clone()) };
        let (mic, system) = (device(Track::Mic), device(Track::System));
        self.db.with(|c| store::set_devices(c, &session_id, mic.as_ref(), system.as_ref()))?;

        let ended = Arc::new(AtomicBool::new(false));
        let active = Active {
            session_id: session_id.clone(),
            started_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            recorder,
            interruption: None,
            disk_free: free,
            ended: ended.clone(),
        };
        let view = active.snapshot();
        *slot = Some(active);
        drop(slot);

        let me = self.clone();
        std::thread::Builder::new()
            .name("rec-ticker".into())
            .spawn(move || me.tick_loop(session_id, ended))?;
        (self.emit)("recording://status", json!(view));
        Ok(view)
    }

    fn event(&self, session_id: &str, event: serde_json::Value) {
        if let Err(e) = self.db.with(|c| store::add_event(c, session_id, &event)) {
            tracing::warn!(code = e.code(), "recording event not saved: {e}");
        }
    }

    fn save_progress(&self, session_id: &str, recorded_ms: u64, paused: bool) {
        let status = if paused { Status::Paused } else { Status::Recording };
        if let Err(e) = self.db.with(|c| store::set_progress(c, session_id, recorded_ms, status)) {
            tracing::warn!(code = e.code(), "recording progress not saved: {e}");
        }
    }

    pub fn pause(&self) -> AppResult<RecordingView> {
        let mut slot = lock(&self.active);
        let a = slot.as_mut().ok_or_else(not_recording)?;
        a.recorder.pause();
        let view = a.snapshot();
        self.event(&a.session_id, json!({ "type": "pause", "atMs": view.recorded_ms }));
        self.save_progress(&a.session_id, view.recorded_ms, true);
        drop(slot);
        (self.emit)("recording://status", json!(view));
        Ok(view)
    }

    pub fn resume(&self) -> AppResult<RecordingView> {
        let mut slot = lock(&self.active);
        let a = slot.as_mut().ok_or_else(not_recording)?;
        let reopened: Vec<Track> = a.recorder.lost_tracks().iter().map(|t| t.track).collect();
        a.recorder.resume()?;
        a.interruption = None;
        let view = a.snapshot();
        if !reopened.is_empty() {
            let devices: Vec<_> = view
                .tracks
                .iter()
                .filter(|t| reopened.contains(&t.track))
                .map(|t| json!({ "track": t.track, "device": t.device.name, "sampleRate": t.sample_rate, "channels": t.channels }))
                .collect();
            self.event(&a.session_id, json!({ "type": "deviceReopened", "atMs": view.recorded_ms, "tracks": devices }));
        }
        self.event(&a.session_id, json!({ "type": "resume", "atMs": view.recorded_ms }));
        self.save_progress(&a.session_id, view.recorded_ms, false);
        drop(slot);
        (self.emit)("recording://status", json!(view));
        Ok(view)
    }

    /// Stop, keep the recording and queue its finalize job.
    pub fn stop(&self) -> AppResult<StopReport> {
        self.stop_with(None)
    }

    fn stop_with(&self, reason: Option<String>) -> AppResult<StopReport> {
        let active = lock(&self.active).take().ok_or_else(not_recording)?;
        active.ended.store(true, Ordering::Relaxed);
        let session_id = active.session_id.clone();
        let tracks = active.recorder.stop();
        let recorded_ms =
            tracks.iter().filter_map(|t| t.summary.as_ref()).map(|s| s.recorded_ns / 1_000_000).max().unwrap_or(0);
        let summary: Vec<_> = tracks
            .iter()
            .map(|t| {
                json!({
                    "track": t.track,
                    "frames": t.summary.as_ref().map(|s| s.stats.frames),
                    // Wall-clock length: finalize corrects drift against it.
                    "recordedNs": t.summary.as_ref().map(|s| s.recorded_ns),
                    "sampleRate": t.summary.as_ref().map(|s| s.sample_rate),
                    "gaps": t.summary.as_ref().map(|s| s.stats.gaps),
                    "filledFrames": t.summary.as_ref().map(|s| s.stats.filled_frames),
                    "droppedPackets": t.dropped_packets,
                    "xruns": t.xruns,
                    "error": t.error,
                })
            })
            .collect();
        self.event(&session_id, json!({ "type": "stop", "atMs": recorded_ms, "reason": reason, "tracks": summary }));
        let saved = self.db.with(|c| {
            store::set_progress(c, &session_id, recorded_ms, Status::Interrupted)?;
            store::set_status(c, &session_id, Status::Interrupted, None)
        });
        if let Err(e) = saved {
            tracing::warn!(code = e.code(), "stopped recording not saved: {e}");
        }
        (self.emit)("recording://status", serde_json::Value::Null);
        tracing::info!(recorded_ms, "recording stopped");
        // At app exit the job could not run; the next start lists the session.
        let job = if reason.as_deref() == Some("app_exit") {
            None
        } else {
            self.finalize(&session_id)
                .inspect_err(|e| tracing::warn!(code = e.code(), "finalize not queued: {e}"))
                .ok()
        };
        Ok(StopReport { session_id, recorded_ms, tracks, reason, job })
    }

    /// Queue (or resume) the finalize job of an unfinished session.
    pub fn finalize(&self, session_id: &str) -> AppResult<JobView> {
        let session = self.db.with(|c| store::get(c, session_id))?;
        if session.status != Status::Interrupted.as_str() {
            return Err(AppError::coded("RECORDING_BUSY", "這段錄音正在整理中，或已經不在未完成清單"));
        }
        // One job per session: reuse one that is waiting or was cut short.
        let existing: Option<(String, String)> = self.db.with(|c| {
            Ok(c.query_row(
                "SELECT id, status FROM processing_jobs
                 WHERE kind = 'import' AND json_valid(params_json) AND json_extract(params_json, '$.sessionId') = ?1
                   AND status IN ('queued','running','interrupted')
                 ORDER BY created_at DESC LIMIT 1",
                [session_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
        })?;
        match existing {
            Some((id, status)) => {
                if status == "interrupted" {
                    self.jobs.retry(&id)?;
                }
                self.jobs.get(&id)
            }
            None => self.jobs.enqueue(JobKind::Import, None, None, &json!({ "sessionId": session_id })),
        }
    }

    /// App exit: never leave a recording with unclosed chunks.
    pub fn shutdown(&self) {
        self.monitor_stop();
        if self.is_active() {
            let _ = self.stop_with(Some("app_exit".into()));
        }
    }

    pub fn pending(&self) -> AppResult<Vec<SessionInfo>> {
        self.db.with(|c| store::interrupted(c))
    }

    fn tick_loop(self: Arc<Self>, session_id: String, ended: Arc<AtomicBool>) {
        power::keep_awake(true);
        let mut last_save = Instant::now();
        let mut last_disk = Instant::now();
        loop {
            std::thread::sleep(TICK);
            if ended.load(Ordering::Relaxed) {
                break;
            }
            let mut stop_reason = None;
            let view = {
                let mut slot = lock(&self.active);
                let Some(a) = slot.as_mut().filter(|a| a.session_id == session_id) else { break };
                let lost = a.recorder.lost_tracks();
                if !lost.is_empty() && a.interruption.is_none() {
                    a.recorder.pause();
                    let at = a.recorder.status().recorded_ms;
                    let tracks: Vec<_> = lost.iter().map(|t| t.track).collect();
                    self.event(&session_id, json!({ "type": "deviceLost", "atMs": at, "tracks": tracks }));
                    tracing::warn!(?tracks, "recording paused: device lost");
                    a.interruption = Some(Interruption::device_lost(lost));
                    last_save = Instant::now() - SAVE_EVERY; // save the pause now
                }
                if last_disk.elapsed() >= DISK_EVERY {
                    last_disk = Instant::now();
                    a.disk_free = crate::hardware::free_space(&self.paths.data_dir);
                }
                let view = a.snapshot();
                if last_save.elapsed() >= SAVE_EVERY {
                    last_save = Instant::now();
                    self.save_progress(&session_id, view.recorded_ms, view.paused);
                }
                if a.disk_free.is_some_and(|f| f < DISK_STOP_BYTES) {
                    stop_reason = Some("diskFull");
                } else if view.tracks.iter().any(|t| t.error.is_some()) {
                    stop_reason = Some("writeFailed");
                }
                view
            };
            (self.emit)("recording://status", json!(view));
            if let Some(reason) = stop_reason {
                tracing::warn!(reason, "recording stopped automatically");
                if let Ok(report) = self.stop_with(Some(reason.into())) {
                    let message = match reason {
                        "diskFull" => "資料磁碟的剩餘空間不足 300 MB，已自動停止錄音並保留已錄的內容",
                        _ => "錄音檔無法寫入，已停止錄音並保留已錄的內容",
                    };
                    (self.emit)("recording://notice", json!({ "kind": reason, "message": message, "report": report }));
                }
                break;
            }
        }
        power::keep_awake(false);
    }
}

mod power {
    /// Keep the system from sleeping while this thread asks it to. The
    /// display may still turn off; recording does not need it.
    pub fn keep_awake(on: bool) {
        #[cfg(windows)]
        {
            use windows::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
            let flags = if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS };
            // SAFETY: no pointers; the previous state is not needed.
            if unsafe { SetThreadExecutionState(flags) }.0 == 0 {
                tracing::warn!(on, "SetThreadExecutionState failed");
            }
        }
        #[cfg(not(windows))]
        let _ = on;
    }
}
