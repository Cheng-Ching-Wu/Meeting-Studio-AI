//! Transcript version history (F-08): list, read, restore.

use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::speakers::copy_version;
use crate::error::{AppError, AppResult};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionSummary {
    pub id: String,
    pub version_no: i64,
    pub source: String,
    pub note: Option<String>,
    pub created_at: String,
    pub is_current: bool,
    pub parent_version_id: Option<String>,
    pub segments: i64,
    pub edited: i64,
}

/// Newest first.
pub fn list(c: &Connection, meeting_id: &str) -> AppResult<Vec<VersionSummary>> {
    let mut s = c.prepare(
        "SELECT v.id, v.version_no, v.source, v.note, v.created_at, v.is_current, v.parent_version_id,
                (SELECT count(*) FROM transcript_segments s WHERE s.version_id = v.id),
                (SELECT count(*) FROM transcript_segments s WHERE s.version_id = v.id AND s.is_edited = 1)
         FROM transcript_versions v WHERE v.meeting_id = ?1 ORDER BY v.version_no DESC",
    )?;
    let rows = s.query_map([meeting_id], |r| {
        Ok(VersionSummary {
            id: r.get(0)?,
            version_no: r.get(1)?,
            source: r.get(2)?,
            note: r.get(3)?,
            created_at: r.get(4)?,
            is_current: r.get::<_, i64>(5)? != 0,
            parent_version_id: r.get(6)?,
            segments: r.get(7)?,
            edited: r.get(8)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Make an older version current again by copying it; the version that was
/// current is kept (nothing is lost). Returns the new current version.
pub fn restore(c: &mut Connection, meeting_id: &str, version_id: &str) -> AppResult<String> {
    let tx = c.transaction()?;
    let (no, current): (i64, i64) = tx
        .query_row(
            "SELECT version_no, is_current FROM transcript_versions WHERE id = ?1 AND meeting_id = ?2",
            params![version_id, meeting_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => AppError::NotFound("逐字稿版本".into()),
            e => e.into(),
        })?;
    if current != 0 {
        return Err(AppError::InvalidInput("這已經是目前的版本".into()));
    }
    let note = format!("還原第 {no} 版前");
    let id = copy_version(&tx, meeting_id, version_id, "manual", Some(&note))?;
    tx.execute(
        "UPDATE meetings SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now'),
           summary_status = CASE WHEN summary_status = 'done' THEN 'stale' ELSE summary_status END
         WHERE id = ?1",
        [meeting_id],
    )?;
    tx.commit()?;
    Ok(id)
}

// -- re-applying the dictionary (F-07) ----------------------------------------

/// What the engine's `normalize` needs for one version: the raw texts (by
/// seq) and whether to convert to Traditional Chinese.
pub struct RawTexts {
    pub version_id: String,
    pub convert: bool,
    /// (seq, segment id, start ms, raw text, normalized text, edited)
    pub segments: Vec<(i64, String, i64, String, Option<String>, bool)>,
}

pub fn raw_texts(c: &Connection, meeting_id: &str) -> AppResult<RawTexts> {
    let (version_id, settings): (String, Option<String>) = c
        .query_row(
            "SELECT id, settings_json FROM transcript_versions WHERE meeting_id = ?1 AND is_current = 1",
            [meeting_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => AppError::NotFound("這場會議的逐字稿".into()),
            e => e.into(),
        })?;
    // Japanese and Korean meetings are not converted (as in the pipeline).
    let settings: Value = settings.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
    let lang = settings
        .pointer("/language/detected")
        .and_then(Value::as_str)
        .or_else(|| settings.pointer("/language/requested").and_then(Value::as_str))
        .unwrap_or("");
    let mut s = c.prepare(
        "SELECT seq, id, start_ms, raw_text, normalized_text, is_edited FROM transcript_segments
         WHERE version_id = ?1 AND raw_text <> '' ORDER BY seq",
    )?;
    let segments = s
        .query_map([&version_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get::<_, i64>(5)? != 0))
        })?
        .collect::<Result<_, _>>()?;
    Ok(RawTexts { version_id, convert: !matches!(lang, "ja" | "ko"), segments })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DictionaryChange {
    pub seq: i64,
    pub segment_id: String,
    pub start_ms: i64,
    pub before: Option<String>,
    pub after: String,
    /// The user edited this segment: their text stays what is shown.
    pub edited: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DictionaryPreview {
    /// Apply only while this is still the current version.
    pub version_id: String,
    pub segments: usize,
    pub changes: Vec<DictionaryChange>,
}

/// Compare the engine's new normalisation with what is stored.
pub fn dictionary_changes(raw: RawTexts, normalized: &[String]) -> DictionaryPreview {
    let changes = raw
        .segments
        .iter()
        .zip(normalized)
        .filter(|((_, _, _, _, before, _), after)| before.as_deref().unwrap_or("") != after.as_str())
        .map(|((seq, id, start, _, before, edited), after)| DictionaryChange {
            seq: *seq,
            segment_id: id.clone(),
            start_ms: *start,
            before: before.clone(),
            after: after.clone(),
            edited: *edited,
        })
        .collect();
    DictionaryPreview { version_id: raw.version_id, segments: raw.segments.len(), changes }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DictionaryApply {
    pub meeting_id: String,
    pub version_id: String,
    /// (seq, new normalized text) of the changes the user kept.
    pub changes: Vec<AppliedText>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppliedText {
    pub seq: i64,
    pub normalized_text: String,
}

/// Write the previewed texts into a new version (source `dictionary`); the
/// version before is kept. Returns the new version's id.
pub fn dictionary_apply(c: &mut Connection, a: &DictionaryApply) -> AppResult<String> {
    if a.changes.is_empty() {
        return Err(AppError::InvalidInput("沒有要套用的修改".into()));
    }
    let tx = c.transaction()?;
    let current: Option<String> = tx
        .query_row(
            "SELECT id FROM transcript_versions WHERE meeting_id = ?1 AND is_current = 1",
            [&a.meeting_id],
            |r| r.get(0),
        )
        .ok();
    if current.as_deref() != Some(a.version_id.as_str()) {
        return Err(AppError::coded("STALE_PREVIEW", "逐字稿在預覽之後有變動，請重新預覽"));
    }
    let id = copy_version(&tx, &a.meeting_id, &a.version_id, "dictionary", Some("套用字典前"))?;
    for ch in &a.changes {
        let text = ch.normalized_text.trim();
        tx.execute(
            "UPDATE transcript_segments SET normalized_text = ?3, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now')
             WHERE version_id = ?1 AND seq = ?2",
            params![id, ch.seq, (!text.is_empty()).then_some(text)],
        )?;
    }
    tx.execute(
        "UPDATE meetings SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now'),
           summary_status = CASE WHEN summary_status = 'done' THEN 'stale' ELSE summary_status END
         WHERE id = ?1",
        [&a.meeting_id],
    )?;
    tx.commit()?;
    Ok(id)
}
