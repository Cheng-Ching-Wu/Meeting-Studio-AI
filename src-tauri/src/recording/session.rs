//! The recording engine: one capture stream and one writer thread per track,
//! started against a shared QPC anchor. Pause, resume and stop are stamped
//! with one QPC instant and sent to every writer, so the tracks cut at the
//! same moment and stay aligned. A track whose device goes away can be
//! reopened (same or new device) while paused; its next writer continues
//! the track in a new chunk. Database bookkeeping lives in `manager`.

use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cpal::traits::StreamTrait;
use serde::Serialize;

use super::capture::{self, Capture, CaptureHealth, CaptureRx, DeviceChoice, DeviceInfo};
use super::writer::{
    ChunkSink, Level, Timeline, Track, TrackStats, TrackSummary, TrackWriter, TrackWriterConfig, WriterResume,
};
use crate::error::{AppError, AppResult};

const FLUSH_EVERY: Duration = Duration::from_secs(1);
const SYNC_EVERY: Duration = Duration::from_secs(10);
const IDLE_WAIT: Duration = Duration::from_millis(10);

/// QPC now, in ns on the same 100 ns grid as WASAPI capture timestamps.
pub fn qpc_now_ns() -> u64 {
    #[cfg(windows)]
    {
        use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
        let (mut counter, mut freq) = (0i64, 0i64);
        // SAFETY: plain out-parameters; both calls cannot fail on XP and later.
        unsafe {
            let _ = QueryPerformanceFrequency(&mut freq);
            let _ = QueryPerformanceCounter(&mut counter);
        }
        let units_100ns = counter as u128 * 10_000_000 / freq.max(1) as u128;
        (units_100ns * 100) as u64
    }
    #[cfg(not(windows))]
    {
        static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        START.get_or_init(Instant::now).elapsed().as_nanos() as u64
    }
}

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

/// Counters of the streams a track used before its current one.
#[derive(Default, Clone, Copy)]
struct PastHealth {
    dropped_packets: u64,
    xruns: u64,
}

struct TrackRuntime {
    track: Track,
    choice: DeviceChoice,
    device: DeviceInfo,
    sample_rate: u32,
    channels: u16,
    stream: Option<cpal::Stream>,
    health: Arc<CaptureHealth>,
    past: PastHealth,
    shared: Arc<WriterShared>,
    ctl: Sender<Ctl>,
    join: Option<JoinHandle<io::Result<TrackSummary>>>,
}

impl TrackRuntime {
    fn dropped_packets(&self) -> u64 {
        self.past.dropped_packets + self.health.dropped_packets.load(Ordering::Relaxed)
    }

    fn xruns(&self) -> u64 {
        self.past.xruns + self.health.xruns.load(Ordering::Relaxed)
    }

    fn device_lost(&self) -> bool {
        self.health.device_lost.load(Ordering::Relaxed)
    }

    fn error(&self) -> Option<String> {
        self.shared.error.lock().ok().and_then(|e| e.clone())
    }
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

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LostTrack {
    pub track: Track,
    pub device_name: String,
    /// Recorded "the Windows default": resuming switches to the new default.
    pub follows_default: bool,
}

pub struct Recorder {
    dir: PathBuf,
    chunk_secs: u32,
    sink: ChunkSink,
    anchor: u64,
    tracks: Vec<TrackRuntime>,
    timeline: Timeline,
    stopped: bool,
}

impl Recorder {
    pub fn start(cfg: RecorderConfig, sink: ChunkSink) -> AppResult<Recorder> {
        let mut captures = Vec::new();
        for (track, choice) in [(Track::Mic, &cfg.mic), (Track::System, &cfg.system)] {
            if let Some(choice) = choice {
                captures.push((capture::open(track, choice)?, choice.clone()));
            }
        }
        if captures.is_empty() {
            return Err(AppError::InvalidInput("請至少選擇一個要錄的音軌".into()));
        }
        std::fs::create_dir_all(&cfg.dir)?;

        let anchor = qpc_now_ns();
        let mut rec = Recorder {
            dir: cfg.dir,
            chunk_secs: cfg.chunk_secs,
            sink,
            anchor,
            tracks: Vec::new(),
            timeline: Timeline::new(anchor),
            stopped: false,
        };
        for (cap, choice) in captures {
            let rt = rec.spawn_track(cap, choice, None, PastHealth::default())?;
            rec.tracks.push(rt);
        }
        for t in &rec.tracks {
            if let Err(e) = t.stream.as_ref().map_or(Ok(()), |s| s.play()) {
                tracing::warn!(track = t.track.as_str(), "capture stream failed to start: {e}");
                rec.shutdown();
                return Err(AppError::coded("RECORDING_DEVICE_FAILED", "無法開始錄音，請換一個裝置或重新連接後再試"));
            }
        }
        tracing::info!(tracks = rec.tracks.len(), "recording started");
        Ok(rec)
    }

    fn spawn_track(
        &self,
        cap: Capture,
        choice: DeviceChoice,
        resume: Option<WriterResume>,
        past: PastHealth,
    ) -> AppResult<TrackRuntime> {
        let writer = TrackWriter::new(TrackWriterConfig {
            dir: &self.dir,
            track: cap.track,
            sample_rate: cap.sample_rate,
            channels: cap.channels,
            chunk_secs: self.chunk_secs,
            anchor_ns: self.anchor,
            sink: self.sink.clone(),
            resume,
        });
        let (ctl, ctl_rx) = mpsc::channel();
        let shared = Arc::new(WriterShared::default());
        let thread_shared = shared.clone();
        let rx = cap.rx;
        let join = std::thread::Builder::new()
            .name(format!("rec-writer-{}", cap.track.as_str()))
            .spawn(move || writer_loop(writer, rx, ctl_rx, thread_shared))?;
        Ok(TrackRuntime {
            track: cap.track,
            choice,
            device: cap.device,
            sample_rate: cap.sample_rate,
            channels: cap.channels,
            stream: Some(cap.stream),
            health: cap.health,
            past,
            shared,
            ctl,
            join: Some(join),
        })
    }

    pub fn is_paused(&self) -> bool {
        self.timeline.is_paused()
    }

    /// Tracks whose device went away (unplugged, disabled, default changed).
    pub fn lost_tracks(&self) -> Vec<LostTrack> {
        self.tracks
            .iter()
            .filter(|t| t.device_lost())
            .map(|t| LostTrack {
                track: t.track,
                device_name: t.device.name.clone(),
                follows_default: t.choice == DeviceChoice::Default,
            })
            .collect()
    }

    fn broadcast(&self, c: Ctl) {
        for t in &self.tracks {
            let _ = t.ctl.send(c);
        }
    }

    pub fn pause(&mut self) {
        if !self.stopped && !self.is_paused() {
            let t = qpc_now_ns();
            self.timeline.pause(t);
            self.broadcast(Ctl::Pause(t));
        }
    }

    /// Resume. Lost tracks are reopened first (the same device if it is
    /// back, the current default for "default"); if one cannot be opened the
    /// recording stays paused.
    pub fn resume(&mut self) -> AppResult<()> {
        if self.stopped || !self.is_paused() {
            return Ok(());
        }
        for i in 0..self.tracks.len() {
            if self.tracks[i].device_lost() {
                self.reopen(i)?;
            }
        }
        let t = qpc_now_ns();
        self.timeline.resume(t);
        self.broadcast(Ctl::Resume(t));
        Ok(())
    }

    /// Replace track `i`'s stream and writer while paused.
    fn reopen(&mut self, i: usize) -> AppResult<()> {
        let (track, choice) = (self.tracks[i].track, self.tracks[i].choice.clone());
        // Open the new device before touching the old writer, so a failure
        // leaves the track as it was (still lost, still paused).
        let cap = capture::open(track, &choice)?;
        let old = &mut self.tracks[i];
        old.stream = None;
        let at = qpc_now_ns();
        let _ = old.ctl.send(Ctl::Stop(at));
        let summary = match old.join.take().map(|j| j.join()) {
            Some(Ok(Ok(s))) => s,
            _ => {
                return Err(AppError::coded("RECORDING_WRITE_FAILED", "錄音檔寫入失敗，無法繼續這一軌"));
            }
        };
        let past = PastHealth { dropped_packets: old.dropped_packets(), xruns: old.xruns() };
        let resume = WriterResume { timeline: summary.resume.timeline.clone().reopened(), ..summary.resume };
        let rt = self.spawn_track(cap, choice, Some(resume), past)?;
        if let Some(s) = &rt.stream
            && let Err(e) = s.play()
        {
            tracing::warn!(track = track.as_str(), "reopened stream failed to start: {e}");
        }
        tracing::info!(track = track.as_str(), rate = rt.sample_rate, channels = rt.channels, "track reopened");
        self.tracks[i] = rt;
        Ok(())
    }

    /// Current levels (reset by each call), counters and recorded time.
    pub fn status(&self) -> RecorderStatus {
        let recorded_ms = self.timeline.position(qpc_now_ns()) / 1_000_000;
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
                    dropped_packets: t.dropped_packets(),
                    xruns: t.xruns(),
                    device_lost: t.device_lost(),
                    realtime_denied: t.health.realtime_denied.load(Ordering::Relaxed),
                    error: t.error(),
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
        let at = qpc_now_ns();
        self.timeline.stop(at);
        // Dropping a stream joins its audio thread: nothing new reaches the
        // rings after this, so the writers can drain them and finish.
        for t in &mut self.tracks {
            t.stream = None;
        }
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
                    dropped_packets: t.dropped_packets(),
                    xruns: t.xruns(),
                    device_lost: t.device_lost(),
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

/// Live input levels before recording starts, so the user can check that
/// the chosen devices hear something. Nothing is written.
pub struct Monitor {
    streams: Vec<cpal::Stream>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorLevel {
    pub track: Track,
    pub device_name: String,
    pub peak: f32,
    pub rms: f32,
    pub device_lost: bool,
}

pub type LevelSink = Box<dyn Fn(Vec<MonitorLevel>) + Send>;

impl Monitor {
    /// Opens what it can; tracks that fail are returned with their error.
    pub fn start(
        mic: Option<&DeviceChoice>,
        system: Option<&DeviceChoice>,
        every: Duration,
        sink: LevelSink,
    ) -> (Monitor, Vec<(Track, AppError)>) {
        let mut failed = Vec::new();
        let mut caps = Vec::new();
        for (track, choice) in [(Track::Mic, mic), (Track::System, system)] {
            let Some(choice) = choice else { continue };
            match capture::open(track, choice) {
                Ok(c) => match c.stream.play() {
                    Ok(()) => caps.push(c),
                    Err(e) => {
                        tracing::warn!(track = track.as_str(), "monitor stream failed to start: {e}");
                        failed.push((track, AppError::coded("RECORDING_DEVICE_FAILED", "無法開啟這個裝置")));
                    }
                },
                Err(e) => failed.push((track, e)),
            }
        }
        let stop = Arc::new(AtomicBool::new(false));
        let mut streams = Vec::new();
        let mut readers = Vec::new();
        for c in caps {
            streams.push(c.stream);
            readers.push((c.track, c.device.name, c.rx, c.health));
        }
        let flag = stop.clone();
        let join = std::thread::Builder::new()
            .name("rec-monitor".into())
            .spawn(move || {
                let mut buf = Vec::new();
                while !flag.load(Ordering::Relaxed) {
                    std::thread::sleep(every);
                    let levels = readers
                        .iter_mut()
                        .map(|(track, name, rx, health)| {
                            let mut level = Level::default();
                            while rx.pop(&mut buf).is_some() {
                                level.add(&buf);
                            }
                            MonitorLevel {
                                track: *track,
                                device_name: name.clone(),
                                peak: level.peak,
                                rms: level.rms(),
                                device_lost: health.device_lost.load(Ordering::Relaxed),
                            }
                        })
                        .collect();
                    sink(levels);
                }
            })
            .ok();
        (Monitor { streams, stop, join }, failed)
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.streams.clear();
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}
