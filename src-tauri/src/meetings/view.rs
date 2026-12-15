//! Reading and editing meetings for the workspace (F-08, F-09).
//!
//! Edits go to the current transcript version in place: `edited_text` sits
//! next to the model's `raw_text` / `normalized_text`, which are never
//! changed, so an edit can always be undone back to what was recognised.

use std::fs;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{AppError, AppResult};
use crate::ffmpeg;
use crate::paths::AppPaths;

const MAX_SEGMENT_CHARS: usize = 10_000;
/// Waveform buckets per second of audio: enough for zooming into a
/// sentence, small enough for a two-hour meeting (~1.4 MB of JSON).
pub const PEAKS_PER_SECOND: u32 = 50;
const PEAKS_FILE: &str = "peaks.json";
/// Tags are joined with a separator no tag can contain (control
/// characters are dropped on import).
const TAG_SEP: char = '\u{1f}';

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MeetingSummary {
    pub id: String,
    pub title: String,
    pub meeting_date: String,
    pub duration_ms: Option<i64>,
    pub transcript_status: String,
    pub created_at: String,
    pub tags: Vec<String>,
    pub summary_status: String,
    pub is_favorite: bool,
    pub is_archived: bool,
    /// The workspace tab last open: 'transcript' or 'summary'.
    pub last_tab: String,
    pub notes: Option<String>,
}

/// Columns read by [`summary_from_row`]; anything a caller appends starts at
/// [`SUMMARY_COLUMN_COUNT`].
pub(super) const SUMMARY_COLUMNS: &str = "m.id, m.title, m.meeting_date, m.duration_ms, m.transcript_status, m.created_at,
     (SELECT group_concat(t.name, char(31)) FROM meeting_tags mt JOIN tags t ON t.id = mt.tag_id
       WHERE mt.meeting_id = m.id),
     m.summary_status, m.is_favorite, m.is_archived, m.last_tab, m.notes";
pub(super) const SUMMARY_COLUMN_COUNT: usize = 12;

pub(super) fn summary_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<MeetingSummary> {
    let tags: Option<String> = r.get(6)?;
    let mut tags: Vec<String> = tags.map(|t| t.split(TAG_SEP).map(str::to_string).collect()).unwrap_or_default();
    tags.sort();
    Ok(MeetingSummary {
        id: r.get(0)?,
        title: r.get(1)?,
        meeting_date: r.get(2)?,
        duration_ms: r.get(3)?,
        transcript_status: r.get(4)?,
        created_at: r.get(5)?,
        tags,
        summary_status: r.get(7)?,
        is_favorite: r.get(8)?,
        is_archived: r.get(9)?,
        last_tab: r.get(10)?,
        notes: r.get(11)?,
    })
}

/// Newest meetings first (archived ones are left out).
pub fn list(c: &Connection, limit: u32) -> AppResult<Vec<MeetingSummary>> {
    let mut s = c.prepare(&format!(
        "SELECT {SUMMARY_COLUMNS} FROM meetings m WHERE m.is_archived = 0 ORDER BY m.created_at DESC LIMIT ?1"
    ))?;
    let rows = s.query_map([limit.clamp(1, 500)], summary_from_row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioView {
    /// Absolute path, for the asset protocol (scoped to the meetings folder).
    pub path: String,
    pub file_name: Option<String>,
    pub codec: Option<String>,
    pub channels: Option<i64>,
    pub sample_rate: Option<i64>,
    pub size_bytes: Option<i64>,
    /// The 16 kHz recognition copy: a fallback the WebView can always play.
    pub asr_input_path: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionView {
    pub id: String,
    pub version_no: i64,
    pub source: String,
    pub created_at: String,
    /// What the run used and noticed: language, model, device, warnings.
    pub settings: Value,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioPartView {
    pub part_index: i64,
    pub file_name: String,
    pub offset_ms: Option<i64>,
    pub duration_ms: Option<i64>,
}

/// One file of a meeting kept as tracks, played on its own.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackView {
    pub part_index: i64,
    /// Absolute path, for the asset protocol (scoped to the meetings folder).
    pub path: String,
    pub file_name: String,
    /// Start on the meeting's timeline; known once recognition has prepared the audio.
    pub offset_ms: Option<i64>,
    /// Decoded length once prepared, else the container's claim.
    pub duration_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MeetingDetail {
    #[serde(flatten)]
    pub summary: MeetingSummary,
    pub language: Option<String>,
    pub audio: Option<AudioView>,
    pub parts: Vec<AudioPartView>,
    /// `single`, `merged` or `tracks`.
    pub audio_layout: String,
    /// Each file of a meeting kept as tracks (empty otherwise).
    pub tracks: Vec<TrackView>,
    /// The 16 kHz recognition copy: a fallback for audio that will not play.
    pub asr_input_path: Option<String>,
    pub version: Option<VersionView>,
}

fn not_found(e: rusqlite::Error) -> AppError {
    match e {
        rusqlite::Error::QueryReturnedNoRows => AppError::NotFound("會議".into()),
        e => e.into(),
    }
}

fn absolute(paths: &AppPaths, stored: &str) -> AppResult<String> {
    Ok(paths.resolve_stored(stored)?.to_string_lossy().into_owned())
}

pub fn detail(paths: &AppPaths, c: &Connection, id: &str) -> AppResult<MeetingDetail> {
    let (summary, language, audio_layout) = c
        .query_row(
            &format!("SELECT {SUMMARY_COLUMNS}, m.language, m.audio_layout FROM meetings m WHERE m.id = ?1"),
            [id],
            |r| Ok((
                summary_from_row(r)?,
                r.get::<_, Option<String>>(SUMMARY_COLUMN_COUNT)?,
                r.get::<_, String>(SUMMARY_COLUMN_COUNT + 1)?,
            )),
        )
        .map_err(not_found)?;

    let asr_input: Option<String> = c
        .query_row(
            "SELECT path FROM audio_files WHERE meeting_id = ?1 AND kind = 'asr_input' ORDER BY created_at DESC LIMIT 1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    let asr_input_path = match asr_input {
        Some(p) => Some(absolute(paths, &p)?),
        None => None,
    };
    let audio = c
        .query_row(
            &format!(
                "SELECT path, original_filename, codec, channels, sample_rate, size_bytes FROM audio_files
                 WHERE meeting_id = ?1 AND {} {}",
                super::SOURCE_AUDIO,
                super::SOURCE_AUDIO_ORDER
            ),
            [id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()?
        .map(|(path, file_name, codec, channels, sample_rate, size_bytes)| -> AppResult<AudioView> {
            Ok(AudioView {
                path: absolute(paths, &path)?,
                file_name,
                codec,
                channels,
                sample_rate,
                size_bytes,
                asr_input_path: asr_input_path.clone(),
            })
        })
        .transpose()?;

    let version = c
        .query_row(
            "SELECT id, version_no, source, created_at, settings_json FROM transcript_versions
             WHERE meeting_id = ?1 AND is_current = 1",
            [id],
            |r| {
                let settings: Option<String> = r.get(4)?;
                Ok(VersionView {
                    id: r.get(0)?,
                    version_no: r.get(1)?,
                    source: r.get(2)?,
                    created_at: r.get(3)?,
                    settings: settings.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null),
                })
            },
        )
        .optional()?;

    let mut statement = c.prepare(
        "SELECT part_index, original_filename, offset_ms, coalesce(duration_ms, header_duration_ms)
         FROM audio_files WHERE meeting_id = ?1 AND kind = 'import_part' ORDER BY part_index",
    )?;
    let parts = statement.query_map([id], |r| Ok(AudioPartView {
        part_index: r.get(0)?,
        file_name: r.get(1)?,
        offset_ms: r.get(2)?,
        duration_ms: r.get(3)?,
    }))?.collect::<Result<_, _>>()?;
    let tracks = if audio_layout == "tracks" {
        let mut statement = c.prepare(
            "SELECT part_index, path, original_filename, offset_ms, coalesce(duration_ms, header_duration_ms)
             FROM audio_files WHERE meeting_id = ?1 AND kind = 'import_part' ORDER BY part_index",
        )?;
        let rows = statement.query_map([id], |r| Ok((
            r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get(3)?, r.get(4)?,
        )))?;
        rows.map(|row| {
            let (part_index, stored, file_name, offset_ms, duration_ms) = row?;
            Ok(TrackView { part_index, path: absolute(paths, &stored)?, file_name, offset_ms, duration_ms })
        }).collect::<AppResult<Vec<_>>>()?
    } else {
        Vec::new()
    };
    Ok(MeetingDetail { summary, language, audio, version, parts, audio_layout, tracks, asr_input_path })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeakerView {
    pub id: String,
    pub label: String,
    pub display_name: Option<String>,
    pub color_index: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SegmentView {
    pub id: String,
    pub seq: i64,
    pub speaker_id: Option<String>,
    pub start_ms: i64,
    pub end_ms: i64,
    pub raw_text: String,
    pub normalized_text: Option<String>,
    pub edited_text: Option<String>,
    pub avg_logprob: Option<f64>,
    pub no_speech_prob: Option<f64>,
    pub is_overlap: bool,
    pub flags: Value,
    pub is_edited: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptView {
    pub version_id: String,
    pub speakers: Vec<SpeakerView>,
    pub segments: Vec<SegmentView>,
}

/// The current version's segments and the speakers they use, or None
/// while the meeting has no transcript yet.
pub fn transcript(c: &Connection, meeting_id: &str) -> AppResult<Option<TranscriptView>> {
    let Some(version_id): Option<String> = c
        .query_row(
            "SELECT id FROM transcript_versions WHERE meeting_id = ?1 AND is_current = 1",
            [meeting_id],
            |r| r.get(0),
        )
        .optional()?
    else {
        return Ok(None);
    };
    transcript_version(c, meeting_id, version_id)
}

/// Speakers this version uses, plus manually added speakers still unassigned.
pub(crate) fn version_speakers(c: &Connection, meeting_id: &str, version_id: &str) -> AppResult<Vec<SpeakerView>> {
    let mut s = c.prepare(
        "SELECT id, label, display_name, color_index FROM speakers
         WHERE meeting_id = ?2 AND (
           id IN (SELECT speaker_id FROM transcript_segments WHERE version_id = ?1)
           OR id NOT IN (SELECT s.speaker_id FROM transcript_segments s JOIN transcript_versions v ON v.id = s.version_id
                         WHERE v.meeting_id = ?2 AND s.speaker_id IS NOT NULL))
         ORDER BY length(label), label",
    )?;
    let speakers = s
        .query_map(params![version_id, meeting_id], |r| {
            Ok(SpeakerView { id: r.get(0)?, label: r.get(1)?, display_name: r.get(2)?, color_index: r.get(3)? })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(speakers)
}

/// Any version of a meeting's transcript (for comparing versions).
pub fn transcript_version(c: &Connection, meeting_id: &str, version_id: String) -> AppResult<Option<TranscriptView>> {
    let found: Option<String> = c
        .query_row(
            "SELECT id FROM transcript_versions WHERE id = ?1 AND meeting_id = ?2",
            params![version_id, meeting_id],
            |r| r.get(0),
        )
        .optional()?;
    if found.is_none() {
        return Err(AppError::NotFound("逐字稿版本".into()));
    }
    let speakers = version_speakers(c, meeting_id, &version_id)?;

    let mut s = c.prepare(
        "SELECT id, seq, speaker_id, start_ms, end_ms, raw_text, normalized_text, edited_text,
                avg_logprob, no_speech_prob, is_overlap, flags_json, is_edited
         FROM transcript_segments WHERE version_id = ?1 ORDER BY seq",
    )?;
    let segments = s
        .query_map([&version_id], |r| {
            let flags: Option<String> = r.get(11)?;
            Ok(SegmentView {
                id: r.get(0)?,
                seq: r.get(1)?,
                speaker_id: r.get(2)?,
                start_ms: r.get(3)?,
                end_ms: r.get(4)?,
                raw_text: r.get(5)?,
                normalized_text: r.get(6)?,
                edited_text: r.get(7)?,
                avg_logprob: r.get(8)?,
                no_speech_prob: r.get(9)?,
                is_overlap: r.get::<_, i64>(10)? != 0,
                flags: flags.and_then(|f| serde_json::from_str(&f).ok()).unwrap_or(Value::Null),
                is_edited: r.get::<_, i64>(12)? != 0,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(Some(TranscriptView { version_id, speakers, segments }))
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SegmentEdit {
    pub segment_id: String,
    /// The new text; None goes back to what was recognised.
    pub text: Option<String>,
}

/// Save one segment's text. Only the current version can be edited: older
/// versions are history.
pub fn edit_segment(c: &mut Connection, edit: &SegmentEdit) -> AppResult<()> {
    let text = edit.text.as_deref().map(|t| t.trim().to_string());
    if let Some(t) = &text {
        if t.chars().count() > MAX_SEGMENT_CHARS {
            return Err(AppError::InvalidInput(format!("一個段落最多 {MAX_SEGMENT_CHARS} 字")));
        }
    }
    let tx = c.transaction()?;
    let (meeting_id, current): (String, i64) = tx
        .query_row(
            "SELECT v.meeting_id, v.is_current FROM transcript_segments s
             JOIN transcript_versions v ON v.id = s.version_id WHERE s.id = ?1",
            [&edit.segment_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => AppError::NotFound("逐字稿段落".into()),
            e => e.into(),
        })?;
    if current == 0 {
        return Err(AppError::InvalidInput("只能編輯目前版本的逐字稿".into()));
    }
    tx.execute(
        "UPDATE transcript_segments SET edited_text = ?2, is_edited = ?3,
           updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id = ?1",
        params![edit.segment_id, text, text.is_some() as i64],
    )?;
    // A summary written from the old text may no longer match (F-08).
    tx.execute(
        "UPDATE meetings SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now'),
           summary_status = CASE WHEN summary_status = 'done' THEN 'stale' ELSE summary_status END
         WHERE id = ?1",
        [&meeting_id],
    )?;
    tx.commit()?;
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Peaks {
    pub per_second: u32,
    pub duration_ms: u64,
    /// Loudest sample of each bucket, 0–255.
    pub data: Vec<u8>,
}

/// Waveform outline of a 16 kHz mono PCM16 WAV, one value per bucket.
pub fn compute_peaks(wav: &Path, sample_rate: u32, per_second: u32) -> AppResult<Peaks> {
    let (offset, len) = ffmpeg::wav_data(wav)?;
    let mut f = fs::File::open(wav)?;
    f.seek(SeekFrom::Start(offset))?;
    let mut r = BufReader::with_capacity(1 << 20, f.take(len));
    let bucket = (sample_rate / per_second).max(1) as usize;
    let mut data = Vec::with_capacity((len / 2 / bucket as u64 + 1) as usize);
    let mut buf = vec![0u8; bucket * 2 * 256];
    let (mut peak, mut n) = (0u16, 0usize);
    loop {
        let got = read_full(&mut r, &mut buf)?;
        if got < 2 {
            break;
        }
        for s in buf[..got - got % 2].chunks_exact(2) {
            peak = peak.max(i16::from_le_bytes([s[0], s[1]]).unsigned_abs());
            n += 1;
            if n == bucket {
                data.push(scale(peak));
                (peak, n) = (0, 0);
            }
        }
    }
    if n > 0 {
        data.push(scale(peak));
    }
    Ok(Peaks { per_second, duration_ms: len / 2 * 1000 / sample_rate as u64, data })
}

fn scale(peak: u16) -> u8 {
    ((peak as u32 * 255 + 16_383) / 32_768).min(255) as u8
}

fn read_full(r: &mut impl Read, buf: &mut [u8]) -> AppResult<usize> {
    let mut got = 0;
    while got < buf.len() {
        match r.read(&mut buf[got..])? {
            0 => break,
            k => got += k,
        }
    }
    Ok(got)
}

/// The meeting's waveform, computed from the recognition input on first
/// use and cached next to it. None until that input exists.
pub fn peaks(paths: &AppPaths, c: &Connection, meeting_id: &str) -> AppResult<Option<Peaks>> {
    let Some((stored, rate)): Option<(String, Option<i64>)> = c
        .query_row(
            "SELECT path, sample_rate FROM audio_files WHERE meeting_id = ?1 AND kind = 'asr_input'
             ORDER BY created_at DESC LIMIT 1",
            [meeting_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
    else {
        return Ok(None);
    };
    let wav = paths.resolve_stored(&stored)?;
    if !wav.exists() {
        return Ok(None);
    }
    let cache = wav.with_file_name(PEAKS_FILE);
    let fresh = |p: &Path| -> Option<()> {
        let cached = fs::metadata(p).ok()?.modified().ok()?;
        (cached >= fs::metadata(&wav).ok()?.modified().ok()?).then_some(())
    };
    if fresh(&cache).is_some() {
        if let Ok(p) = fs::read(&cache).map_err(AppError::from).and_then(|b| {
            serde_json::from_slice::<Peaks>(&b).map_err(|e| AppError::Internal(e.to_string()))
        }) {
            if p.per_second == PEAKS_PER_SECOND {
                return Ok(Some(p));
            }
        }
    }
    let rate = rate.map(|r| r as u32).unwrap_or(ffmpeg::ASR_SAMPLE_RATE);
    let p = compute_peaks(&wav, rate, PEAKS_PER_SECOND)?;
    // The cache is a convenience: failing to write it is not an error.
    let tmp = cache.with_extension("json.partial");
    if fs::write(&tmp, serde_json::to_vec(&p).unwrap_or_default()).and_then(|_| fs::rename(&tmp, &cache)).is_err() {
        let _ = fs::remove_file(&tmp);
        tracing::warn!(meeting = %meeting_id, "peaks cache not written");
    }
    let rel = format!("meetings/{meeting_id}/work/{PEAKS_FILE}");
    c.execute(
        "UPDATE audio_files SET peaks_path = ?2 WHERE meeting_id = ?1 AND kind = 'asr_input'",
        params![meeting_id, rel],
    )?;
    Ok(Some(p))
}
