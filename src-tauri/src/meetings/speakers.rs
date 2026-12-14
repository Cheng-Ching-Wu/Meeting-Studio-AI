//! Speaker management in the workspace (F-06) and version snapshots (F-08).
//!
//! Speaker rows belong to the meeting and are shared by the versions that
//! use them, so a name given to a speaker shows in every version where that
//! speaker appears. Merging rewrites segments, so it first freezes the
//! current version as history (see `snapshot`).

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Deserialize;

use super::store::speaker_label;
use super::view::SpeakerView;
use crate::db;
use crate::error::{AppError, AppResult};

const MAX_NAME_CHARS: usize = 50;
pub const SPEAKER_COLORS: i64 = 8;
const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%fZ','now')";

fn not_found(what: &str) -> impl Fn(rusqlite::Error) -> AppError + '_ {
    move |e| match e {
        rusqlite::Error::QueryReturnedNoRows => AppError::NotFound(what.into()),
        e => e.into(),
    }
}

fn touch(tx: &Transaction<'_>, meeting_id: &str) -> AppResult<()> {
    // Changing the speaker assignment changes the transcript used by a summary.
    tx.execute(
        &format!(
            "UPDATE meetings SET updated_at = {NOW},
               summary_status = CASE WHEN summary_status = 'done' THEN 'stale' ELSE summary_status END
             WHERE id = ?1"
        ),
        [meeting_id],
    )?;
    Ok(())
}

pub(crate) fn display_name(label: &str, name: Option<&str>) -> String {
    name.map(str::trim).filter(|text| !text.is_empty())
        .map_or_else(|| format!("講者 {label}"), str::to_owned)
}

fn current_version(c: &Connection, meeting_id: &str) -> AppResult<String> {
    c.query_row(
        "SELECT id FROM transcript_versions WHERE meeting_id = ?1 AND is_current = 1",
        [meeting_id],
        |r| r.get(0),
    )
    .map_err(not_found("目前的逐字稿版本"))
}

fn speaker_meeting(c: &Connection, speaker_id: &str) -> AppResult<String> {
    c.query_row("SELECT meeting_id FROM speakers WHERE id = ?1", [speaker_id], |r| r.get(0))
        .map_err(not_found("講者"))
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeakerUpdate {
    pub speaker_id: String,
    /// Empty or null goes back to 「講者 A」.
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub color_index: Option<i64>,
}

pub fn update(c: &mut Connection, u: &SpeakerUpdate) -> AppResult<()> {
    let name = u.display_name.as_deref().map(str::trim).map(|n| {
        n.chars().filter(|c| !c.is_control()).take(MAX_NAME_CHARS).collect::<String>()
    }).filter(|n| !n.is_empty());
    if let Some(i) = u.color_index {
        if !(0..SPEAKER_COLORS).contains(&i) {
            return Err(AppError::InvalidInput("講者顏色不正確".into()));
        }
    }
    let tx = c.transaction()?;
    let (meeting_id, label, previous_name): (String, String, Option<String>) = tx.query_row(
        "SELECT meeting_id, label, display_name FROM speakers WHERE id = ?1",
        [&u.speaker_id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).map_err(not_found("講者"))?;
    if display_name(&label, previous_name.as_deref()) != display_name(&label, name.as_deref()) {
        crate::summaries::snapshot_legacy_speaker_names(&tx, &meeting_id, &u.speaker_id)?;
    }
    tx.execute(
        &format!(
            "UPDATE speakers SET display_name = ?2, color_index = COALESCE(?3, color_index), updated_at = {NOW}
             WHERE id = ?1"
        ),
        params![u.speaker_id, name, u.color_index],
    )?;
    tx.execute(&format!("UPDATE meetings SET updated_at = {NOW} WHERE id = ?1"), [&meeting_id])?;
    tx.commit()?;
    Ok(())
}

/// A new speaker for segments diarization got wrong or missed.
pub fn add(c: &mut Connection, meeting_id: &str, display_name: Option<&str>) -> AppResult<SpeakerView> {
    let tx = c.transaction()?;
    let exists: Option<String> =
        tx.query_row("SELECT id FROM meetings WHERE id = ?1", [meeting_id], |r| r.get(0)).optional()?;
    if exists.is_none() {
        return Err(AppError::NotFound("會議".into()));
    }
    // Next free label: labels are never reused, even after a merge.
    let count: i64 = tx.query_row("SELECT count(*) FROM speakers WHERE meeting_id = ?1", [meeting_id], |r| r.get(0))?;
    let mut n = count as usize;
    let label = loop {
        let l = speaker_label(n);
        let taken: Option<String> = tx
            .query_row("SELECT id FROM speakers WHERE meeting_id = ?1 AND label = ?2", params![meeting_id, l], |r| r.get(0))
            .optional()?;
        if taken.is_none() {
            break l;
        }
        n += 1;
    };
    let name = display_name.map(str::trim).filter(|n| !n.is_empty()).map(|n| n.chars().take(MAX_NAME_CHARS).collect::<String>());
    let view = SpeakerView { id: db::new_id(), label, display_name: name, color_index: n as i64 % SPEAKER_COLORS };
    tx.execute(
        "INSERT INTO speakers (id, meeting_id, label, display_name, color_index) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![view.id, meeting_id, view.label, view.display_name, view.color_index],
    )?;
    tx.commit()?;
    Ok(view)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SegmentSpeaker {
    pub segment_id: String,
    /// None: no speaker.
    pub speaker_id: Option<String>,
}

/// Reassign one segment of the current version.
pub fn set_segment_speaker(c: &mut Connection, s: &SegmentSpeaker) -> AppResult<()> {
    let tx = c.transaction()?;
    let (meeting_id, current): (String, i64) = tx
        .query_row(
            "SELECT v.meeting_id, v.is_current FROM transcript_segments s
             JOIN transcript_versions v ON v.id = s.version_id WHERE s.id = ?1",
            [&s.segment_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(not_found("逐字稿段落"))?;
    if current == 0 {
        return Err(AppError::InvalidInput("只能編輯目前版本的逐字稿".into()));
    }
    if let Some(sp) = &s.speaker_id {
        if speaker_meeting(&tx, sp)? != meeting_id {
            return Err(AppError::InvalidInput("講者不屬於這場會議".into()));
        }
    }
    tx.execute(
        &format!("UPDATE transcript_segments SET speaker_id = ?2, updated_at = {NOW} WHERE id = ?1"),
        params![s.segment_id, s.speaker_id],
    )?;
    touch(&tx, &meeting_id)?;
    tx.commit()?;
    Ok(())
}

/// Freeze the current version as history: copy it, edits included, into a
/// new version that becomes current and takes further edits. `note`
/// describes the frozen version (「合併講者前」). Returns the new version's id.
pub fn snapshot(tx: &Transaction<'_>, meeting_id: &str, source: &str, note: Option<&str>) -> AppResult<String> {
    let current = current_version(tx, meeting_id)?;
    copy_version(tx, meeting_id, &current, source, note)
}

/// Copy version `from` of a meeting into a new current version. The version
/// that was current is kept as it is, with `note` (if given) describing it.
pub fn copy_version(
    tx: &Transaction<'_>,
    meeting_id: &str,
    from: &str,
    source: &str,
    note: Option<&str>,
) -> AppResult<String> {
    let current = current_version(tx, meeting_id)?;
    let (version_no, model_id, settings): (i64, Option<String>, Option<String>) = tx
        .query_row(
            "SELECT (SELECT MAX(version_no) FROM transcript_versions WHERE meeting_id = ?1) + 1, model_id, settings_json
             FROM transcript_versions WHERE id = ?2 AND meeting_id = ?1",
            params![meeting_id, from],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(not_found("逐字稿版本"))?;
    let id = db::new_id();
    tx.execute(
        "UPDATE transcript_versions SET is_current = 0, note = COALESCE(?2, note) WHERE id = ?1",
        params![current, note],
    )?;
    tx.execute(
        "INSERT INTO transcript_versions (id, meeting_id, version_no, source, parent_version_id, model_id, settings_json, is_current)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1)",
        params![id, meeting_id, version_no, source, from, model_id, settings],
    )?;
    // New segment ids: rows belong to one version.
    let mut s = tx.prepare("SELECT id FROM transcript_segments WHERE version_id = ?1")?;
    let old: Vec<String> = s.query_map([from], |r| r.get(0))?.collect::<Result<_, _>>()?;
    for seg in old {
        tx.execute(
            "INSERT INTO transcript_segments (id, version_id, seq, speaker_id, start_ms, end_ms, raw_text, normalized_text,
               edited_text, avg_logprob, no_speech_prob, is_overlap, flags_json, is_edited)
             SELECT ?1, ?2, seq, speaker_id, start_ms, end_ms, raw_text, normalized_text,
               edited_text, avg_logprob, no_speech_prob, is_overlap, flags_json, is_edited
             FROM transcript_segments WHERE id = ?3",
            params![db::new_id(), id, seg],
        )?;
    }
    Ok(id)
}

/// Save the current state as a version the user can go back to.
pub fn create_version(c: &mut Connection, meeting_id: &str, note: Option<&str>) -> AppResult<String> {
    let note = note.map(str::trim).filter(|n| !n.is_empty()).map(|n| n.chars().take(200).collect::<String>());
    let tx = c.transaction()?;
    let id = snapshot(&tx, meeting_id, "manual", note.as_deref())?;
    tx.commit()?;
    Ok(id)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeakerMerge {
    pub meeting_id: String,
    /// Speakers whose segments move to `into`.
    pub from: Vec<String>,
    pub into: String,
}

/// Merge speakers diarization split apart. The version before the merge is
/// kept as history. Returns the new current version's id.
pub fn merge(c: &mut Connection, m: &SpeakerMerge) -> AppResult<String> {
    let from: Vec<&String> = m.from.iter().filter(|f| **f != m.into).collect();
    if from.is_empty() {
        return Err(AppError::InvalidInput("請選擇要合併的講者".into()));
    }
    let tx = c.transaction()?;
    for id in from.iter().copied().chain(std::iter::once(&m.into)) {
        if speaker_meeting(&tx, id)? != m.meeting_id {
            return Err(AppError::InvalidInput("講者不屬於這場會議".into()));
        }
    }
    let version = snapshot(&tx, &m.meeting_id, "manual", Some("合併講者前"))?;
    for f in &from {
        tx.execute(
            &format!("UPDATE transcript_segments SET speaker_id = ?3, updated_at = {NOW} WHERE version_id = ?1 AND speaker_id = ?2"),
            params![version, f, m.into],
        )?;
    }
    touch(&tx, &m.meeting_id)?;
    tx.commit()?;
    Ok(version)
}

/// Remove a speaker no segment uses, in any version (versions share
/// speakers, and kept versions must not change).
pub fn remove(c: &Connection, speaker_id: &str) -> AppResult<()> {
    let used: i64 = c.query_row(
        "SELECT count(*) FROM transcript_segments WHERE speaker_id = ?1",
        [speaker_id],
        |r| r.get(0),
    )?;
    if used > 0 {
        return Err(AppError::InvalidInput("這位講者還有段落，請先把段落改給其他講者，或把講者合併".into()));
    }
    if c.execute("DELETE FROM speakers WHERE id = ?1", [speaker_id])? == 0 {
        return Err(AppError::NotFound("這位講者".into()));
    }
    Ok(())
}
