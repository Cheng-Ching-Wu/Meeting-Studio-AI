//! Structural edits of the current version's segments (F-08): split, merge,
//! delete, add, change times.
//!
//! Every one of them is "remove these rows, insert these rows", and so is
//! its undo (the same with the sides swapped, the removed rows keeping
//! their ids). The front end builds both; this checks and writes them in
//! one transaction, then renumbers the version by time.

use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::error::{AppError, AppResult};

const MAX_SEGMENT_CHARS: usize = 10_000;
/// One operation touches a few rows; this only bounds a bad request.
const MAX_ROWS: usize = 500;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SegmentRow {
    pub id: String,
    pub speaker_id: Option<String>,
    pub start_ms: i64,
    pub end_ms: i64,
    pub raw_text: String,
    pub normalized_text: Option<String>,
    pub edited_text: Option<String>,
    #[serde(default)]
    pub avg_logprob: Option<f64>,
    #[serde(default)]
    pub no_speech_prob: Option<f64>,
    #[serde(default)]
    pub is_overlap: bool,
    #[serde(default)]
    pub flags: Option<Map<String, Value>>,
    #[serde(default)]
    pub is_edited: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SegmentsReplace {
    pub meeting_id: String,
    /// Refused unless this is still the current version.
    pub version_id: String,
    pub remove: Vec<String>,
    pub insert: Vec<SegmentRow>,
}

fn check_row(r: &SegmentRow, duration_ms: Option<i64>) -> AppResult<()> {
    if r.id.is_empty() || r.id.len() > 64 {
        return Err(AppError::InvalidInput("段落識別碼不正確".into()));
    }
    if r.start_ms < 0 || r.end_ms < r.start_ms || duration_ms.is_some_and(|d| r.start_ms > d) {
        return Err(AppError::InvalidInput("段落時間不正確：開始必須早於結束，且在錄音長度之內".into()));
    }
    let long = |t: &Option<String>| t.as_ref().is_some_and(|t| t.chars().count() > MAX_SEGMENT_CHARS);
    if r.raw_text.chars().count() > MAX_SEGMENT_CHARS || long(&r.normalized_text) || long(&r.edited_text) {
        return Err(AppError::InvalidInput(format!("一個段落最多 {MAX_SEGMENT_CHARS} 字")));
    }
    if r.is_edited != r.edited_text.is_some() {
        return Err(AppError::InvalidInput("段落的修改狀態不一致".into()));
    }
    Ok(())
}

pub fn replace(c: &mut Connection, r: &SegmentsReplace) -> AppResult<()> {
    if r.remove.is_empty() && r.insert.is_empty() {
        return Ok(());
    }
    if r.remove.len() > MAX_ROWS || r.insert.len() > MAX_ROWS {
        return Err(AppError::InvalidInput("一次修改的段落太多".into()));
    }
    let tx = c.transaction()?;
    let current: Option<String> = tx
        .query_row(
            "SELECT id FROM transcript_versions WHERE meeting_id = ?1 AND is_current = 1",
            [&r.meeting_id],
            |row| row.get(0),
        )
        .optional()?;
    if current.as_deref() != Some(r.version_id.as_str()) {
        return Err(AppError::coded("STALE_VERSION", "逐字稿已經換了版本，請重新整理後再修改"));
    }
    let duration_ms: Option<i64> =
        tx.query_row("SELECT duration_ms FROM meetings WHERE id = ?1", [&r.meeting_id], |row| row.get(0))?;
    let speakers: HashSet<String> = {
        let mut s = tx.prepare("SELECT id FROM speakers WHERE meeting_id = ?1")?;
        s.query_map([&r.meeting_id], |row| row.get(0))?.collect::<Result<_, _>>()?
    };
    for row in &r.insert {
        check_row(row, duration_ms)?;
        if row.speaker_id.as_ref().is_some_and(|s| !speakers.contains(s)) {
            return Err(AppError::NotFound("這位講者".into()));
        }
    }

    for id in &r.remove {
        let n = tx.execute("DELETE FROM transcript_segments WHERE id = ?1 AND version_id = ?2", params![id, r.version_id])?;
        if n == 0 {
            return Err(AppError::coded("STALE_VERSION", "要修改的段落已不存在，請重新整理"));
        }
    }
    // Parked at negative seq numbers until the renumbering below.
    let base: i64 = tx.query_row(
        "SELECT COALESCE(MIN(seq), 0) FROM transcript_segments WHERE version_id = ?1",
        [&r.version_id],
        |row| row.get(0),
    )?;
    {
        let mut ins = tx.prepare(
            "INSERT INTO transcript_segments (id, version_id, seq, speaker_id, start_ms, end_ms, raw_text, normalized_text,
               edited_text, avg_logprob, no_speech_prob, is_overlap, flags_json, is_edited)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        )?;
        for (i, row) in r.insert.iter().enumerate() {
            let flags = row.flags.as_ref().filter(|f| !f.is_empty()).map(|f| Value::Object(f.clone()).to_string());
            ins.execute(params![
                row.id,
                r.version_id,
                base.min(0) - 1 - i as i64,
                row.speaker_id,
                row.start_ms,
                row.end_ms,
                row.raw_text,
                row.normalized_text,
                row.edited_text,
                row.avg_logprob,
                row.no_speech_prob,
                row.is_overlap,
                flags,
                row.is_edited,
            ])
            .map_err(|e| match e {
                rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation => {
                    AppError::InvalidInput("段落識別碼重複".into())
                }
                e => e.into(),
            })?;
        }
    }
    renumber(&tx, &r.version_id)?;
    tx.execute(
        "UPDATE meetings SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now'),
           summary_status = CASE WHEN summary_status = 'done' THEN 'stale' ELSE summary_status END
         WHERE id = ?1",
        [&r.meeting_id],
    )?;
    tx.commit()?;
    Ok(())
}

/// seq = 1, 2, … by (start, end, id): the order the front end sorts by too.
fn renumber(tx: &rusqlite::Transaction<'_>, version_id: &str) -> AppResult<()> {
    let ids: Vec<String> = {
        let mut s = tx.prepare(
            "SELECT id FROM transcript_segments WHERE version_id = ?1 ORDER BY start_ms, end_ms, id",
        )?;
        s.query_map([version_id], |row| row.get(0))?.collect::<Result<_, _>>()?
    };
    // Out of the way first: (version_id, seq) is unique at every update.
    let max: i64 = tx.query_row(
        "SELECT COALESCE(MAX(ABS(seq)), 0) FROM transcript_segments WHERE version_id = ?1",
        [version_id],
        |row| row.get(0),
    )?;
    tx.execute("UPDATE transcript_segments SET seq = -(seq + ?2) - 1 WHERE version_id = ?1 AND seq > 0", params![version_id, max])?;
    let mut up = tx.prepare("UPDATE transcript_segments SET seq = ?2, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id = ?1")?;
    for (i, id) in ids.iter().enumerate() {
        up.execute(params![id, i as i64 + 1])?;
    }
    Ok(())
}
