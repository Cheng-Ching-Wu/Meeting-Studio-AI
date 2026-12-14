//! Transcript version history (F-08): list, read, restore.

use rusqlite::{Connection, params};
use serde::Serialize;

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
