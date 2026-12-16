//! Writing a finished transcript: a new version, its speakers and segments,
//! in one transaction. Earlier versions, and the edits in them, are never
//! touched (F-08: re-recognition creates a version, it does not overwrite).

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::db;
use crate::error::{AppError, AppResult};

/// `transcript.json` as written by the engine's `assemble` (or by
/// `cloud_asr::assemble` for cloud transcription).
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptFile {
    pub segments: Vec<SegmentOut>,
    /// Diarization labels in order of first appearance.
    pub speakers: Vec<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SegmentOut {
    pub start: f64,
    pub end: f64,
    pub speaker: Option<String>,
    pub raw_text: String,
    pub normalized_text: String,
    pub avg_logprob: Option<f64>,
    pub no_speech_prob: Option<f64>,
    #[serde(default)]
    pub overlap: bool,
    #[serde(default)]
    pub flags: Map<String, Value>,
}

/// A, B, … Z, AA, AB, …
pub fn speaker_label(mut n: usize) -> String {
    let mut s = Vec::new();
    loop {
        s.push(b'A' + (n % 26) as u8);
        if n < 26 {
            break;
        }
        n = n / 26 - 1;
    }
    s.reverse();
    String::from_utf8(s).unwrap_or_default()
}

fn ms(seconds: f64) -> i64 {
    (seconds.max(0.0) * 1000.0).round() as i64
}

#[cfg(test)]
pub fn save_transcript(
    c: &mut Connection,
    meeting_id: &str,
    t: &TranscriptFile,
    model_id: Option<&str>,
    settings: &Value,
) -> AppResult<String> {
    let tx = c.transaction()?;
    let version = write_transcript(&tx, meeting_id, t, model_id, settings)?;
    tx.commit()?;
    Ok(version)
}

/// Write `t` as the meeting's new current version. Returns the version id.
///
/// Speakers: each recognition run gets its own speaker rows (labels continue
/// after the meeting's existing ones). Diarization labels from different
/// runs do not name the same person, so reusing them would attach a name
/// the user gave in one version to someone else in another.
pub(super) fn write_transcript(
    tx: &rusqlite::Transaction<'_>,
    meeting_id: &str,
    t: &TranscriptFile,
    model_id: Option<&str>,
    settings: &Value,
) -> AppResult<String> {
    let exists: Option<String> =
        tx.query_row("SELECT id FROM meetings WHERE id = ?1", [meeting_id], |r| r.get(0)).optional()?;
    if exists.is_none() {
        return Err(AppError::NotFound("這場會議（可能已被刪除）".into()));
    }

    let existing: i64 = tx.query_row("SELECT count(*) FROM speakers WHERE meeting_id = ?1", [meeting_id], |r| r.get(0))?;
    let mut speaker_ids: HashMap<&str, String> = HashMap::new();
    let mut ordered: Vec<&str> = t.speakers.iter().map(String::as_str).collect();
    for s in &t.segments {
        if let Some(label) = s.speaker.as_deref() {
            if !ordered.contains(&label) {
                ordered.push(label);
            }
        }
    }
    for (i, diar_label) in ordered.into_iter().enumerate() {
        let n = existing as usize + i;
        let id = db::new_id();
        tx.execute(
            "INSERT INTO speakers (id, meeting_id, label, color_index, diarization_label) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, meeting_id, speaker_label(n), n as i64, diar_label],
        )?;
        speaker_ids.insert(diar_label, id);
    }

    let (version_no, parent): (i64, Option<String>) = tx.query_row(
        "SELECT COALESCE(MAX(version_no), 0) + 1,
                (SELECT id FROM transcript_versions WHERE meeting_id = ?1 AND is_current = 1)
         FROM transcript_versions WHERE meeting_id = ?1",
        [meeting_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let version_id = db::new_id();
    let rediarize = settings.get("mode").and_then(Value::as_str) == Some("rediarize");
    tx.execute(
        "UPDATE transcript_versions SET is_current = 0, note = COALESCE(note, ?2) WHERE meeting_id = ?1 AND is_current = 1",
        params![meeting_id, rediarize.then_some("重跑講者分離前")],
    )?;
    tx.execute(
        "INSERT INTO transcript_versions (id, meeting_id, version_no, source, parent_version_id, model_id, settings_json, is_current)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1)",
        params![
            version_id,
            meeting_id,
            version_no,
            match (version_no, rediarize) {
                (1, _) => "asr",
                (_, true) => "rediarize",
                _ => "reprocess",
            },
            parent,
            model_id,
            settings.to_string()
        ],
    )?;

    {
        let mut ins = tx.prepare(
            "INSERT INTO transcript_segments (id, version_id, seq, speaker_id, start_ms, end_ms, raw_text, normalized_text,
               avg_logprob, no_speech_prob, is_overlap, flags_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        )?;
        for (i, s) in t.segments.iter().enumerate() {
            let start = ms(s.start);
            let end = ms(s.end).max(start);
            ins.execute(params![
                db::new_id(),
                version_id,
                i as i64 + 1,
                s.speaker.as_deref().and_then(|l| speaker_ids.get(l)),
                start,
                end,
                s.raw_text,
                (!s.normalized_text.is_empty()).then_some(&s.normalized_text),
                s.avg_logprob,
                s.no_speech_prob,
                s.overlap,
                (!s.flags.is_empty()).then(|| Value::Object(s.flags.clone()).to_string()),
            ])?;
        }
    }

    tx.execute(
        "UPDATE meetings SET transcript_status = 'done', updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now'),
           summary_status = CASE WHEN summary_status = 'done' THEN 'stale' ELSE summary_status END WHERE id = ?1",
        [meeting_id],
    )?;
    Ok(version_id)
}

/// What the meeting list should show after a run that did not produce a
/// transcript: keep showing an earlier transcript if there is one.
pub fn settle_status(c: &Connection, meeting_id: &str, failed: bool) -> AppResult<()> {
    c.execute(
        "UPDATE meetings SET transcript_status = CASE
             WHEN EXISTS (SELECT 1 FROM transcript_versions WHERE meeting_id = ?1) THEN 'done'
             WHEN ?2 THEN 'failed' ELSE 'none' END,
           updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now')
         WHERE id = ?1",
        params![meeting_id, failed],
    )?;
    Ok(())
}

pub fn set_status(c: &Connection, meeting_id: &str, status: &str) -> AppResult<()> {
    c.execute(
        "UPDATE meetings SET transcript_status = ?2, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id = ?1",
        params![meeting_id, status],
    )?;
    Ok(())
}
