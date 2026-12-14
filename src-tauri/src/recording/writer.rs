//! Turns timestamped capture packets into gap-free, chunked 16-bit WAV.
//!
//! Every packet carries the QPC time of its first frame. The writer keeps a
//! recorded timeline (wall time minus the time before the start, minus
//! pauses, cut at stop) and compares where each packet lands on it with
//! where the previous one ended. A hole of more than [`GAP_NS`] is filled
//! with silence: loopback sends nothing while the system is quiet, and a
//! buffer overrun loses packets. Smaller jitter is ignored, so device clock
//! drift stays in the file for the finalize step to measure and correct.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Serialize;

use super::wav::WavWriter;

/// Holes shorter than this are jitter, not missing audio.
pub const GAP_NS: u64 = 20_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Track {
    Mic,
    System,
}

impl Track {
    pub fn as_str(self) -> &'static str {
        match self {
            Track::Mic => "mic",
            Track::System => "system",
        }
    }
}

/// Wall time (QPC, ns) mapped to recorded time.
#[derive(Debug, Clone)]
pub struct Timeline {
    anchor: u64,
    /// (start, end) of each pause; the last may still be open.
    pauses: Vec<(u64, Option<u64>)>,
    stop: Option<u64>,
}

impl Timeline {
    pub fn new(anchor: u64) -> Self {
        Self { anchor, pauses: Vec::new(), stop: None }
    }

    pub fn is_paused(&self) -> bool {
        matches!(self.pauses.last(), Some((_, None)))
    }

    pub fn pause(&mut self, at: u64) {
        if !self.is_paused() && self.stop.is_none() {
            let floor = self.pauses.last().and_then(|p| p.1).unwrap_or(self.anchor);
            self.pauses.push((at.max(floor), None));
        }
    }

    pub fn resume(&mut self, at: u64) {
        if let Some(last) = self.pauses.last_mut().filter(|p| p.1.is_none()) {
            last.1 = Some(at.max(last.0));
        }
    }

    pub fn stop(&mut self, at: u64) {
        if self.stop.is_none() {
            self.stop = Some(at.max(self.anchor));
        }
    }

    /// The same timeline with its stop removed, for a writer that takes
    /// over a track the old writer closed.
    pub fn reopened(mut self) -> Self {
        self.stop = None;
        self
    }

    /// Recorded nanoseconds at wall time `at`.
    pub fn position(&self, at: u64) -> u64 {
        let at = self.stop.map_or(at, |s| at.min(s));
        if at <= self.anchor {
            return 0;
        }
        let mut t = at - self.anchor;
        for &(p, r) in &self.pauses {
            if at <= p {
                break;
            }
            let end = r.map_or(at, |r| r.min(at));
            t -= end - p;
        }
        t
    }

    /// Call `f` for each recording (not paused, not stopped) wall interval
    /// that overlaps `[from, to)`, clipped to it.
    fn for_each_active(&self, from: u64, to: u64, mut f: impl FnMut(u64, u64)) {
        let limit = self.stop.unwrap_or(u64::MAX);
        let mut start = self.anchor;
        let mut emit = |a: u64, b: u64| {
            let (a, b) = (a.max(from), b.min(to).min(limit));
            if a < b {
                f(a, b);
            }
        };
        for &(p, r) in &self.pauses {
            emit(start, p);
            match r {
                Some(r) => start = r,
                None => return,
            }
        }
        emit(start, u64::MAX);
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChunkEvent {
    pub track: Track,
    pub seq: u32,
    /// Relative to the session's recording folder, e.g. `mic/chunk-0001.wav`.
    pub file: String,
    pub sample_rate: u32,
    pub channels: u16,
    /// First frame of this chunk in the track.
    pub start_frame: u64,
    /// Set when the chunk is closed.
    pub frames: Option<u64>,
}

pub type ChunkSink = Arc<dyn Fn(&ChunkEvent) + Send + Sync>;

pub fn chunk_file(track: Track, seq: u32) -> String {
    format!("{}/chunk-{seq:04}.wav", track.as_str())
}

/// Fixed-length WAV chunks under `<dir>/<track>/`.
struct ChunkFiles {
    dir: PathBuf,
    track: Track,
    sample_rate: u32,
    channels: u16,
    chunk_frames: u64,
    seq: u32,
    current: Option<(WavWriter, ChunkEvent)>,
    total_frames: u64,
    sink: ChunkSink,
}

impl ChunkFiles {
    fn write(&mut self, mut samples: &[i16]) -> std::io::Result<()> {
        let ch = self.channels as usize;
        while !samples.is_empty() {
            if self.current.is_none() {
                self.open()?;
            }
            let (w, _) = self.current.as_mut().expect("chunk open");
            let room = (self.chunk_frames - w.frames()) as usize;
            let take = room.min(samples.len() / ch);
            w.write(&samples[..take * ch])?;
            self.total_frames += take as u64;
            samples = &samples[take * ch..];
            if w.frames() >= self.chunk_frames {
                self.close()?;
            }
        }
        Ok(())
    }

    fn open(&mut self) -> std::io::Result<()> {
        self.seq += 1;
        let file = chunk_file(self.track, self.seq);
        let path = self.dir.join(&file);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let w = WavWriter::create(&path, self.sample_rate, self.channels)?;
        let ev = ChunkEvent {
            track: self.track,
            seq: self.seq,
            file,
            sample_rate: self.sample_rate,
            channels: self.channels,
            start_frame: self.total_frames,
            frames: None,
        };
        (self.sink)(&ev);
        self.current = Some((w, ev));
        Ok(())
    }

    fn close(&mut self) -> std::io::Result<()> {
        if let Some((w, mut ev)) = self.current.take() {
            ev.frames = Some(w.finish()?);
            (self.sink)(&ev);
        }
        Ok(())
    }

    fn current_mut(&mut self) -> Option<&mut WavWriter> {
        self.current.as_mut().map(|(w, _)| w)
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackStats {
    /// Frames in the files, silence fill included.
    pub frames: u64,
    pub filled_frames: u64,
    pub gaps: u64,
    /// Packets that started well before the previous one ended.
    pub overlaps: u64,
    pub chunks: u32,
}

/// Peak and RMS of the audio written since the last [`Level::take`].
#[derive(Debug, Clone, Copy, Default)]
pub struct Level {
    pub peak: f32,
    sum_sq: f64,
    n: u64,
}

impl Level {
    pub fn add(&mut self, samples: &[f32]) {
        for &x in samples {
            self.peak = self.peak.max(x.abs());
            self.sum_sq += (x as f64) * (x as f64);
        }
        self.n += samples.len() as u64;
    }

    pub fn merge(&mut self, o: Level) {
        self.peak = self.peak.max(o.peak);
        self.sum_sq += o.sum_sq;
        self.n += o.n;
    }

    pub fn rms(&self) -> f32 {
        if self.n == 0 { 0.0 } else { (self.sum_sq / self.n as f64).sqrt() as f32 }
    }

    pub fn take(&mut self) -> Level {
        std::mem::take(self)
    }
}

pub struct TrackWriter {
    pub track: Track,
    pub sample_rate: u32,
    pub channels: u16,
    timeline: Timeline,
    /// Recorded ns where the previous packet ended.
    next_pos: u64,
    files: ChunkFiles,
    stats: TrackStats,
    level: Level,
    scratch: Vec<i16>,
}

pub struct TrackWriterConfig<'a> {
    pub dir: &'a Path,
    pub track: Track,
    pub sample_rate: u32,
    pub channels: u16,
    pub chunk_secs: u32,
    pub anchor_ns: u64,
    pub sink: ChunkSink,
    /// Continue a track whose device was lost: same timeline, next chunk
    /// number, counters carried over. The format may differ.
    pub resume: Option<WriterResume>,
}

/// Where a finished writer left its track, for the writer that takes over.
#[derive(Debug, Clone)]
pub struct WriterResume {
    pub timeline: Timeline,
    pub next_pos: u64,
    pub seq: u32,
    pub stats: TrackStats,
}

impl TrackWriter {
    pub fn new(c: TrackWriterConfig) -> Self {
        let (timeline, next_pos, seq, stats) = match c.resume {
            Some(r) => (r.timeline, r.next_pos, r.seq, r.stats),
            None => (Timeline::new(c.anchor_ns), 0, 0, TrackStats::default()),
        };
        Self {
            track: c.track,
            sample_rate: c.sample_rate,
            channels: c.channels,
            timeline,
            next_pos,
            files: ChunkFiles {
                dir: c.dir.to_path_buf(),
                track: c.track,
                sample_rate: c.sample_rate,
                channels: c.channels,
                chunk_frames: c.sample_rate as u64 * c.chunk_secs.max(1) as u64,
                seq,
                current: None,
                total_frames: stats.frames,
                sink: c.sink,
            },
            stats,
            level: Level::default(),
            scratch: Vec::new(),
        }
    }

    pub fn pause(&mut self, at: u64) {
        self.timeline.pause(at);
    }

    pub fn resume(&mut self, at: u64) {
        self.timeline.resume(at);
    }

    fn ns_to_frames(&self, ns: u64) -> u64 {
        (ns as u128 * self.sample_rate as u128 / 1_000_000_000) as u64
    }

    fn frames_to_ns(&self, frames: u64) -> u64 {
        (frames as u128 * 1_000_000_000 / self.sample_rate as u128) as u64
    }

    /// One capture packet: interleaved samples whose first frame was
    /// captured at `ts` (QPC, ns).
    pub fn process(&mut self, ts: u64, samples: &[f32]) -> std::io::Result<()> {
        let ch = self.channels as usize;
        let frames = (samples.len() / ch) as u64;
        if frames == 0 {
            return Ok(());
        }
        let end = ts + self.frames_to_ns(frames);
        let mut spans = [(0u64, 0u64); 8];
        let mut n = 0;
        let mut overflow = false;
        self.timeline.for_each_active(ts, end, |a, b| {
            if n < spans.len() {
                spans[n] = (a, b);
                n += 1;
            } else {
                overflow = true;
            }
        });
        if overflow {
            // Eight pause edges inside one ~10 ms packet cannot happen in practice.
            tracing::warn!(track = self.track.as_str(), "packet split too many times; tail dropped");
        }
        for &(a, b) in &spans[..n] {
            // Frame i (captured at ts + i/rate) is kept when a <= t < b.
            let f0 = self.ns_to_frames_ceil(a - ts).min(frames);
            let f1 = self.ns_to_frames_ceil(b - ts).min(frames);
            if f0 >= f1 {
                continue;
            }
            let start = ts + self.frames_to_ns(f0);
            let pos = self.timeline.position(start);
            // The lead-in is filled exactly so every track starts at the
            // anchor; later holes only past the jitter threshold.
            let first = self.files.total_frames == 0 && self.files.seq == 0;
            if first && pos > self.next_pos {
                self.fill(pos - self.next_pos)?;
            } else if pos > self.next_pos + GAP_NS {
                self.fill(pos - self.next_pos)?;
                self.stats.gaps += 1;
            } else if pos + GAP_NS < self.next_pos {
                self.stats.overlaps += 1;
            }
            let part = &samples[f0 as usize * ch..f1 as usize * ch];
            self.level.add(part);
            self.scratch.clear();
            self.scratch.extend(part.iter().map(|&x| to_i16(x)));
            self.files.write(&self.scratch)?;
            self.next_pos = pos + self.frames_to_ns(f1 - f0);
        }
        self.stats.frames = self.files.total_frames;
        Ok(())
    }

    fn ns_to_frames_ceil(&self, ns: u64) -> u64 {
        (ns as u128 * self.sample_rate as u128).div_ceil(1_000_000_000) as u64
    }

    fn fill(&mut self, ns: u64) -> std::io::Result<()> {
        let frames = self.ns_to_frames(ns);
        let zeros = vec![0i16; (self.sample_rate as usize / 10).max(1) * self.channels as usize];
        let mut left = frames as usize * self.channels as usize;
        while left > 0 {
            let n = left.min(zeros.len());
            self.files.write(&zeros[..n])?;
            left -= n;
        }
        self.stats.filled_frames += frames;
        // The fill ends exactly where the hole ended.
        self.next_pos += ns;
        Ok(())
    }

    pub fn flush(&mut self) -> std::io::Result<()> {
        self.files.current_mut().map_or(Ok(()), |w| w.flush())
    }

    pub fn sync(&mut self) -> std::io::Result<()> {
        self.files.current_mut().map_or(Ok(()), |w| w.sync())
    }

    pub fn take_level(&mut self) -> Level {
        self.level.take()
    }

    pub fn stats(&self) -> TrackStats {
        TrackStats { frames: self.files.total_frames, chunks: self.files.seq, ..self.stats }
    }

    /// Recorded ns so far, by the wall clock.
    pub fn position(&self, now: u64) -> u64 {
        self.timeline.position(now)
    }

    /// Cut at `at`. Packets already captured before `at` may still be
    /// processed afterwards; anything later is dropped.
    pub fn stop_at(&mut self, at: u64) {
        self.timeline.stop(at);
    }

    /// Pad a quiet tail up to the stop time and close the last chunk.
    /// Without a stop time, the track simply ends with its last packet.
    pub fn finish(mut self) -> std::io::Result<TrackSummary> {
        let end = if self.timeline.stop.is_some() { self.timeline.position(u64::MAX) } else { self.next_pos };
        // Pad exactly to the stop so all tracks end together.
        if end > self.next_pos {
            if end > self.next_pos + GAP_NS {
                self.stats.gaps += 1;
            }
            self.fill(end - self.next_pos)?;
        }
        self.files.close()?;
        Ok(TrackSummary {
            track: self.track,
            sample_rate: self.sample_rate,
            channels: self.channels,
            recorded_ns: end,
            stats: self.stats(),
            resume: WriterResume { timeline: self.timeline.clone(), next_pos: end, seq: self.files.seq, stats: self.stats() },
        })
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackSummary {
    pub track: Track,
    pub sample_rate: u32,
    pub channels: u16,
    /// Recorded time by the wall clock (QPC), pauses excluded.
    pub recorded_ns: u64,
    pub stats: TrackStats,
    #[serde(skip)]
    pub resume: WriterResume,
}

impl TrackSummary {
    /// How far the file length is from the wall-clock length, in parts per
    /// million: positive means the device clock ran fast.
    pub fn drift_ppm(&self) -> f64 {
        if self.recorded_ns == 0 {
            return 0.0;
        }
        let file_ns = self.stats.frames as f64 * 1e9 / self.sample_rate as f64;
        (file_ns - self.recorded_ns as f64) / self.recorded_ns as f64 * 1e6
    }
}

fn to_i16(x: f32) -> i16 {
    (x.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::recording::wav;

    const MS: u64 = 1_000_000;
    const T0: u64 = 1_000_000 * MS; // an arbitrary QPC origin

    struct Fixture {
        dir: tempfile::TempDir,
        events: Arc<Mutex<Vec<ChunkEvent>>>,
    }

    fn writer(rate: u32, channels: u16, chunk_secs: u32) -> (TrackWriter, Fixture) {
        let dir = tempfile::tempdir().unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink_events = events.clone();
        let w = TrackWriter::new(TrackWriterConfig {
            dir: dir.path(),
            track: Track::Mic,
            sample_rate: rate,
            channels,
            chunk_secs,
            anchor_ns: T0,
            sink: Arc::new(move |e: &ChunkEvent| sink_events.lock().unwrap().push(e.clone())),
            resume: None,
        });
        (w, Fixture { dir, events })
    }

    /// `ms` of audio at 1 kHz mono, all samples set to `v`.
    fn packet(ms: u64, v: f32) -> Vec<f32> {
        vec![v; ms as usize]
    }

    fn samples(f: &Fixture, file: &str) -> Vec<i16> {
        let b = std::fs::read(f.dir.path().join(file)).unwrap();
        b[44..].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect()
    }

    #[test]
    fn timeline_skips_pauses_and_stops() {
        let mut t = Timeline::new(T0);
        assert_eq!(t.position(T0 - MS), 0);
        assert_eq!(t.position(T0 + 100 * MS), 100 * MS);
        t.pause(T0 + 100 * MS);
        assert_eq!(t.position(T0 + 150 * MS), 100 * MS);
        t.resume(T0 + 300 * MS);
        assert_eq!(t.position(T0 + 350 * MS), 150 * MS);
        t.stop(T0 + 400 * MS);
        assert_eq!(t.position(T0 + 999 * MS), 200 * MS);
        assert!(!t.is_paused());
    }

    #[test]
    fn contiguous_packets_are_written_as_is() {
        let (mut w, f) = writer(1000, 1, 300);
        for i in 0..10 {
            w.process(T0 + i * 10 * MS, &packet(10, 0.5)).unwrap();
        }
        w.stop_at(T0 + 100 * MS);
        let s = w.finish().unwrap();
        assert_eq!(s.stats.frames, 100);
        assert_eq!(s.stats.gaps, 0);
        assert_eq!(s.recorded_ns, 100 * MS);
        assert!(samples(&f, "mic/chunk-0001.wav").iter().all(|&x| x == 16384));
    }

    #[test]
    fn small_jitter_is_not_filled() {
        let (mut w, _f) = writer(1000, 1, 300);
        w.process(T0, &packet(10, 0.1)).unwrap();
        w.process(T0 + 25 * MS, &packet(10, 0.1)).unwrap(); // 15 ms late
        assert_eq!(w.stats().filled_frames, 0);
        assert_eq!(w.stats().frames, 20);
    }

    #[test]
    fn holes_are_filled_with_silence() {
        let (mut w, f) = writer(1000, 1, 300);
        w.process(T0, &packet(10, 0.5)).unwrap();
        // Loopback was quiet for 490 ms.
        w.process(T0 + 500 * MS, &packet(10, 0.5)).unwrap();
        let st = w.stats();
        assert_eq!((st.frames, st.filled_frames, st.gaps), (510, 490, 1));
        w.stop_at(T0 + 510 * MS);
        w.finish().unwrap();
        let s = samples(&f, "mic/chunk-0001.wav");
        assert_eq!(s[9], 16384);
        assert!(s[10..500].iter().all(|&x| x == 0));
        assert_eq!(s[500], 16384);
    }

    #[test]
    fn a_late_first_packet_gets_lead_in_silence() {
        let (mut w, _f) = writer(1000, 1, 300);
        w.process(T0 + 3000 * MS, &packet(10, 0.5)).unwrap();
        assert_eq!(w.stats().filled_frames, 3000);
    }

    #[test]
    fn edges_are_padded_exactly_so_tracks_stay_aligned() {
        // First packet 15 ms after the start, last one ends 12 ms before the
        // stop: both under the jitter threshold, both padded anyway.
        let (mut w, f) = writer(1000, 1, 300);
        w.process(T0 + 15 * MS, &packet(10, 0.5)).unwrap();
        w.stop_at(T0 + 37 * MS);
        let s = w.finish().unwrap();
        assert_eq!((s.stats.frames, s.stats.filled_frames, s.stats.gaps), (37, 27, 0));
        let x = samples(&f, "mic/chunk-0001.wav");
        assert_eq!((x[14], x[15], x[24], x[25]), (0, 16384, 16384, 0));
        assert_eq!(s.drift_ppm(), 0.0);
    }

    #[test]
    fn audio_before_the_start_is_dropped() {
        let (mut w, _f) = writer(1000, 1, 300);
        w.process(T0 - 4 * MS, &packet(10, 0.5)).unwrap();
        assert_eq!(w.stats().frames, 6);
    }

    #[test]
    fn a_quiet_tail_is_padded_to_the_stop() {
        let (mut w, _f) = writer(1000, 1, 300);
        w.process(T0, &packet(10, 0.5)).unwrap();
        w.stop_at(T0 + 1000 * MS);
        let s = w.finish().unwrap();
        assert_eq!(s.stats.frames, 1000);
        assert_eq!(s.recorded_ns, 1000 * MS);
    }

    #[test]
    fn pauses_cut_packets_at_the_same_instant_and_leave_no_hole() {
        let (mut w, _f) = writer(1000, 1, 300);
        w.process(T0, &packet(10, 0.5)).unwrap();
        w.pause(T0 + 15 * MS);
        w.resume(T0 + 1015 * MS);
        // Straddles the pause start: 5 ms kept.
        w.process(T0 + 10 * MS, &packet(10, 0.5)).unwrap();
        // Entirely inside the pause.
        w.process(T0 + 500 * MS, &packet(10, 0.5)).unwrap();
        // Straddles the resume: 5 ms kept.
        w.process(T0 + 1010 * MS, &packet(10, 0.5)).unwrap();
        w.process(T0 + 1020 * MS, &packet(10, 0.5)).unwrap();
        let st = w.stats();
        assert_eq!((st.frames, st.filled_frames), (30, 0));
        w.stop_at(T0 + 1030 * MS);
        assert_eq!(w.finish().unwrap().recorded_ns, 30 * MS);
    }

    #[test]
    fn a_silent_track_during_a_pause_is_padded_only_for_recorded_time() {
        // Loopback: one packet, then nothing until well after a pause.
        let (mut w, _f) = writer(1000, 1, 300);
        w.process(T0, &packet(10, 0.5)).unwrap();
        w.pause(T0 + 100 * MS);
        w.resume(T0 + 5000 * MS);
        w.process(T0 + 5100 * MS, &packet(10, 0.5)).unwrap();
        // 100 ms before the pause + 100 ms after it, minus the first 10 ms.
        assert_eq!(w.stats().filled_frames, 190);
        assert_eq!(w.stats().frames, 210);
    }

    #[test]
    fn finishing_without_a_stop_adds_no_tail() {
        let (mut w, _f) = writer(1000, 1, 300);
        w.process(T0, &packet(10, 0.5)).unwrap();
        let s = w.finish().unwrap();
        assert_eq!((s.stats.frames, s.recorded_ns), (10, 10 * MS));
    }

    #[test]
    fn audio_after_the_stop_is_dropped() {
        let (mut w, _f) = writer(1000, 1, 300);
        w.process(T0, &packet(10, 0.5)).unwrap();
        w.stop_at(T0 + 15 * MS);
        w.process(T0 + 10 * MS, &packet(10, 0.5)).unwrap();
        w.process(T0 + 20 * MS, &packet(10, 0.5)).unwrap();
        assert_eq!(w.finish().unwrap().stats.frames, 15);
    }

    #[test]
    fn chunks_rotate_and_report_their_frames() {
        let (mut w, f) = writer(1000, 2, 1); // 1 s chunks, stereo
        for i in 0..25 {
            w.process(T0 + i * 100 * MS, &vec![0.25f32; 200]).unwrap();
        }
        w.stop_at(T0 + 2500 * MS);
        let s = w.finish().unwrap();
        assert_eq!((s.stats.frames, s.stats.chunks), (2500, 3));
        let ev = f.events.lock().unwrap();
        let closed: Vec<_> = ev.iter().filter(|e| e.frames.is_some()).map(|e| (e.seq, e.start_frame, e.frames.unwrap())).collect();
        assert_eq!(closed, vec![(1, 0, 1000), (2, 1000, 1000), (3, 2000, 500)]);
        assert_eq!(ev.iter().filter(|e| e.frames.is_none()).count(), 3);
        for (seq, frames) in [(1, 1000), (2, 1000), (3, 500)] {
            let info = wav::inspect(&f.dir.path().join(chunk_file(Track::Mic, seq))).unwrap();
            assert_eq!((info.channels, info.frames), (2, frames));
        }
    }

    #[test]
    fn drift_is_measured_not_corrected() {
        // A device 1% fast: 101 frames for every 100 ms of wall time.
        let (mut w, _f) = writer(1000, 1, 300);
        for i in 0..100 {
            w.process(T0 + i * 100 * MS, &packet(101, 0.1)).unwrap();
        }
        assert_eq!((w.stats().filled_frames, w.stats().overlaps), (0, 0));
        w.stop_at(T0 + 10_000 * MS);
        let s = w.finish().unwrap();
        assert_eq!(s.stats.frames, 10_100);
        assert!((s.drift_ppm() - 10_000.0).abs() < 1.0, "{}", s.drift_ppm());
    }

    #[test]
    fn levels_cover_written_audio_only() {
        let (mut w, _f) = writer(1000, 1, 300);
        w.process(T0, &packet(10, -0.5)).unwrap();
        let l = w.take_level();
        assert_eq!(l.peak, 0.5);
        assert!((l.rms() - 0.5).abs() < 1e-6);
        assert_eq!(w.take_level().peak, 0.0);
    }

    #[test]
    fn a_replacement_writer_continues_the_track() {
        // Device lost while paused: the old writer stops at the pause, a new
        // one (another format) takes over and the track has no hole.
        let (mut w, f) = writer(1000, 1, 300);
        w.process(T0, &packet(10, 0.5)).unwrap();
        w.pause(T0 + 50 * MS);
        w.stop_at(T0 + 900 * MS);
        let old = w.finish().unwrap();
        assert_eq!((old.stats.frames, old.recorded_ns), (50, 50 * MS));

        let timeline = old.resume.timeline.clone().reopened();
        let events = f.events.clone();
        let mut w2 = TrackWriter::new(TrackWriterConfig {
            dir: f.dir.path(),
            track: Track::Mic,
            sample_rate: 2000,
            channels: 1,
            chunk_secs: 300,
            anchor_ns: T0,
            sink: Arc::new(move |e: &ChunkEvent| events.lock().unwrap().push(e.clone())),
            resume: Some(WriterResume { timeline, ..old.resume }),
        });
        w2.resume(T0 + 1000 * MS);
        w2.process(T0 + 1000 * MS, &vec![0.5f32; 20]).unwrap(); // 10 ms at 2 kHz
        w2.stop_at(T0 + 1010 * MS);
        let s = w2.finish().unwrap();
        assert_eq!((s.stats.chunks, s.stats.frames, s.stats.filled_frames), (2, 70, 40));
        assert_eq!(s.recorded_ns, 60 * MS);
        let opened: Vec<_> =
            f.events.lock().unwrap().iter().filter(|e| e.frames.is_none()).map(|e| (e.seq, e.sample_rate, e.start_frame)).collect();
        assert_eq!(opened, vec![(1, 1000, 0), (2, 2000, 50)]);
    }

    #[test]
    fn clipping_is_clamped() {
        assert_eq!(to_i16(2.0), 32767);
        assert_eq!(to_i16(-2.0), -32767);
        assert_eq!(to_i16(0.0), 0);
    }
}
