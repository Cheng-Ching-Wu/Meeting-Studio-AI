//! Recognising one segment's stretch of audio again (F-05): a region
//! flagged as possibly missed, or a segment heard in the wrong language.
//!
//! Two steps, like re-applying the dictionary: `run` asks the engine and
//! returns the new segments without saving anything; `apply` replaces the
//! segment with them in a new version (source `reprocess`), keeping the
//! one before.
//!
//! In cloud mode `run_cloud` cuts the stretch with FFmpeg and sends it to
//! the cloud provider instead; no engine or model is needed.

use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::pipeline::{Files, Pipeline};
use super::speakers::copy_version;
use super::{LANGUAGES, TranscribeOptions};
use crate::cloud_asr::{self, Poll};
use crate::db;
use crate::error::{AppError, AppResult};
use crate::ffmpeg;
use crate::vocabulary::Dictionary;

/// The engine refuses longer ranges; a segment is normally under 30 s.
pub const MAX_RANGE_MS: i64 = 600_000;
const MAX_TEXT_CHARS: usize = 10_000;

struct Target {
    version_id: String,
    start_ms: i64,
    end_ms: i64,
    /// The meeting's language (detected, else requested).
    language: String,
    asr_model: Option<String>,
}

fn target(c: &Connection, meeting_id: &str, segment_id: &str) -> AppResult<Target> {
    let (version_id, start_ms, end_ms, settings): (String, i64, i64, Option<String>) = c
        .query_row(
            "SELECT v.id, s.start_ms, s.end_ms, v.settings_json
             FROM transcript_segments s JOIN transcript_versions v ON v.id = s.version_id
             WHERE s.id = ?1 AND v.meeting_id = ?2 AND v.is_current = 1",
            params![segment_id, meeting_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?
        .ok_or_else(|| AppError::NotFound("這個段落（逐字稿可能已有變動，請重新整理）".into()))?;
    let settings: Value = settings.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
    let text = |p: &str| settings.pointer(p).and_then(Value::as_str).map(str::to_string);
    Ok(Target {
        version_id,
        start_ms,
        end_ms,
        language: text("/language/detected").or_else(|| text("/language/requested")).unwrap_or_default(),
        asr_model: text("/asrModel"),
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSegment {
    pub start_ms: i64,
    pub end_ms: i64,
    pub raw_text: String,
    pub normalized_text: String,
    #[serde(default)]
    pub avg_logprob: Option<f64>,
    #[serde(default)]
    pub no_speech_prob: Option<f64>,
    /// e.g. `{"hallucination":"boilerplate"}`.
    #[serde(default)]
    pub flags: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RetranscribePreview {
    /// Apply only while this is still the current version.
    pub version_id: String,
    pub segment_id: String,
    pub start_ms: i64,
    pub end_ms: i64,
    /// What Whisper heard, when it detected the language itself.
    pub language: Option<String>,
    pub model_id: String,
    pub segments: Vec<NewSegment>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EngineSegment {
    start: f64,
    end: f64,
    raw_text: String,
    normalized_text: String,
    avg_logprob: Option<f64>,
    no_speech_prob: Option<f64>,
    #[serde(default)]
    flags: Map<String, Value>,
}

/// Ask the engine for the segment's stretch again, in `language`. Nothing
/// is saved. The engine must be running.
pub fn run(p: &Pipeline, meeting_id: &str, segment_id: &str, language: &str) -> AppResult<RetranscribePreview> {
    let (t, dict, input) = checked(p, meeting_id, segment_id, language)?;

    let device = p.choose_device(None, &|| {})?;
    // The model the transcript came from, while it is still downloaded.
    let opts = TranscribeOptions {
        language: language.to_string(),
        asr_model: t.asr_model.filter(|id| p.models.ready_dir(id).is_ok()),
        ..Default::default()
    };
    let (model_id, model_dir) = p.pick_asr(&opts, &device)?;
    let (prompt, _) = dict.prompt();
    let script = if language == "auto" { t.language.as_str() } else { language };
    let r = p.engine.request(
        "transcribe_range",
        json!({
            "audio": input, "model": model_dir, "computeType": device.compute_type,
            "language": language, "prompt": prompt,
            "start": t.start_ms as f64 / 1000.0, "end": t.end_ms as f64 / 1000.0,
            "device": device.kind, "deviceIndex": device.index,
            "dictionary": dict.rules, "convert": !matches!(script, "ja" | "ko"),
        }),
        Duration::from_secs(600),
        &mut |_, _| {},
    )?;
    let raw: Vec<EngineSegment> = serde_json::from_value(r.get("segments").cloned().unwrap_or(Value::Null))
        .map_err(|e| {
            tracing::error!("transcribe_range returned an unexpected shape: {e}");
            AppError::Internal("AI 引擎回傳的資料格式不正確".into())
        })?;
    let segments = to_segments(raw, t.start_ms, t.end_ms);
    tracing::info!(meeting = %meeting_id, model = model_id, language, segments = segments.len(), "segment re-recognised");
    Ok(RetranscribePreview {
        version_id: t.version_id,
        segment_id: segment_id.to_string(),
        start_ms: t.start_ms,
        end_ms: t.end_ms,
        language: r.get("language").and_then(Value::as_str).map(str::to_string),
        model_id: model_id.to_string(),
        segments,
    })
}

/// The segment, the dictionary and the recognition input, once the request is valid.
fn checked(p: &Pipeline, meeting_id: &str, segment_id: &str, language: &str) -> AppResult<(Target, Dictionary, std::path::PathBuf)> {
    if !LANGUAGES.contains(&language) {
        return Err(AppError::InvalidInput("不支援的語言設定".into()));
    }
    let (t, dict) = p.db.with(|c| Ok((target(c, meeting_id, segment_id)?, Dictionary::load(c)?)))?;
    if t.end_ms <= t.start_ms {
        return Err(AppError::InvalidInput("這個段落沒有長度，無法重新辨識".into()));
    }
    if t.end_ms - t.start_ms > MAX_RANGE_MS {
        return Err(AppError::InvalidInput("段落超過 10 分鐘，無法單段重新辨識".into()));
    }
    let input = Files::new(&super::work_dir(&p.paths, meeting_id)).input;
    if !input.is_file() {
        return Err(AppError::coded("AUDIO_MISSING", "找不到辨識用的音訊，請重新執行整場辨識"));
    }
    Ok((t, dict, input))
}

/// The same with the cloud provider: the stretch is cut and compressed,
/// uploaded, recognised, and deleted from the provider afterwards. Nothing
/// is saved locally. The provider bills the stretch's length.
pub fn run_cloud(p: &Pipeline, meeting_id: &str, segment_id: &str, language: &str) -> AppResult<RetranscribePreview> {
    let (t, dict, input) = checked(p, meeting_id, segment_id, language)?;
    let provider_id = p.db.with(|c| cloud_asr::selected_provider(c))?;
    let name = provider_id.name();
    let provider = match &p.cloud {
        Some(open) => open(provider_id)?,
        None => {
            let compat = p.db.with(|c| cloud_asr::compat_config(c))?;
            cloud_asr::open(provider_id, Duration::from_secs(120), compat.as_ref())?
        }
    };
    let cancel = AtomicBool::new(false);
    let clip = input.with_file_name(format!("retranscribe-{}.ogg", db::new_id()));
    let ffmpeg_dir = ffmpeg::require(p.resource_dir.as_deref())?;
    ffmpeg::encode_range_for_upload(&ffmpeg_dir, &input, &clip, t.start_ms, t.end_ms, &cancel)?;
    let request = cloud_asr::Request { language: language.to_string(), keyterms: dict.prompt_terms.clone(), ..Default::default() };
    if provider.synchronous() {
        let length = (t.end_ms - t.start_ms) as u64;
        let result = cloud_asr::transcribe_file(provider.as_ref(), &ffmpeg_dir, &clip, length, &request, &cancel);
        let _ = std::fs::remove_file(&clip);
        return Ok(preview(meeting_id, segment_id, &t, &dict, result?));
    }
    let upload = provider.upload(&clip, &cancel);
    let _ = std::fs::remove_file(&clip);
    let job = provider.submit(&upload?, &request, &cancel)?;
    let deadline = Instant::now() + Duration::from_secs(300);
    let recognition = loop {
        match provider.poll(&job, &cancel) {
            Ok(Poll::Pending) => {}
            Ok(Poll::Done(r)) => break r,
            Ok(Poll::Failed(message)) => {
                tracing::warn!(provider = provider_id.as_str(), message_len = message.len(), "cloud segment recognition failed");
                return Err(AppError::coded("CLOUD_ASR_FAILED", format!("{name} 無法辨識這一段，可以換一種語言再試")));
            }
            Err(e) => {
                let _ = provider.delete(&job);
                return Err(e);
            }
        }
        if Instant::now() > deadline {
            let _ = provider.delete(&job);
            return Err(AppError::coded("CLOUD_ASR_TIMEOUT", format!("{name} 處理時間過長，請稍後再試")));
        }
        cloud_asr::wait(Duration::from_secs(2), &cancel)?;
    };
    if let Err(e) = provider.delete(&job) {
        tracing::warn!(provider = provider_id.as_str(), code = e.code(), "could not delete the cloud segment transcript");
    }
    Ok(preview(meeting_id, segment_id, &t, &dict, recognition))
}

/// A cloud recognition of the segment's stretch, as the preview.
fn preview(meeting_id: &str, segment_id: &str, t: &Target, dict: &Dictionary, recognition: cloud_asr::Recognition) -> RetranscribePreview {
    let (file, _) = cloud_asr::assemble::assemble(&recognition, &crate::textnorm::Dictionary::from_rules(&dict.rules));
    let segments = from_assembled(file.segments, t.start_ms, t.end_ms);
    let model_id = super::pipeline::cloud_model_id(&recognition);
    tracing::info!(meeting = %meeting_id, model = model_id, segments = segments.len(), "segment re-recognised in the cloud");
    RetranscribePreview {
        version_id: t.version_id.clone(),
        segment_id: segment_id.to_string(),
        start_ms: t.start_ms,
        end_ms: t.end_ms,
        language: cloud_asr::our_language(recognition.language.as_deref()),
        model_id,
        segments,
    }
}

/// Assembled cloud segments, timed from the start of the clip, as segments of the meeting.
fn from_assembled(raw: Vec<super::store::SegmentOut>, start_ms: i64, end_ms: i64) -> Vec<NewSegment> {
    let shifted = raw
        .into_iter()
        .map(|s| EngineSegment {
            start: s.start + start_ms as f64 / 1000.0,
            end: s.end + start_ms as f64 / 1000.0,
            raw_text: s.raw_text,
            normalized_text: s.normalized_text,
            avg_logprob: s.avg_logprob,
            no_speech_prob: s.no_speech_prob,
            flags: s.flags,
        })
        .collect();
    to_segments(shifted, start_ms, end_ms)
}

fn to_segments(raw: Vec<EngineSegment>, start_ms: i64, end_ms: i64) -> Vec<NewSegment> {
    let ms = |s: f64| ((s * 1000.0).round() as i64).clamp(start_ms, end_ms);
    raw.into_iter()
        .filter(|s| !s.raw_text.trim().is_empty())
        .map(|s| {
            let start = ms(s.start);
            NewSegment {
                start_ms: start,
                end_ms: ms(s.end).max(start),
                raw_text: s.raw_text,
                normalized_text: s.normalized_text,
                avg_logprob: s.avg_logprob,
                no_speech_prob: s.no_speech_prob,
                flags: s.flags,
            }
        })
        .collect()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetranscribeApply {
    pub meeting_id: String,
    pub version_id: String,
    pub segment_id: String,
    pub segments: Vec<NewSegment>,
}

/// Replace the segment with the reviewed ones in a new version; the
/// version before is kept. Returns the new version's id.
pub fn apply(c: &mut Connection, a: &RetranscribeApply) -> AppResult<String> {
    if a.segments.is_empty() {
        return Err(AppError::InvalidInput("沒有要套用的段落".into()));
    }
    for s in &a.segments {
        let text = s.normalized_text.trim();
        if s.raw_text.trim().is_empty() || text.is_empty() {
            return Err(AppError::InvalidInput("段落文字不可為空".into()));
        }
        if text.chars().count() > MAX_TEXT_CHARS || s.raw_text.chars().count() > MAX_TEXT_CHARS {
            return Err(AppError::InvalidInput("段落文字過長".into()));
        }
        if s.start_ms < 0 || s.end_ms < s.start_ms {
            return Err(AppError::InvalidInput("段落時間不正確".into()));
        }
    }
    let tx = c.transaction()?;
    let current: Option<String> = tx
        .query_row(
            "SELECT id FROM transcript_versions WHERE meeting_id = ?1 AND is_current = 1",
            [&a.meeting_id],
            |r| r.get(0),
        )
        .optional()?;
    if current.as_deref() != Some(a.version_id.as_str()) {
        return Err(AppError::coded("STALE_PREVIEW", "逐字稿在重新辨識之後有變動，請重新執行"));
    }
    let (seq, speaker_id, start_ms, end_ms): (i64, Option<String>, i64, i64) = tx
        .query_row(
            "SELECT seq, speaker_id, start_ms, end_ms FROM transcript_segments WHERE id = ?1 AND version_id = ?2",
            params![a.segment_id, a.version_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?
        .ok_or_else(|| AppError::NotFound("這個段落".into()))?;

    let id = copy_version(&tx, &a.meeting_id, &a.version_id, "reprocess", Some("重新辨識前"))?;
    tx.execute("DELETE FROM transcript_segments WHERE version_id = ?1 AND seq = ?2", params![id, seq])?;
    let extra = a.segments.len() as i64 - 1;
    if extra > 0 {
        // Two steps: (version_id, seq) is unique at every row update.
        tx.execute("UPDATE transcript_segments SET seq = -seq WHERE version_id = ?1 AND seq > ?2", params![id, seq])?;
        tx.execute(
            "UPDATE transcript_segments SET seq = -seq + ?2 WHERE version_id = ?1 AND seq < 0",
            params![id, extra],
        )?;
    }
    let mut ins = tx.prepare(
        "INSERT INTO transcript_segments (id, version_id, seq, speaker_id, start_ms, end_ms, raw_text, normalized_text,
           avg_logprob, no_speech_prob, is_overlap, flags_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, ?11)",
    )?;
    for (i, s) in a.segments.iter().enumerate() {
        let start = s.start_ms.clamp(start_ms, end_ms);
        let mut flags = s.flags.clone();
        flags.insert("retranscribed".into(), Value::Bool(true));
        ins.execute(params![
            db::new_id(),
            id,
            seq + i as i64,
            speaker_id,
            start,
            s.end_ms.clamp(start, end_ms),
            s.raw_text.trim(),
            s.normalized_text.trim(),
            s.avg_logprob,
            s.no_speech_prob,
            Value::Object(flags).to_string(),
        ])?;
    }
    drop(ins);
    tx.execute(
        "UPDATE meetings SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now'),
           summary_status = CASE WHEN summary_status = 'done' THEN 'stale' ELSE summary_status END
         WHERE id = ?1",
        [&a.meeting_id],
    )?;
    tx.commit()?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_segments_are_clamped_to_the_range() {
        let seg = |start: f64, end: f64, text: &str| EngineSegment {
            start,
            end,
            raw_text: text.into(),
            normalized_text: text.into(),
            avg_logprob: None,
            no_speech_prob: None,
            flags: Map::new(),
        };
        let out = to_segments(vec![seg(9.7, 11.2, "a"), seg(11.0, 11.0, "  "), seg(12.0, 16.0, "b")], 10_000, 15_000);
        assert_eq!(out.iter().map(|s| (s.start_ms, s.end_ms)).collect::<Vec<_>>(), vec![(10_000, 11_200), (12_000, 15_000)]);
    }
}
