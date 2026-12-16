//! Finalize a stopped recording (an `import` job on the IO lane): join each
//! track's chunks, correct clock drift, mix, and create the meeting.
//!
//! One FFmpeg run writes all three files:
//!
//! - `audio/recording_mic.flac`, `audio/recording_system.flac`: each track as
//!   recorded (lossless, native rate and channels), kept for re-mixing.
//! - `audio/recording_mix.flac`: both tracks drift-corrected, mixed to
//!   48 kHz mono. Playback and recognition use this one.
//!
//! Drift: the writer places every packet on the wall clock (QPC) but keeps
//! the device's own sample spacing, so a device whose clock runs fast leaves
//! a file longer than the wall-clock time it covers. The stop report holds
//! both lengths; the mix stretches each track to its wall-clock length by
//! relabelling and resampling (`asetrate`, `aresample`, `asetrate`), which
//! is exact to about 1 ppm. Tracks recovered after a crash have no stop
//! report and are mixed as recorded.
//!
//! The chunks are deleted only after the meeting row is committed. A failure
//! or cancel leaves the session `interrupted` with its chunks, to retry.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;

use rusqlite::params;
use serde::Deserialize;
use serde_json::{Value, json};

use super::store::{self, ChunkRow, SessionInfo, Status};
use super::writer::Track;
use crate::db::{Db, settings};
use crate::error::{AppError, AppResult};
use crate::ffmpeg::{self, Ran};
use crate::jobs::{JobContext, JobHandler, JobKind, JobQueue};
use crate::paths::AppPaths;

/// The mix: what playback and recognition read.
pub const MIX_RATE: u32 = 48_000;
/// Rate label for the drift stretch; the resample target is computed
/// against it, so its size sets the precision (1 / 960000 ≈ 1 ppm).
const STRETCH_BASE: u32 = 960_000;
/// Smaller corrections are not worth a resample.
const MIN_CORRECTION_NS: u64 = 5_000_000;
/// A clock this far off is a measurement problem, not drift.
const MAX_DRIFT_PPM: f64 = 10_000.0;
/// The mix may differ from the recorded length by this much.
const LENGTH_TOLERANCE_MS: u64 = 500;
/// Error code of a finalize that found the session already taken.
const BUSY: &str = "RECORDING_BUSY";

/// Consecutive chunks of one track in one format: one concat input.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub sample_rate: u32,
    pub channels: u16,
    pub files: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TrackPlan {
    pub track: Track,
    pub runs: Vec<Run>,
    /// Length of the audio in the chunks.
    pub file_ns: u64,
    /// Wall-clock length from the stop report, when it matches the chunks.
    pub recorded_ns: Option<u64>,
    /// `(label, target)` rates of the drift stretch, when one is needed.
    pub stretch: Option<(u32, u32)>,
}

impl TrackPlan {
    /// Length of this track in the mix.
    pub fn mixed_ms(&self) -> u64 {
        let ns = if self.stretch.is_some() { self.recorded_ns.unwrap_or(self.file_ns) } else { self.file_ns };
        ns / 1_000_000
    }

    /// Positive: the device clock ran fast.
    pub fn drift_ppm(&self) -> Option<f64> {
        let rec = self.recorded_ns.filter(|r| *r > 0)?;
        Some((self.file_ns as f64 - rec as f64) / rec as f64 * 1e6)
    }

    pub fn native_format(&self) -> (u32, u16) {
        self.runs.first().map(|r| (r.sample_rate, r.channels)).unwrap_or((MIX_RATE, 1))
    }
}

/// Group a track's chunks (in order) into runs of one format.
pub fn runs(chunks: &[&ChunkRow], resolve: impl Fn(&str) -> AppResult<PathBuf>) -> AppResult<Vec<Run>> {
    let mut out: Vec<Run> = Vec::new();
    for c in chunks {
        let file = resolve(&c.path)?;
        match out.last_mut() {
            Some(r) if r.sample_rate == c.sample_rate && r.channels == c.channels => r.files.push(file),
            _ => out.push(Run { sample_rate: c.sample_rate, channels: c.channels, files: vec![file] }),
        }
    }
    Ok(out)
}

pub fn file_ns(chunks: &[&ChunkRow]) -> u64 {
    chunks
        .iter()
        .map(|c| (c.frames.unwrap_or(0) as u128 * 1_000_000_000 / c.sample_rate.max(1) as u128) as u64)
        .sum()
}

/// The wall-clock length the stop report gives for `track`, if its frame
/// count matches what the chunks hold (otherwise the chunks changed since,
/// e.g. by a crash repair, and the report no longer describes them).
pub fn reported_ns(events: &[Value], track: Track, frames: u64) -> Option<u64> {
    let stop = events.iter().rev().find(|e| e.get("type").and_then(Value::as_str) == Some("stop"))?;
    let t = stop
        .get("tracks")?
        .as_array()?
        .iter()
        .find(|t| t.get("track").and_then(Value::as_str) == Some(track.as_str()))?;
    (t.get("frames").and_then(Value::as_u64)? == frames).then(|| t.get("recordedNs").and_then(Value::as_u64)).flatten()
}

/// Rates for stretching `file_ns` of audio to `recorded_ns`: relabel as
/// `label`, resample to `target`, relabel as the mix rate.
pub fn stretch(file_ns: u64, recorded_ns: u64) -> Option<(u32, u32)> {
    if recorded_ns == 0 || file_ns == 0 || file_ns.abs_diff(recorded_ns) < MIN_CORRECTION_NS {
        return None;
    }
    let ppm = (file_ns as f64 - recorded_ns as f64) / recorded_ns as f64 * 1e6;
    if ppm.abs() > MAX_DRIFT_PPM {
        return None;
    }
    let target = (STRETCH_BASE as f64 * recorded_ns as f64 / file_ns as f64).round() as u32;
    Some((STRETCH_BASE, target))
}

fn layout(channels: u16) -> String {
    match channels {
        1 => "mono".into(),
        2 => "stereo".into(),
        n => format!("{n}c"),
    }
}

fn label(track: Track) -> &'static str {
    match track {
        Track::Mic => "mic",
        Track::System => "sys",
    }
}

/// The filter graph. Inputs are numbered in plan order, one per run.
/// Outputs: `[raw_mic]`, `[raw_sys]` (whichever tracks exist) and `[mix]`.
pub fn filter_graph(tracks: &[TrackPlan]) -> String {
    let mut g = String::new();
    let mut input = 0usize;
    let mut mixed = Vec::new();
    for t in tracks {
        let name = label(t.track);
        let (rate, channels) = t.native_format();
        // Each run in the track's first format, so they can be joined.
        let mut parts = Vec::new();
        for (j, _) in t.runs.iter().enumerate() {
            let _ = write!(
                g,
                "[{input}:a]aresample={rate},aformat=sample_fmts=s16:channel_layouts={}[{name}{j}];",
                layout(channels)
            );
            parts.push(format!("[{name}{j}]"));
            input += 1;
        }
        let joined = if parts.len() > 1 {
            let _ = write!(g, "{}concat=n={}:v=0:a=1[{name}cat];", parts.concat(), parts.len());
            format!("[{name}cat]")
        } else {
            parts.concat()
        };
        let _ = write!(g, "{joined}asplit=2[raw_{name}][{name}m];");
        let _ = write!(g, "[{name}m]aformat=channel_layouts=mono,aresample={MIX_RATE}");
        if let Some((label_rate, target)) = t.stretch {
            let _ = write!(g, ",asetrate={label_rate},aresample={target},asetrate={MIX_RATE}");
        }
        let _ = write!(g, "[{name}x];");
        mixed.push(format!("[{name}x]"));
    }
    if mixed.len() > 1 {
        // The shorter track ends early; amix carries on with the other one.
        // The limiter keeps the sum from clipping without shifting it in time.
        let _ = write!(
            g,
            "{}amix=inputs={}:duration=longest:normalize=0,alimiter=limit=0.95:level=0:latency=1,aformat=sample_fmts=s16[mix]",
            mixed.concat(),
            mixed.len()
        );
    } else {
        let _ = write!(g, "{}aformat=sample_fmts=s16[mix]", mixed.concat());
    }
    g
}

/// An ffconcat list. Forward slashes; quotes escaped the way the demuxer reads them.
pub fn concat_list(files: &[PathBuf]) -> String {
    let mut s = String::from("ffconcat version 1.0\n");
    for f in files {
        let p = f.to_string_lossy().replace('\\', "/").replace('\'', r"'\''");
        let _ = writeln!(s, "file '{p}'");
    }
    s
}

/// "錄音 2026-12-14 14:30", in local time.
pub fn default_title(started_at: &str) -> (String, String) {
    let local = chrono::DateTime::parse_from_rfc3339(started_at)
        .map(|t| t.with_timezone(&chrono::Local))
        .unwrap_or_else(|_| chrono::Local::now());
    (format!("錄音 {}", local.format("%Y-%m-%d %H:%M")), local.format("%Y-%m-%d").to_string())
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Params {
    session_id: String,
}

pub struct FinalizeJob {
    pub db: Arc<Db>,
    pub paths: AppPaths,
    pub resource_dir: Option<PathBuf>,
}

struct Output {
    track: Option<Track>,
    kind: &'static str,
    file: PathBuf,
    partial: PathBuf,
    stored: String,
}

impl FinalizeJob {
    /// Raw tracks in plan order, then the mix.
    fn outputs(&self, meeting_id: &str, tracks: &[TrackPlan]) -> Vec<Output> {
        let dir = crate::meetings::meeting_dir(&self.paths, meeting_id).join("audio");
        tracks
            .iter()
            .map(|t| {
                let kind = match t.track {
                    Track::Mic => "recording_mic",
                    Track::System => "recording_system",
                };
                (Some(t.track), kind)
            })
            .chain([(None, "recording_mix")])
            .map(|(track, kind)| Output {
                track,
                kind,
                file: dir.join(format!("{kind}.flac")),
                partial: dir.join(format!("{kind}.flac.partial")),
                stored: format!("meetings/{meeting_id}/audio/{kind}.flac"),
            })
            .collect()
    }

    fn plan(&self, session_id: &str) -> AppResult<Vec<TrackPlan>> {
        let (chunks, events) = self.db.with(|c| Ok((store::chunks(c, session_id)?, store::events(c, session_id)?)))?;
        let mut plans = Vec::new();
        for track in [Track::Mic, Track::System] {
            let mine: Vec<&ChunkRow> = chunks.iter().filter(|c| c.track == track && c.frames.unwrap_or(0) > 0).collect();
            if mine.is_empty() {
                continue;
            }
            let runs = runs(&mine, |p| self.paths.resolve_stored(p))?;
            for f in runs.iter().flat_map(|r| &r.files) {
                if !f.is_file() {
                    return Err(AppError::coded("RECORDING_CHUNK_MISSING", "找不到部分錄音分塊檔，可能已被移動或刪除"));
                }
            }
            let file_ns = file_ns(&mine);
            let frames: u64 = mine.iter().map(|c| c.frames.unwrap_or(0)).sum();
            let recorded_ns = reported_ns(&events, track, frames);
            let stretch = recorded_ns.and_then(|r| stretch(file_ns, r));
            plans.push(TrackPlan { track, runs, file_ns, recorded_ns, stretch });
        }
        if plans.is_empty() {
            return Err(AppError::coded("RECORDING_EMPTY", "這段錄音沒有可用的音訊，只能捨棄"));
        }
        Ok(plans)
    }

    fn mix(&self, ctx: &JobContext, session: &SessionInfo, tracks: &[TrackPlan], outputs: &[Output]) -> AppResult<()> {
        let dir = ffmpeg::require(self.resource_dir.as_deref())?;
        let chunk_bytes: u64 = tracks
            .iter()
            .flat_map(|t| t.runs.iter().flat_map(|r| &r.files))
            .filter_map(|f| std::fs::metadata(f).ok())
            .map(|m| m.len())
            .sum();
        if let Some(free) = crate::hardware::free_space(&self.paths.meetings_dir) {
            // FLAC keeps roughly 60% of the raw size; the mix is one 48 kHz channel.
            let mix_bytes = tracks.iter().map(|t| t.mixed_ms()).max().unwrap_or(0) * 96;
            let needed = chunk_bytes * 7 / 10 + mix_bytes + 200_000_000;
            if free < needed {
                return Err(AppError::coded(
                    "DISK_FULL",
                    format!("磁碟空間不足：整理錄音需要約 {:.1} GB，目前可用 {:.1} GB", needed as f64 / 1e9, free as f64 / 1e9),
                ));
            }
        }
        if let Some(parent) = outputs[0].file.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let lists_dir = store::recording_dir(&self.paths, &session.meeting_id);
        let mut cmd = ffmpeg::ffmpeg_command(&dir);
        for t in tracks {
            for (j, run) in t.runs.iter().enumerate() {
                let list = lists_dir.join(format!("{}-{}.ffconcat", t.track.as_str(), j + 1));
                std::fs::write(&list, concat_list(&run.files))?;
                cmd.args(["-f", "concat", "-safe", "0", "-i"]).arg(list);
            }
        }
        cmd.arg("-filter_complex").arg(filter_graph(tracks));
        for o in outputs {
            let pad = match o.track {
                Some(t) => format!("[raw_{}]", label(t)),
                None => "[mix]".into(),
            };
            cmd.args(["-map", &pad, "-c:a", "flac", "-map_metadata", "-1", "-f", "flac"]).arg(&o.partial);
        }
        let expected = tracks.iter().map(|t| t.mixed_ms()).max();
        let ran = ffmpeg::run(cmd, expected, ctx.cancel_flag(), &mut |p| ctx.progress("recording_mix", Some(p * 0.9)))?;
        if ran == Ran::Failed {
            return Err(ffmpeg::failure(
                &outputs[0].partial,
                AppError::coded("RECORDING_FINALIZE_FAILED", "FFmpeg 無法合併錄音檔，分塊仍保留，可以重試"),
            ));
        }
        Ok(())
    }

    fn finalize(&self, ctx: &JobContext, session: &SessionInfo) -> AppResult<()> {
        ctx.progress("recording_mix", Some(0.0));
        let tracks = self.plan(&session.id)?;
        let outputs = self.outputs(&session.meeting_id, &tracks);
        self.mix(ctx, session, &tracks, &outputs)?;
        ctx.check_cancelled()?;

        ctx.progress("recording_verify", Some(0.92));
        let dir = ffmpeg::require(self.resource_dir.as_deref())?;
        let expected_ms = tracks.iter().map(|t| t.mixed_ms()).max().unwrap_or(0);
        let mut probes = Vec::new();
        for o in &outputs {
            probes.push(ffmpeg::probe(&dir, &o.partial)?);
        }
        let mix_ms = probes.last().and_then(|p| p.duration_ms).unwrap_or(0);
        if mix_ms.abs_diff(expected_ms) > LENGTH_TOLERANCE_MS {
            tracing::warn!(mix_ms, expected_ms, "recording mix length mismatch");
            return Err(AppError::coded(
                "RECORDING_LENGTH_MISMATCH",
                format!("合併後的長度（{:.1} 秒）與錄音長度（{:.1} 秒）不符，分塊仍保留", mix_ms as f64 / 1e3, expected_ms as f64 / 1e3),
            ));
        }
        for o in &outputs {
            std::fs::rename(&o.partial, &o.file)?;
        }

        ctx.progress("recording_save", Some(0.97));
        let (title, date) = default_title(&session.started_at);
        let drift: Vec<Value> = tracks
            .iter()
            .map(|t| json!({ "track": t.track, "driftPpm": t.drift_ppm(), "corrected": t.stretch.is_some() }))
            .collect();
        let queued = self.db.with(|c| {
            // Fixed now, so a later mode switch does not move a queued job.
            let auto = crate::cloud_asr::auto_transcribe_engine(c)?;
            let language = default_language(c)?;
            let tx = c.transaction()?;
            tx.execute(
                "INSERT INTO meetings (id, title, meeting_date, duration_ms, language, transcript_status)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    session.meeting_id,
                    title,
                    date,
                    mix_ms as i64,
                    auto.is_some().then_some(&language),
                    if auto.is_some() { "queued" } else { "none" }
                ],
            )?;
            for (o, p) in outputs.iter().zip(&probes) {
                let size = std::fs::metadata(&o.file).map(|m| m.len() as i64).ok();
                tx.execute(
                    "INSERT INTO audio_files (id, meeting_id, kind, path, container, codec, sample_rate, channels,
                       duration_ms, header_duration_ms, size_bytes)
                     VALUES (?1, ?2, ?3, ?4, 'flac', 'flac', ?5, ?6, ?7, ?7, ?8)",
                    params![
                        crate::db::new_id(),
                        session.meeting_id,
                        o.kind,
                        o.stored,
                        p.sample_rate,
                        p.channels,
                        p.duration_ms.map(|d| d as i64),
                        size
                    ],
                )?;
            }
            store::add_event(&tx, &session.id, &json!({ "type": "finalized", "mixMs": mix_ms, "tracks": drift }))?;
            store::set_status(&tx, &session.id, Status::Done, None)?;
            tx.execute("UPDATE processing_jobs SET meeting_id = ?2 WHERE id = ?1", params![ctx.id, session.meeting_id])?;
            let queued = if let Some(engine) = auto {
                let opts = crate::meetings::TranscribeOptions { language, engine: Some(engine.into()), ..Default::default() };
                let params = serde_json::to_value(&opts).map_err(|e| AppError::Internal(e.to_string()))?;
                Some(JobQueue::insert_queued(&tx, JobKind::Transcribe, Some(&session.meeting_id), None, &params)?)
            } else {
                None
            };
            tx.commit()?;
            Ok(queued)
        })?;
        if let Some(job) = queued {
            ctx.announce_queued(&job);
        }

        // The meeting owns the FLAC files now; the chunks have served their purpose.
        let chunks = store::recording_dir(&self.paths, &session.meeting_id);
        if let Err(e) = std::fs::remove_dir_all(&chunks) {
            tracing::warn!("recording chunks not removed: {e}");
        }
        tracing::info!(mix_ms, tracks = tracks.len(), ?drift, "recording finalized");
        Ok(())
    }

    fn remove_partials(&self, meeting_id: &str) {
        let dir = crate::meetings::meeting_dir(&self.paths, meeting_id).join("audio");
        for kind in ["recording_mic", "recording_system", "recording_mix"] {
            for name in [format!("{kind}.flac.partial"), format!("{kind}.flac")] {
                let _ = std::fs::remove_file(dir.join(name));
            }
        }
        let _ = std::fs::remove_dir(&dir); // only if empty
    }
}

impl JobHandler for FinalizeJob {
    fn run(&self, ctx: &JobContext) -> AppResult<()> {
        if matches!(ctx.params.get("mode").and_then(Value::as_str), Some(crate::meetings::import_parts::MODE_MERGE | crate::meetings::import_parts::MODE_TRACKS)) {
            return crate::meetings::import_parts::run(&self.paths, &self.db, self.resource_dir.as_deref(), ctx);
        }
        let p: Params =
            serde_json::from_value(ctx.params.clone()).map_err(|_| AppError::InvalidInput("作業缺少錄音紀錄".into()))?;
        let session = self.db.with(|c| store::get(c, &p.session_id))?;
        if session.status == Status::Done.as_str() {
            return Ok(()); // committed before the worker stopped
        }
        if !self.db.with(|c| store::claim_for_finalize(c, &session.id))? {
            return Err(AppError::coded(BUSY, "這段錄音正在整理中，或已經不在未完成清單"));
        }
        // A chunk left open by a crash, or created without a row: rebuild from disk.
        let chunks = self.db.with(|c| store::chunks(c, &session.id))?;
        if chunks.is_empty() || chunks.iter().any(|c| c.frames.is_none()) {
            store::recover(&self.paths, &self.db, &session.id)?;
        }
        let session = self.db.with(|c| store::get(c, &session.id))?;
        self.finalize(ctx, &session)
    }

    fn finished(&self, ctx: &JobContext, result: &AppResult<()>) {
        let Err(e) = result else { return };
        if matches!(ctx.params.get("mode").and_then(Value::as_str), Some(crate::meetings::import_parts::MODE_MERGE | crate::meetings::import_parts::MODE_TRACKS)) {
            crate::meetings::import_parts::cleanup(&self.paths, &self.db, &ctx.id);
            return;
        }
        if e.code() == BUSY {
            return; // another run owns the session
        }
        let Some(id) = ctx.params.get("sessionId").and_then(Value::as_str) else { return };
        let Ok(session) = self.db.with(|c| store::get(c, id)) else { return };
        if session.status != Status::Finalizing.as_str() {
            return;
        }
        self.remove_partials(&session.meeting_id);
        let error = (e.code() != "CANCELLED").then(|| (e.code().to_string(), e.to_string()));
        let saved = self.db.with(|c| {
            store::set_status(c, id, Status::Interrupted, error.as_ref().map(|(c, m)| (c.as_str(), m.as_str())))
        });
        if let Err(e) = saved {
            tracing::warn!(code = e.code(), "finalize failure not recorded: {e}");
        }
    }
}

/// The configured language used when a finalized recording queues recognition.
pub(crate) fn default_language(c: &rusqlite::Connection) -> AppResult<String> {
    Ok(settings::get(c, "asr.default_language")?
        .and_then(|v| v.as_str().filter(|l| crate::meetings::LANGUAGES.contains(l)).map(str::to_string))
        .unwrap_or_else(|| "zh".into()))
}

#[cfg(test)]
mod tests;
