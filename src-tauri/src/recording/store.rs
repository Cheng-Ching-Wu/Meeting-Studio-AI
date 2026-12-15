//! Database records of recording sessions and their chunks, the startup
//! scan for sessions cut short by a crash, and recover / discard.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use super::capture::DeviceInfo;
use super::wav;
use super::writer::{ChunkEvent, Track};
use crate::db::Db;
use crate::error::{AppError, AppResult};
use crate::paths::AppPaths;

const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%fZ','now')";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Recording,
    Paused,
    Finalizing,
    Done,
    Interrupted,
    Discarded,
    Failed,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Recording => "recording",
            Status::Paused => "paused",
            Status::Finalizing => "finalizing",
            Status::Done => "done",
            Status::Interrupted => "interrupted",
            Status::Discarded => "discarded",
            Status::Failed => "failed",
        }
    }

    fn is_terminal(self) -> bool {
        matches!(self, Status::Done | Status::Discarded | Status::Failed)
    }
}

/// `meetings/<meeting_id>/recording`, relative to the data dir.
pub fn recording_dir_rel(meeting_id: &str) -> String {
    format!("meetings/{meeting_id}/recording")
}

pub fn recording_dir(paths: &AppPaths, meeting_id: &str) -> PathBuf {
    paths.meetings_dir.join(meeting_id).join("recording")
}

fn device_json(d: Option<&DeviceInfo>) -> Option<String> {
    d.map(|d| serde_json::json!({ "id": d.id, "name": d.name }).to_string())
}

pub fn create(c: &Connection, id: &str, meeting_id: &str, mic: Option<&DeviceInfo>, system: Option<&DeviceInfo>) -> AppResult<()> {
    c.execute(
        "INSERT INTO recording_sessions (id, meeting_id, status, mic_device, system_device) VALUES (?1, ?2, 'recording', ?3, ?4)",
        params![id, meeting_id, device_json(mic), device_json(system)],
    )?;
    Ok(())
}

pub fn set_devices(c: &Connection, id: &str, mic: Option<&DeviceInfo>, system: Option<&DeviceInfo>) -> AppResult<()> {
    c.execute(
        "UPDATE recording_sessions SET mic_device = ?2, system_device = ?3 WHERE id = ?1",
        params![id, device_json(mic), device_json(system)],
    )?;
    Ok(())
}

/// Record a chunk being opened (`frames` None) or closed.
pub fn record_chunk(c: &Connection, session_id: &str, meeting_id: &str, ev: &ChunkEvent) -> AppResult<()> {
    c.execute(
        "INSERT INTO recording_chunks (session_id, track, seq, path, sample_rate, channels, start_frame, frames)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT (session_id, track, seq) DO UPDATE SET frames = excluded.frames",
        params![
            session_id,
            ev.track.as_str(),
            ev.seq,
            format!("{}/{}", recording_dir_rel(meeting_id), ev.file),
            ev.sample_rate,
            ev.channels,
            ev.start_frame as i64,
            ev.frames.map(|f| f as i64),
        ],
    )?;
    Ok(())
}

pub fn set_progress(c: &Connection, id: &str, recorded_ms: u64, status: Status) -> AppResult<()> {
    c.execute(
        &format!("UPDATE recording_sessions SET recorded_ms = ?2, status = ?3, updated_at = {NOW} WHERE id = ?1"),
        params![id, recorded_ms as i64, status.as_str()],
    )?;
    Ok(())
}

pub fn set_status(c: &Connection, id: &str, status: Status, error: Option<(&str, &str)>) -> AppResult<()> {
    let n = c.execute(
        &format!(
            "UPDATE recording_sessions SET status = ?2, error_code = ?3, error_message = ?4,
               ended_at = CASE WHEN ?5 THEN coalesce(ended_at, {NOW}) ELSE ended_at END,
               updated_at = {NOW}
             WHERE id = ?1"
        ),
        params![id, status.as_str(), error.map(|e| e.0), error.map(|e| e.1), status.is_terminal()],
    )?;
    if n == 0 {
        return Err(AppError::NotFound("錄音紀錄".into()));
    }
    Ok(())
}

/// Append one entry to the session's event log (pauses, device loss…).
pub fn add_event(c: &Connection, id: &str, event: &serde_json::Value) -> AppResult<()> {
    c.execute(
        "UPDATE recording_sessions SET events_json = json_insert(coalesce(events_json, '[]'), '$[#]', json(?2)) WHERE id = ?1",
        params![id, event.to_string()],
    )?;
    Ok(())
}

/// At startup nothing can still be recording: whatever was running when the
/// app last stopped is now `interrupted`. Returns how many there were.
pub fn interrupt_unfinished(c: &Connection) -> AppResult<usize> {
    let n = c.execute(
        &format!(
            "UPDATE recording_sessions SET status = 'interrupted', updated_at = {NOW}
             WHERE status IN ('recording','paused','finalizing')"
        ),
        [],
    )?;
    Ok(n)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub id: String,
    pub meeting_id: String,
    pub status: String,
    pub started_at: String,
    pub recorded_ms: u64,
    /// Why the last finalize attempt failed, if it did.
    pub error_message: Option<String>,
}

fn session_from_row(r: &rusqlite::Row) -> rusqlite::Result<SessionInfo> {
    Ok(SessionInfo {
        id: r.get(0)?,
        meeting_id: r.get(1)?,
        status: r.get(2)?,
        started_at: r.get(3)?,
        recorded_ms: r.get::<_, i64>(4)?.max(0) as u64,
        error_message: r.get(5)?,
    })
}

const SESSION_COLUMNS: &str = "id, meeting_id, status, started_at, recorded_ms, error_message";

pub fn get(c: &Connection, id: &str) -> AppResult<SessionInfo> {
    c.query_row(&format!("SELECT {SESSION_COLUMNS} FROM recording_sessions WHERE id = ?1"), [id], session_from_row)
        .optional()?
        .ok_or_else(|| AppError::NotFound("錄音紀錄".into()))
}

/// Sessions waiting for the user to recover or discard them, newest first.
pub fn interrupted(c: &Connection) -> AppResult<Vec<SessionInfo>> {
    let mut st = c.prepare(&format!(
        "SELECT {SESSION_COLUMNS} FROM recording_sessions WHERE status = 'interrupted' ORDER BY started_at DESC"
    ))?;
    let rows = st.query_map([], session_from_row)?.collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// The session's event log (pauses, device loss, the stop report).
pub fn events(c: &Connection, id: &str) -> AppResult<Vec<serde_json::Value>> {
    let raw: Option<String> = c
        .query_row("SELECT events_json FROM recording_sessions WHERE id = ?1", [id], |r| r.get(0))
        .optional()?
        .ok_or_else(|| AppError::NotFound("錄音紀錄".into()))?;
    Ok(raw.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default())
}

/// One chunk row.
#[derive(Debug, Clone, PartialEq)]
pub struct ChunkRow {
    pub track: Track,
    pub seq: u32,
    /// Relative to the data dir.
    pub path: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub start_frame: u64,
    /// None: the chunk was not closed (a crash).
    pub frames: Option<u64>,
}

pub fn chunks(c: &Connection, id: &str) -> AppResult<Vec<ChunkRow>> {
    let mut st = c.prepare(
        "SELECT track, seq, path, sample_rate, channels, start_frame, frames FROM recording_chunks
         WHERE session_id = ?1 ORDER BY track, seq",
    )?;
    let rows = st
        .query_map([id], |r| {
            let track: String = r.get(0)?;
            Ok(ChunkRow {
                track: if track == "system" { Track::System } else { Track::Mic },
                seq: r.get(1)?,
                path: r.get(2)?,
                sample_rate: r.get(3)?,
                channels: r.get(4)?,
                start_frame: r.get::<_, i64>(5)?.max(0) as u64,
                frames: r.get::<_, Option<i64>>(6)?.map(|f| f.max(0) as u64),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Move an interrupted session to `finalizing`, so only one finalize runs.
/// False when it is not interrupted (already finalizing, done, discarded).
pub fn claim_for_finalize(c: &Connection, id: &str) -> AppResult<bool> {
    let n = c.execute(
        &format!(
            "UPDATE recording_sessions SET status = 'finalizing', error_code = NULL, error_message = NULL, updated_at = {NOW}
             WHERE id = ?1 AND status = 'interrupted'"
        ),
        [id],
    )?;
    Ok(n == 1)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveredTrack {
    pub track: Track,
    pub chunks: u32,
    pub frames: u64,
    pub duration_ms: u64,
}

fn chunk_files(dir: &Path) -> AppResult<Vec<(u32, PathBuf)>> {
    let mut out = Vec::new();
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e.into()),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some(seq) = name
            .to_str()
            .and_then(|n| n.strip_prefix("chunk-"))
            .and_then(|n| n.strip_suffix(".wav"))
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        out.push((seq, entry.path()));
    }
    out.sort_by_key(|(seq, _)| *seq);
    Ok(out)
}

/// Make an interrupted session's chunks usable again: repair each WAV
/// header from the file length and rebuild the chunk rows from what is on
/// disk (a chunk created just before a crash may have no row yet). The
/// status is left as it was.
pub fn recover(paths: &AppPaths, db: &Db, id: &str) -> AppResult<Vec<RecoveredTrack>> {
    let session = db.with(|c| get(c, id))?;
    // Finalize claims the session (`finalizing`) before it repairs.
    if !matches!(session.status.as_str(), "interrupted" | "finalizing") {
        return Err(AppError::InvalidInput("這段錄音不是未完成的狀態".into()));
    }
    let dir = recording_dir(paths, &session.meeting_id);
    let mut rows = Vec::new();
    let mut tracks = Vec::new();
    for track in [Track::Mic, Track::System] {
        let mut start = 0u64;
        let mut chunks = 0u32;
        let mut ms = 0u64;
        for (seq, path) in chunk_files(&dir.join(track.as_str()))? {
            let info = match wav::repair(&path) {
                Ok(i) => i,
                Err(e) => {
                    // A chunk too short to hold a header was created at the
                    // very moment of the crash and holds no audio.
                    tracing::warn!(track = track.as_str(), seq, "unreadable chunk skipped: {e}");
                    continue;
                }
            };
            if info.frames == 0 {
                continue;
            }
            ms += info.frames * 1000 / info.sample_rate as u64;
            rows.push(ChunkEvent {
                track,
                seq,
                file: super::writer::chunk_file(track, seq),
                sample_rate: info.sample_rate,
                channels: info.channels,
                start_frame: start,
                frames: Some(info.frames),
            });
            start += info.frames;
            chunks += 1;
        }
        if chunks > 0 {
            tracks.push(RecoveredTrack { track, chunks, frames: start, duration_ms: ms });
        }
    }
    if tracks.is_empty() {
        return Err(AppError::coded("RECORDING_EMPTY", "這段錄音沒有可用的音訊，只能捨棄"));
    }
    let recorded_ms = tracks.iter().map(|t| t.duration_ms).max().unwrap_or(0);
    db.with(|c| {
        let tx = c.transaction()?;
        tx.execute("DELETE FROM recording_chunks WHERE session_id = ?1", [id])?;
        for ev in &rows {
            record_chunk(&tx, id, &session.meeting_id, ev)?;
        }
        tx.execute(
            &format!("UPDATE recording_sessions SET recorded_ms = ?2, updated_at = {NOW} WHERE id = ?1"),
            params![id, recorded_ms as i64],
        )?;
        tx.commit()?;
        Ok(())
    })?;
    tracing::info!(session = id, recorded_ms, "interrupted recording recovered");
    Ok(tracks)
}

/// Delete an unfinished session's audio and mark it discarded.
pub fn discard(paths: &AppPaths, db: &Db, id: &str) -> AppResult<()> {
    let session = db.with(|c| get(c, id))?;
    if !matches!(session.status.as_str(), "interrupted" | "failed") {
        return Err(AppError::InvalidInput("只有未完成或失敗的錄音可以捨棄".into()));
    }
    let dir = recording_dir(paths, &session.meeting_id);
    match std::fs::remove_dir_all(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    // The meeting folder only held this recording unless the meeting exists.
    let meeting_dir = paths.meetings_dir.join(&session.meeting_id);
    let meeting_exists: bool =
        db.with(|c| Ok(c.query_row("SELECT EXISTS(SELECT 1 FROM meetings WHERE id = ?1)", [&session.meeting_id], |r| r.get(0))?))?;
    if !meeting_exists {
        let _ = std::fs::remove_dir(&meeting_dir); // only if empty
    }
    db.with(|c| {
        c.execute("DELETE FROM recording_chunks WHERE session_id = ?1", [id])?;
        set_status(c, id, Status::Discarded, None)
    })?;
    tracing::info!(session = id, "recording discarded");
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;
    use crate::recording::wav::WavWriter;

    fn setup() -> (tempfile::TempDir, AppPaths, Db) {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().to_path_buf());
        paths.ensure().unwrap();
        (dir, paths, Db::open_in_memory().unwrap())
    }

    fn dev(name: &str) -> DeviceInfo {
        DeviceInfo { id: format!("{name}-id"), name: name.into(), is_default: true }
    }

    fn status(db: &Db, id: &str) -> String {
        db.with(|c| get(c, id)).unwrap().status
    }

    /// A chunk as a crash leaves it: data flushed, header sizes never written.
    fn crashed_chunk(dir: &Path, track: Track, seq: u32, frames: usize) {
        let p = dir.join(super::super::writer::chunk_file(track, seq));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let mut w = WavWriter::create(&p, 1000, 1).unwrap();
        w.write(&vec![100; frames]).unwrap();
        w.flush().unwrap();
    }

    #[test]
    fn lifecycle_and_chunk_rows() {
        let (_d, _paths, db) = setup();
        db.with(|c| {
            create(c, "s1", "m1", Some(&dev("Mic")), None)?;
            let mut ev = ChunkEvent {
                track: Track::Mic,
                seq: 1,
                file: "mic/chunk-0001.wav".into(),
                sample_rate: 48_000,
                channels: 2,
                start_frame: 0,
                frames: None,
            };
            record_chunk(c, "s1", "m1", &ev)?;
            ev.frames = Some(480);
            record_chunk(c, "s1", "m1", &ev)?;
            set_progress(c, "s1", 1234, Status::Paused)?;
            add_event(c, "s1", &serde_json::json!({"type": "pause"}))?;
            add_event(c, "s1", &serde_json::json!({"type": "resume"}))?;
            let (path, frames): (String, i64) =
                c.query_row("SELECT path, frames FROM recording_chunks WHERE session_id = 's1'", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
            assert_eq!((path.as_str(), frames), ("meetings/m1/recording/mic/chunk-0001.wav", 480));
            let (mic, sys, events): (String, Option<String>, String) = c.query_row(
                "SELECT mic_device, system_device, events_json FROM recording_sessions WHERE id = 's1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            assert!(mic.contains("\"Mic\"") && sys.is_none());
            assert_eq!(serde_json::from_str::<serde_json::Value>(&events).unwrap().as_array().unwrap().len(), 2);
            Ok(())
        })
        .unwrap();
        let s = db.with(|c| get(c, "s1")).unwrap();
        assert_eq!((s.status.as_str(), s.recorded_ms), ("paused", 1234));
        // No meetings row while recording.
        let meetings: i64 = db.with(|c| Ok(c.query_row("SELECT count(*) FROM meetings", [], |r| r.get(0))?)).unwrap();
        assert_eq!(meetings, 0);
    }

    #[test]
    fn startup_marks_running_sessions_interrupted() {
        let (_d, _paths, db) = setup();
        db.with(|c| {
            for (id, st) in [("a", Status::Recording), ("b", Status::Paused), ("c", Status::Finalizing), ("d", Status::Done)] {
                create(c, id, &format!("m-{id}"), None, None)?;
                set_status(c, id, st, None)?;
            }
            assert_eq!(interrupt_unfinished(c)?, 3);
            assert_eq!(interrupt_unfinished(c)?, 0);
            Ok(())
        })
        .unwrap();
        let ids: Vec<String> = db.with(|c| interrupted(c)).unwrap().into_iter().map(|s| s.id).collect();
        assert_eq!(ids.len(), 3);
        assert_eq!(status(&db, "d"), "done");
    }

    #[test]
    fn recover_repairs_chunks_and_rebuilds_rows_from_disk() {
        let (_d, paths, db) = setup();
        db.with(|c| {
            create(c, "s1", "m1", Some(&dev("Mic")), Some(&dev("Speakers")))?;
            set_status(c, "s1", Status::Interrupted, None)
        })
        .unwrap();
        let dir = recording_dir(&paths, "m1");
        crashed_chunk(&dir, Track::Mic, 1, 3000);
        crashed_chunk(&dir, Track::Mic, 2, 1500);
        crashed_chunk(&dir, Track::System, 1, 4000);
        // A torn final frame and an empty chunk created at the moment of the crash.
        std::fs::OpenOptions::new().append(true).open(dir.join("system/chunk-0001.wav")).unwrap().write_all(&[1]).unwrap();
        crashed_chunk(&dir, Track::System, 2, 0);
        std::fs::write(dir.join("system/notes.txt"), "x").unwrap();

        let tracks = recover(&paths, &db, "s1").unwrap();
        let summary: Vec<_> = tracks.iter().map(|t| (t.track, t.chunks, t.frames, t.duration_ms)).collect();
        assert_eq!(summary, vec![(Track::Mic, 2, 4500, 4500), (Track::System, 1, 4000, 4000)]);
        assert_eq!(wav::inspect(&dir.join("system/chunk-0001.wav")).unwrap().frames, 4000);
        let rows: Vec<(String, i64, i64, i64)> = db
            .with(|c| {
                let mut st = c.prepare(
                    "SELECT track, seq, start_frame, frames FROM recording_chunks WHERE session_id = 's1' ORDER BY track, seq",
                )?;
                Ok(st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<Result<_, _>>()?)
            })
            .unwrap();
        assert_eq!(rows, vec![("mic".into(), 1, 0, 3000), ("mic".into(), 2, 3000, 1500), ("system".into(), 1, 0, 4000)]);
        let s = db.with(|c| get(c, "s1")).unwrap();
        assert_eq!((s.status.as_str(), s.recorded_ms), ("interrupted", 4500));
    }

    #[test]
    fn recover_refuses_empty_or_active_sessions() {
        let (_d, paths, db) = setup();
        db.with(|c| {
            create(c, "live", "m1", None, None)?;
            create(c, "empty", "m2", None, None)?;
            set_status(c, "empty", Status::Interrupted, None)
        })
        .unwrap();
        assert!(matches!(recover(&paths, &db, "live"), Err(AppError::InvalidInput(_))));
        assert_eq!(recover(&paths, &db, "empty").unwrap_err().code(), "RECORDING_EMPTY");
    }

    #[test]
    fn discard_removes_the_audio_and_the_empty_meeting_folder() {
        let (_d, paths, db) = setup();
        db.with(|c| {
            create(c, "s1", "m1", None, None)?;
            create(c, "s2", "m2", None, None)?;
            set_status(c, "s1", Status::Interrupted, None)
        })
        .unwrap();
        let dir = recording_dir(&paths, "m1");
        crashed_chunk(&dir, Track::Mic, 1, 10);
        assert!(matches!(discard(&paths, &db, "s2"), Err(AppError::InvalidInput(_))));
        discard(&paths, &db, "s1").unwrap();
        assert!(!paths.meetings_dir.join("m1").exists());
        assert_eq!(status(&db, "s1"), "discarded");
        let ended: Option<String> =
            db.with(|c| Ok(c.query_row("SELECT ended_at FROM recording_sessions WHERE id = 's1'", [], |r| r.get(0))?)).unwrap();
        assert!(ended.is_some());
    }
}
