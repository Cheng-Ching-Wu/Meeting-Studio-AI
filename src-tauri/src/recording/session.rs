//! The recording engine: one capture stream and one writer thread per track,
//! started against a shared QPC anchor. Pause, resume and stop are stamped
//! with one QPC instant and sent to every writer, so the tracks cut at the
//! same moment and stay aligned. Database bookkeeping lives in `store`.

use std::io;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cpal::traits::StreamTrait;
use serde::Serialize;

use super::capture::{self, CaptureHealth, CaptureRx, DeviceChoice, DeviceInfo};
use super::writer::{ChunkSink, Level, Timeline, Track, TrackStats, TrackSummary, TrackWriter, TrackWriterConfig};
use crate::error::{AppError, AppResult};

const FLUSH_EVERY: Duration = Duration::from_secs(1);
const SYNC_EVERY: Duration = Duration::from_secs(10);
const IDLE_WAIT: Duration = Duration::from_millis(10);

pub struct RecorderConfig {
    /// The session's recording folder; tracks go in `mic/` and `system/`.
    pub dir: PathBuf,
    /// `None` skips the track.
    pub mic: Option<DeviceChoice>,
    pub system: Option<DeviceChoice>,
    pub chunk_secs: u32,
}

#[derive(Debug, Clone, Copy)]
enum Ctl {
    Pause(u64),
    Resume(u64),
    Stop(u64),
}

#[derive(Default)]
struct WriterShared {
    level: Mutex<Level>,
    stats: Mutex<TrackStats>,
    error: Mutex<Option<String>>,
}

struct TrackRuntime {
    track: Track,
    device: DeviceInfo,
    sample_rate: u32,
    channels: u16,
    health: Arc<CaptureHealth>,
    shared: Arc<WriterShared>,
    ctl: Sender<Ctl>,
    join: Option<JoinHandle<io::Result<TrackSummary>>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackStatus {
    pub track: Track,
    pub device: DeviceInfo,
    pub sample_rate: u32,
    pub channels: u16,
    /// Since the previous status call, 0..=1.
    pub peak: f32,
    pub rms: f32,
    pub stats: TrackStats,
    pub dropped_packets: u64,
    pub xruns: u64,
    pub device_lost: bool,
    pub realtime_denied: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecorderStatus {
    pub paused: bool,
    pub recorded_ms: u64,
    pub tracks: Vec<TrackStatus>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackReport {
    pub track: Track,
    pub device: DeviceInfo,
    /// `None` when the writer failed; see `error`.
    pub summary: Option<TrackSummary>,
    pub dropped_packets: u64,
    pub xruns: u64,
    pub device_lost: bool,
    pub realtime_denied: bool,
    pub error: Option<String>,
}

pub struct Recorder {
    streams: Vec<cpal::Stream>,
    tracks: Vec<TrackRuntime>,
    timeline: Timeline,
    stopped: bool,
}

impl Recorder {
    pub fn start(cfg: RecorderConfig, sink: ChunkSink) -> AppResult<Recorder> {
        let mut captures = Vec::new();
        for (track, choice) in [(Track::Mic, &cfg.mic), (Track::System, &cfg.system)] {
            if let Some(choice) = choice {
                captures.push(capture::open(track, choice)?);
            }
        }
        if captures.is_empty() {
            return Err(AppError::InvalidInput("請至少選擇一個要錄的音軌".into()));
        }
        std::fs::create_dir_all(&cfg.dir)?;

        let anchor = captures[0].stream.now().as_nanos() as u64;
        let mut streams = Vec::new();
        let mut tracks = Vec::new();
        for cap in captures {
            let writer = TrackWriter::new(TrackWriterConfig {
                dir: &cfg.dir,
                track: cap.track,
                sample_rate: cap.sample_rate,
                channels: cap.channels,
                chunk_secs: cfg.chunk_secs,
                anchor_ns: anchor,
                sink: sink.clone(),
            });
            let (ctl, ctl_rx) = mpsc::channel();
            let shared = Arc::new(WriterShared::default());
            let thread_shared = shared.clone();
            let rx = cap.rx;
            let join = std::thread::Builder::new()
                .name(format!("rec-writer-{}", cap.track.as_str()))
                .spawn(move || writer_loop(writer, rx, ctl_rx, thread_shared))?;
            tracks.push(TrackRuntime {
                track: cap.track,
                device: cap.device,
                sample_rate: cap.sample_rate,
                channels: cap.channels,
                health: cap.health,
                shared,
                ctl,
                join: Some(join),
            });
            streams.push(cap.stream);
        }
        let mut rec = Recorder { streams, tracks, timeline: Timeline::new(anchor), stopped: false };
        for s in &rec.streams {
            if let Err(e) = s.play() {
                tracing::warn!("capture stream failed to start: {e}");
                rec.shutdown();
                return Err(AppError::coded("RECORDING_DEVICE_FAILED", "無法開始錄音，請換一個裝置或重新連接後再試"));
            }
        }
        tracing::info!(tracks = rec.tracks.len(), "recording started");
        Ok(rec)
    }

    fn now(&self) -> u64 {
        self.streams[0].now().as_nanos() as u64
    }

    pub fn is_paused(&self) -> bool {
        self.timeline.is_paused()
    }

    fn broadcast(&self, c: Ctl) {
        for t in &self.tracks {
            let _ = t.ctl.send(c);
        }
    }

    pub fn pause(&mut self) {
        if !self.stopped && !self.is_paused() {
            let t = self.now();
            self.timeline.pause(t);
            self.broadcast(Ctl::Pause(t));
        }
    }

    pub fn resume(&mut self) {
        if !self.stopped && self.is_paused() {
            let t = self.now();
            self.timeline.resume(t);
            self.broadcast(Ctl::Resume(t));
        }
    }

    /// Current levels (reset by each call), counters and recorded time.
    pub fn status(&self) -> RecorderStatus {
        let recorded_ms = if self.stopped { 0 } else { self.timeline.position(self.now()) / 1_000_000 };
        let tracks = self
            .tracks
            .iter()
            .map(|t| {
                let level = t.shared.level.lock().map(|mut l| l.take()).unwrap_or_default();
                TrackStatus {
                    track: t.track,
                    device: t.device.clone(),
                    sample_rate: t.sample_rate,
                    channels: t.channels,
                    peak: level.peak,
                    rms: level.rms(),
                    stats: t.shared.stats.lock().map(|s| *s).unwrap_or_default(),
                    dropped_packets: t.health.dropped_packets.load(Ordering::Relaxed),
                    xruns: t.health.xruns.load(Ordering::Relaxed),
                    device_lost: t.health.device_lost.load(Ordering::Relaxed),
                    realtime_denied: t.health.realtime_denied.load(Ordering::Relaxed),
                    error: t.shared.error.lock().ok().and_then(|e| e.clone()),
                }
            })
            .collect();
        RecorderStatus { paused: self.is_paused(), recorded_ms, tracks }
    }

    /// Stop capturing, write what is buffered and close every chunk.
    pub fn stop(mut self) -> Vec<TrackReport> {
        self.shutdown()
    }

    fn shutdown(&mut self) -> Vec<TrackReport> {
        if self.stopped {
            return Vec::new();
        }
        self.stopped = true;
        let at = self.now();
        // Dropping a stream joins its audio thread: nothing new reaches the
        // rings after this, so the writers can drain them and finish.
        self.streams.clear();
        self.broadcast(Ctl::Stop(at));
        let reports = self
            .tracks
            .iter_mut()
            .map(|t| {
                let (summary, error) = match t.join.take().map(|j| j.join()) {
                    Some(Ok(Ok(s))) => (Some(s), None),
                    Some(Ok(Err(e))) => (None, Some(e.to_string())),
                    Some(Err(_)) => (None, Some("寫檔執行緒異常結束".to_string())),
                    None => (None, None),
                };
                TrackReport {
                    track: t.track,
                    device: t.device.clone(),
                    summary,
                    dropped_packets: t.health.dropped_packets.load(Ordering::Relaxed),
                    xruns: t.health.xruns.load(Ordering::Relaxed),
                    device_lost: t.health.device_lost.load(Ordering::Relaxed),
                    realtime_denied: t.health.realtime_denied.load(Ordering::Relaxed),
                    error,
                }
            })
            .collect();
        tracing::info!("recording stopped");
        reports
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn writer_loop(mut w: TrackWriter, mut rx: CaptureRx, ctl: Receiver<Ctl>, shared: Arc<WriterShared>) -> io::Result<TrackSummary> {
    let result = run_writer(&mut w, &mut rx, &ctl, &shared);
    match result {
        Ok(()) => w.finish(),
        Err(e) => {
            tracing::error!(track = w.track.as_str(), "recording writer failed: {e}");
            if let Ok(mut slot) = shared.error.lock() {
                *slot = Some(e.to_string());
            }
            // Keep what was written; the header is repaired on recovery.
            let _ = w.flush();
            Err(e)
        }
    }
}

/// Returns when told to stop (after draining the ring) or on a write error.
fn run_writer(w: &mut TrackWriter, rx: &mut CaptureRx, ctl: &Receiver<Ctl>, shared: &WriterShared) -> io::Result<()> {
    let mut buf = Vec::new();
    let mut last_flush = Instant::now();
    let mut last_sync = Instant::now();
    let mut stopping = false;
    // Controls are applied before every packet, so a pause stamped at time
    // T is in place before any packet captured after T is written.
    let apply = |w: &mut TrackWriter, stopping: &mut bool| loop {
        match ctl.try_recv() {
            Ok(Ctl::Pause(t)) => w.pause(t),
            Ok(Ctl::Resume(t)) => w.resume(t),
            Ok(Ctl::Stop(t)) => {
                w.stop_at(t);
                *stopping = true;
            }
            Err(TryRecvError::Empty) => break,
            // The recorder vanished without stopping: keep the audio as is.
            Err(TryRecvError::Disconnected) => {
                *stopping = true;
                break;
            }
        }
    };
    loop {
        apply(w, &mut stopping);
        let mut wrote = false;
        while let Some(ts) = rx.pop(&mut buf) {
            w.process(ts, &buf)?;
            wrote = true;
            apply(w, &mut stopping);
        }
        if wrote {
            if let Ok(mut l) = shared.level.lock() {
                l.merge(w.take_level());
            }
            if let Ok(mut s) = shared.stats.lock() {
                *s = w.stats();
            }
        }
        if stopping {
            return Ok(());
        }
        if last_sync.elapsed() >= SYNC_EVERY {
            w.sync()?;
            last_sync = Instant::now();
            last_flush = last_sync;
        } else if last_flush.elapsed() >= FLUSH_EVERY {
            w.flush()?;
            last_flush = Instant::now();
        }
        if !wrote {
            std::thread::sleep(IDLE_WAIT);
        }
    }
}
