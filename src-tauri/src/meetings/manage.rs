//! Meeting housekeeping from the history page (F-10): editing details,
//! favourites and archiving, duplicating, and deleting with its files.
//!
//! A duplicate shares the original's audio files: its `audio_files` rows
//! point at the same paths. Deleting a meeting therefore removes only the
//! files no other meeting still refers to. Files that cannot be removed
//! (locked by a player, antivirus) go to `pending_file_deletions` and are
//! retried at startup.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::Path;

use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use serde::{Deserialize, Serialize};

use super::{MAX_TAGS, MAX_TITLE_CHARS, check_date, link_tags};
use crate::db::{self, Db};
use crate::error::{AppError, AppResult};
use crate::paths::AppPaths;

const MAX_NOTES_CHARS: usize = 20_000;
/// One batch at most: the history page shows up to 500 meetings.
const MAX_BATCH: usize = 500;
/// The waveform cache written next to a recognition input (see view::peaks).
const PEAKS_FILE: &str = "peaks.json";

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeetingUpdate {
    pub title: String,
    pub meeting_date: String,
    pub tags: Vec<String>,
    pub notes: Option<String>,
}

fn check_ids(ids: &[String]) -> AppResult<()> {
    if ids.is_empty() {
        return Err(AppError::InvalidInput("沒有選取會議".into()));
    }
    if ids.len() > MAX_BATCH {
        return Err(AppError::InvalidInput(format!("一次最多處理 {MAX_BATCH} 場會議")));
    }
    Ok(())
}

fn placeholders(n: usize) -> String {
    vec!["?"; n].join(", ")
}

fn id_values(ids: &[String]) -> Vec<Value> {
    ids.iter().cloned().map(Value::Text).collect()
}

fn require(c: &Connection, id: &str) -> AppResult<()> {
    let found: Option<i64> = c.query_row("SELECT 1 FROM meetings WHERE id = ?1", [id], |r| r.get(0)).optional()?;
    found.map(|_| ()).ok_or_else(|| AppError::NotFound("會議".into()))
}

fn drop_unused_tags(c: &Connection) -> AppResult<()> {
    c.execute("DELETE FROM tags WHERE id NOT IN (SELECT tag_id FROM meeting_tags)", [])?;
    Ok(())
}

fn clean_text(raw: &str, max: usize, keep_newlines: bool) -> String {
    raw.chars().filter(|c| !c.is_control() || (keep_newlines && matches!(c, '\n' | '\t'))).take(max).collect()
}

/// Title, date, tags and notes, replaced as a whole.
pub fn update(c: &mut Connection, id: &str, u: &MeetingUpdate) -> AppResult<()> {
    let title = clean_text(u.title.trim(), MAX_TITLE_CHARS, false);
    if title.trim().is_empty() {
        return Err(AppError::InvalidInput("會議名稱不能空白".into()));
    }
    if u.meeting_date.trim().is_empty() {
        return Err(AppError::InvalidInput("請填寫會議日期".into()));
    }
    let date = check_date(Some(&u.meeting_date))?;
    if u.tags.len() > MAX_TAGS {
        return Err(AppError::InvalidInput(format!("標籤最多 {MAX_TAGS} 個")));
    }
    if u.notes.as_deref().is_some_and(|n| n.chars().count() > MAX_NOTES_CHARS) {
        return Err(AppError::InvalidInput(format!("備註最多 {MAX_NOTES_CHARS} 字")));
    }
    let notes = u.notes.as_deref().map(|n| clean_text(n, MAX_NOTES_CHARS, true)).filter(|n| !n.trim().is_empty());
    let tx = c.transaction()?;
    require(&tx, id)?;
    tx.execute(
        "UPDATE meetings SET title = ?2, meeting_date = ?3, notes = ?4,
           updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?1",
        params![id, title, date, notes],
    )?;
    tx.execute("DELETE FROM meeting_tags WHERE meeting_id = ?1", [id])?;
    let tags: Vec<String> = u.tags.iter().map(|t| clean_text(t, 50, false)).collect();
    link_tags(&tx, id, &tags)?;
    drop_unused_tags(&tx)?;
    tx.commit()?;
    Ok(())
}

/// Favourite and / or archive flags for several meetings at once.
pub fn set_flags(c: &Connection, ids: &[String], favorite: Option<bool>, archived: Option<bool>) -> AppResult<usize> {
    check_ids(ids)?;
    let mut sets = Vec::new();
    let mut args = Vec::new();
    if let Some(f) = favorite {
        sets.push("is_favorite = ?");
        args.push(Value::Integer(f.into()));
    }
    if let Some(a) = archived {
        sets.push("is_archived = ?");
        args.push(Value::Integer(a.into()));
    }
    if sets.is_empty() {
        return Ok(0);
    }
    args.extend(id_values(ids));
    let sql = format!(
        "UPDATE meetings SET {}, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id IN ({})",
        sets.join(", "),
        placeholders(ids.len())
    );
    Ok(c.execute(&sql, params_from_iter(args))?)
}

/// Adds tags to several meetings, keeping the ones they have.
pub fn add_tags(c: &mut Connection, ids: &[String], tags: &[String]) -> AppResult<()> {
    check_ids(ids)?;
    if tags.len() > MAX_TAGS {
        return Err(AppError::InvalidInput(format!("標籤最多 {MAX_TAGS} 個")));
    }
    let tags: Vec<String> = tags.iter().map(|t| clean_text(t, 50, false)).collect();
    let tx = c.transaction()?;
    for id in ids {
        require(&tx, id)?;
        link_tags(&tx, id, &tags)?;
        let n: i64 = tx.query_row("SELECT COUNT(*) FROM meeting_tags WHERE meeting_id = ?1", [id], |r| r.get(0))?;
        if n as usize > MAX_TAGS {
            return Err(AppError::InvalidInput(format!("每場會議的標籤最多 {MAX_TAGS} 個")));
        }
    }
    tx.commit()?;
    Ok(())
}

fn active_job_titles(c: &Connection, ids: &[String]) -> AppResult<Vec<String>> {
    let sql = format!(
        "SELECT DISTINCT m.title FROM processing_jobs j JOIN meetings m ON m.id = j.meeting_id
         WHERE j.status IN ('queued','running','paused') AND j.meeting_id IN ({}) ORDER BY m.title",
        placeholders(ids.len())
    );
    let mut s = c.prepare(&sql)?;
    let rows = s.query_map(params_from_iter(id_values(ids)), |r| r.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn busy(titles: &[String]) -> AppError {
    AppError::coded("MEETING_BUSY", format!("「{}」還有作業在排隊或執行中，請先等它完成或取消", titles.join("」、「")))
}

/// Every row whose id must be remapped in a copy, old → new.
type IdMap = HashMap<String, String>;

fn map_ids(c: &Connection, sql: &str, id: &str, map: &mut IdMap) -> AppResult<()> {
    let mut s = c.prepare(sql)?;
    for old in s.query_map([id], |r| r.get::<_, String>(0))? {
        map.insert(old?, db::new_id());
    }
    Ok(())
}

/// Ids are UUIDs, so replacing them as text cannot hit anything else.
/// Longer ids go first all the same, so no id is cut by one it starts with.
fn remap_text(text: &str, map: &IdMap) -> String {
    let mut pairs: Vec<(&String, &String)> = map.iter().collect();
    pairs.sort_by_key(|(old, _)| std::cmp::Reverse(old.len()));
    pairs.into_iter().fold(text.to_string(), |t, (old, new)| if t.contains(old.as_str()) { t.replace(old.as_str(), new) } else { t })
}

fn mapped(map: &IdMap, old: Option<String>) -> Option<String> {
    old.and_then(|o| map.get(&o).cloned())
}

/// A copy of a meeting with its transcript versions, speakers and
/// summaries. Audio files are shared, not copied. Returns the new id.
pub fn duplicate(c: &mut Connection, id: &str) -> AppResult<String> {
    let busy_titles = active_job_titles(c, &[id.to_string()])?;
    if !busy_titles.is_empty() {
        return Err(busy(&busy_titles));
    }
    let tx = c.transaction()?;
    require(&tx, id)?;
    let new_id = db::new_id();
    let title: String = tx.query_row("SELECT title FROM meetings WHERE id = ?1", [id], |r| r.get(0))?;
    let copy_title: String = format!("{title}（副本）").chars().take(MAX_TITLE_CHARS).collect();
    tx.execute(
        "INSERT INTO meetings(id, title, meeting_date, duration_ms, language, category_id, transcript_status,
           summary_status, last_tab, notes, audio_layout)
         SELECT ?2, ?3, meeting_date, duration_ms, language, category_id, transcript_status,
           summary_status, last_tab, notes, audio_layout FROM meetings WHERE id = ?1",
        params![id, new_id, copy_title],
    )?;
    tx.execute("INSERT INTO meeting_tags(meeting_id, tag_id) SELECT ?2, tag_id FROM meeting_tags WHERE meeting_id = ?1", [id, &new_id])?;

    let mut map = IdMap::new();
    map.insert(id.to_string(), new_id.clone());
    map_ids(&tx, "SELECT id FROM speakers WHERE meeting_id = ?1", id, &mut map)?;
    map_ids(&tx, "SELECT id FROM transcript_versions WHERE meeting_id = ?1", id, &mut map)?;
    map_ids(
        &tx,
        "SELECT s.id FROM transcript_segments s JOIN transcript_versions v ON v.id = s.version_id WHERE v.meeting_id = ?1",
        id,
        &mut map,
    )?;
    map_ids(&tx, "SELECT id FROM summaries WHERE meeting_id = ?1", id, &mut map)?;

    {
        let audio: Vec<String> =
            tx.prepare("SELECT id FROM audio_files WHERE meeting_id = ?1")?.query_map([id], |r| r.get(0))?.collect::<Result<_, _>>()?;
        let mut write = tx.prepare(
            "INSERT INTO audio_files(id, meeting_id, kind, path, original_filename, sha256, container, codec, sample_rate,
               channels, duration_ms, header_duration_ms, size_bytes, peaks_path, created_at, part_index, offset_ms)
             SELECT ?2, ?3, kind, path, original_filename, sha256, container, codec, sample_rate,
               channels, duration_ms, header_duration_ms, size_bytes, peaks_path, created_at, part_index, offset_ms
             FROM audio_files WHERE id = ?1",
        )?;
        for old in audio {
            write.execute(params![old, db::new_id(), new_id])?;
        }
    }

    {
        let mut read = tx.prepare(
            "SELECT id, label, display_name, color_index, diarization_label, created_at FROM speakers WHERE meeting_id = ?1",
        )?;
        #[allow(clippy::type_complexity)]
        let rows: Vec<(String, String, Option<String>, i64, Option<String>, String)> = read
            .query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?
            .collect::<Result<_, _>>()?;
        let mut write = tx.prepare(
            "INSERT INTO speakers(id, meeting_id, label, display_name, color_index, diarization_label, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )?;
        for (old, label, name, color, diar, created) in rows {
            write.execute(params![map[&old], new_id, label, name, color, diar, created])?;
        }
    }

    {
        // Parents first, so parent_version_id can be set as rows go in.
        let mut read = tx.prepare(
            "SELECT id, version_no, source, parent_version_id, model_id, settings_json, is_current, note, created_at
             FROM transcript_versions WHERE meeting_id = ?1 ORDER BY version_no",
        )?;
        #[allow(clippy::type_complexity)]
        let rows: Vec<(String, i64, String, Option<String>, Option<String>, Option<String>, bool, Option<String>, String)> = read
            .query_map([id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?))
            })?
            .collect::<Result<_, _>>()?;
        let mut write = tx.prepare(
            "INSERT INTO transcript_versions(id, meeting_id, version_no, source, parent_version_id, model_id,
               settings_json, is_current, note, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        )?;
        for (old, no, source, parent, model, settings, current, note, created) in rows {
            write.execute(params![map[&old], new_id, no, source, mapped(&map, parent), model, settings, current, note, created])?;
        }
    }

    {
        let mut read = tx.prepare(
            "SELECT s.id, s.version_id, s.seq, s.speaker_id, s.start_ms, s.end_ms, s.raw_text, s.normalized_text,
               s.edited_text, s.avg_logprob, s.no_speech_prob, s.is_overlap, s.flags_json, s.is_edited, s.created_at, s.updated_at
             FROM transcript_segments s JOIN transcript_versions v ON v.id = s.version_id WHERE v.meeting_id = ?1",
        )?;
        let mut write = tx.prepare(
            "INSERT INTO transcript_segments(id, version_id, seq, speaker_id, start_ms, end_ms, raw_text, normalized_text,
               edited_text, avg_logprob, no_speech_prob, is_overlap, flags_json, is_edited, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        )?;
        let mut rows = read.query([id])?;
        while let Some(r) = rows.next()? {
            let old: String = r.get(0)?;
            let version: String = r.get(1)?;
            write.execute(params![
                map[&old],
                map[&version],
                r.get::<_, i64>(2)?,
                mapped(&map, r.get(3)?),
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, Option<String>>(7)?,
                r.get::<_, Option<String>>(8)?,
                r.get::<_, Option<f64>>(9)?,
                r.get::<_, Option<f64>>(10)?,
                r.get::<_, bool>(11)?,
                r.get::<_, Option<String>>(12)?,
                r.get::<_, bool>(13)?,
                r.get::<_, String>(14)?,
                r.get::<_, String>(15)?,
            ])?;
        }
    }

    {
        let mut read = tx.prepare(
            "SELECT id, version_no, transcript_version_id, template_id, template_snapshot_json, model_name, model_digest,
               detail_level, content_json, content_text, is_edited, is_stale, is_current, generation_json, created_at, updated_at
             FROM summaries WHERE meeting_id = ?1",
        )?;
        let mut write = tx.prepare(
            "INSERT INTO summaries(id, meeting_id, version_no, transcript_version_id, template_id, template_snapshot_json,
               model_name, model_digest, detail_level, content_json, content_text, is_edited, is_stale, is_current,
               generation_json, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
        )?;
        let mut rows = read.query([id])?;
        while let Some(r) = rows.next()? {
            let old: String = r.get(0)?;
            let content: String = r.get(8)?;
            let generation: Option<String> = r.get(13)?;
            write.execute(params![
                map[&old],
                new_id,
                r.get::<_, i64>(1)?,
                mapped(&map, r.get(2)?),
                r.get::<_, Option<String>>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, Option<String>>(7)?,
                remap_text(&content, &map),
                r.get::<_, String>(9)?,
                r.get::<_, bool>(10)?,
                r.get::<_, bool>(11)?,
                r.get::<_, bool>(12)?,
                generation.map(|g| remap_text(&g, &map)),
                r.get::<_, String>(14)?,
                r.get::<_, String>(15)?,
            ])?;
        }
        let mut read = tx.prepare(
            "SELECT ss.summary_id, ss.section_key, ss.item_index, ss.segment_id
             FROM summary_sources ss JOIN summaries su ON su.id = ss.summary_id WHERE su.meeting_id = ?1",
        )?;
        let sources: Vec<(String, String, i64, String)> =
            read.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<Result<_, _>>()?;
        let mut write =
            tx.prepare("INSERT INTO summary_sources(summary_id, section_key, item_index, segment_id) VALUES (?1, ?2, ?3, ?4)")?;
        for (summary, key, index, segment) in sources {
            // A source in another meeting's segment cannot happen; skip rather than fail.
            if let (Some(s), Some(g)) = (map.get(&summary), map.get(&segment)) {
                write.execute(params![s, key, index, g])?;
            }
        }
    }
    tx.commit()?;
    tracing::info!(from = %id, to = %new_id, "meeting duplicated");
    Ok(new_id)
}

// -- deleting ----------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PlannedFile {
    /// Relative to the data folder, with forward slashes.
    pub path: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeletePlan {
    pub meeting_count: usize,
    pub titles: Vec<String>,
    pub files: Vec<PlannedFile>,
    pub total_bytes: u64,
    /// Files kept because another meeting (a duplicate) still uses them.
    pub shared_kept: usize,
    /// Meetings with a queued or running job: they cannot be deleted yet.
    pub busy: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteReport {
    pub deleted: usize,
    pub files_removed: usize,
    /// Files that could not be removed now; retried at the next start.
    pub files_pending: usize,
}

fn rel_key(paths: &AppPaths, abs: &Path) -> Option<String> {
    let rel = abs.strip_prefix(&paths.data_dir).ok()?;
    Some(rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/"))
}

fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => walk(&p, out),
            Ok(_) => out.push(p),
            Err(_) => {}
        }
    }
}

/// The files a set of meetings uses, as data-relative keys: their audio
/// rows (path and waveform cache) and the waveform cache written next to a
/// recognition input.
fn referenced(c: &Connection, ids_sql: &str, ids: &[String]) -> AppResult<BTreeSet<String>> {
    let sql = format!("SELECT kind, path, peaks_path FROM audio_files WHERE meeting_id {ids_sql}");
    let mut s = c.prepare(&sql)?;
    let rows = s.query_map(params_from_iter(id_values(ids)), |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?))
    })?;
    let mut out = BTreeSet::new();
    for row in rows {
        let (kind, path, peaks) = row?;
        if let Some((dir, _)) = path.rsplit_once('/').filter(|_| kind == "asr_input") {
            out.insert(format!("{dir}/{PEAKS_FILE}"));
        }
        out.insert(path);
        out.extend(peaks);
    }
    Ok(out)
}

fn plan(paths: &AppPaths, c: &Connection, ids: &[String]) -> AppResult<DeletePlan> {
    check_ids(ids)?;
    let mut ids = ids.to_vec();
    ids.sort();
    ids.dedup();
    let list = placeholders(ids.len());
    let mut s = c.prepare(&format!("SELECT id, title FROM meetings WHERE id IN ({list}) ORDER BY meeting_date DESC"))?;
    let found: Vec<(String, String)> =
        s.query_map(params_from_iter(id_values(&ids)), |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
    if found.len() != ids.len() {
        return Err(AppError::NotFound("會議".into()));
    }

    let mut candidates = referenced(c, &format!("IN ({list})"), &ids)?;
    for id in &ids {
        let mut files = Vec::new();
        walk(&super::meeting_dir(paths, id), &mut files);
        candidates.extend(files.iter().filter_map(|f| rel_key(paths, f)));
    }
    let keep = referenced(c, &format!("NOT IN ({list})"), &ids)?;
    let mut files = Vec::new();
    let mut shared_kept = 0;
    for key in candidates {
        if keep.contains(&key) {
            shared_kept += 1;
            continue;
        }
        let Ok(abs) = paths.resolve_stored(&key) else { continue };
        if let Ok(meta) = fs::metadata(&abs) {
            files.push(PlannedFile { path: key, size_bytes: meta.len() });
        }
    }
    Ok(DeletePlan {
        meeting_count: found.len(),
        titles: found.into_iter().map(|(_, t)| t).collect(),
        total_bytes: files.iter().map(|f| f.size_bytes).sum(),
        files,
        shared_kept,
        busy: active_job_titles(c, &ids)?,
    })
}

/// What deleting these meetings would remove, for the confirmation dialog.
pub fn delete_plan(paths: &AppPaths, c: &Connection, ids: &[String]) -> AppResult<DeletePlan> {
    plan(paths, c, ids)
}

/// Removes empty folders from `dir` up to (not including) the meetings folder.
fn prune_dirs(paths: &AppPaths, dir: &Path) {
    let mut d = Some(dir);
    while let Some(cur) = d {
        if !cur.starts_with(&paths.meetings_dir) || cur == paths.meetings_dir || fs::remove_dir(cur).is_err() {
            break;
        }
        d = cur.parent();
    }
}

/// Removes `dir` and the folders under it that hold no files.
fn remove_empty_dirs(dir: &Path) {
    if let Ok(entries) = fs::read_dir(dir) {
        for e in entries.flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                remove_empty_dirs(&e.path());
            }
        }
    }
    let _ = fs::remove_dir(dir);
}

fn remove_files(paths: &AppPaths, keys: &[String]) -> (Vec<String>, Vec<String>) {
    let (mut removed, mut failed) = (Vec::new(), Vec::new());
    for key in keys {
        let Ok(abs) = paths.resolve_stored(key) else { continue };
        match fs::remove_file(&abs) {
            Ok(()) => removed.push(key.clone()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => removed.push(key.clone()),
            Err(_) => {
                failed.push(key.clone());
                continue;
            }
        }
        if let Some(parent) = abs.parent() {
            prune_dirs(paths, parent);
        }
    }
    (removed, failed)
}

/// Deletes the meetings (rows first, in one transaction), then their files.
pub fn delete(paths: &AppPaths, db: &Db, ids: &[String]) -> AppResult<DeleteReport> {
    let (plan, deleted) = db.with(|c| {
        let plan = plan(paths, c, ids)?;
        if !plan.busy.is_empty() {
            return Err(busy(&plan.busy));
        }
        let tx = c.transaction()?;
        let n = tx.execute(&format!("DELETE FROM meetings WHERE id IN ({})", placeholders(ids.len())), params_from_iter(id_values(ids)))?;
        drop_unused_tags(&tx)?;
        tx.commit()?;
        Ok((plan, n))
    })?;
    let keys: Vec<String> = plan.files.iter().map(|f| f.path.clone()).collect();
    let (removed, failed) = remove_files(paths, &keys);
    for id in ids {
        remove_empty_dirs(&super::meeting_dir(paths, id));
    }
    if !failed.is_empty() {
        db.with(|c| {
            let mut s = c.prepare("INSERT OR IGNORE INTO pending_file_deletions(path, reason) VALUES (?1, 'meeting deleted')")?;
            for key in &failed {
                s.execute([key])?;
            }
            Ok(())
        })?;
    }
    tracing::info!(meetings = deleted, removed = removed.len(), pending = failed.len(), "meetings deleted");
    Ok(DeleteReport { deleted, files_removed: removed.len(), files_pending: failed.len() })
}

/// Retries files left behind by earlier deletions. Runs at startup; a file
/// some meeting has started using again in the meantime is kept.
pub fn retry_pending_deletions(paths: &AppPaths, db: &Db) -> AppResult<usize> {
    let keys: Vec<String> = db.with(|c| {
        let mut s = c.prepare("SELECT path FROM pending_file_deletions")?;
        let rows = s.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    })?;
    if keys.is_empty() {
        return Ok(0);
    }
    let in_use = db.with(|c| referenced(c, "IS NOT NULL", &[]))?;
    let (keep, gone): (Vec<String>, Vec<String>) = keys.into_iter().partition(|k| in_use.contains(k));
    let (removed, _failed) = remove_files(paths, &gone);
    db.with(|c| {
        let mut s = c.prepare("DELETE FROM pending_file_deletions WHERE path = ?1")?;
        for key in removed.iter().chain(&keep) {
            s.execute([key])?;
        }
        Ok(())
    })?;
    Ok(removed.len())
}

#[cfg(test)]
mod tests;
