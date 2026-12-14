use std::fs;

use rusqlite::{Connection, params};
use serde_json::json;

use super::*;
use crate::db::Db;
use crate::meetings::library::{self, LibraryQuery};

struct Env {
    paths: AppPaths,
    db: Db,
    _dir: tempfile::TempDir,
}

fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(dir.path().to_path_buf());
    let db = Db::open(&dir.path().join("t.db")).unwrap();
    Env { paths, db, _dir: dir }
}

fn write(paths: &AppPaths, rel: &str, bytes: usize) {
    let p = paths.data_dir.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, vec![0u8; bytes]).unwrap();
}

fn exists(paths: &AppPaths, rel: &str) -> bool {
    paths.data_dir.join(rel).exists()
}

/// A meeting with audio on disk, two transcript versions, speakers and a
/// summary whose content refers to a speaker id.
fn seed(e: &Env, id: &str) {
    let audio = format!("meetings/{id}/audio/original.mp3");
    let wav = format!("meetings/{id}/work/asr_input.wav");
    write(&e.paths, &audio, 1000);
    write(&e.paths, &wav, 500);
    write(&e.paths, &format!("meetings/{id}/work/peaks.json"), 20);
    write(&e.paths, &format!("meetings/{id}/work/checkpoint/asr.json"), 30);
    e.db.with(|c| {
        c.execute("INSERT INTO meetings(id, title, meeting_date, transcript_status, summary_status) VALUES (?1, '週會', '2026-12-01', 'done', 'done')", [id])?;
        c.execute("INSERT INTO tags(id, name) VALUES ('t1', '產品') ON CONFLICT DO NOTHING", [])?;
        c.execute("INSERT INTO meeting_tags(meeting_id, tag_id) VALUES (?1, 't1')", [id])?;
        c.execute("INSERT INTO audio_files(id, meeting_id, kind, path, size_bytes) VALUES (?1, ?2, 'original', ?3, 1000)", params![format!("{id}-a1"), id, audio])?;
        c.execute(
            "INSERT INTO audio_files(id, meeting_id, kind, path, peaks_path) VALUES (?1, ?2, 'asr_input', ?3, ?4)",
            params![format!("{id}-a2"), id, wav, format!("meetings/{id}/work/peaks.json")],
        )?;
        for label in ["A", "B"] {
            c.execute("INSERT INTO speakers(id, meeting_id, label) VALUES (?1, ?2, ?3)", params![format!("{id}-sp{label}"), id, label])?;
        }
        c.execute("INSERT INTO transcript_versions(id, meeting_id, version_no, source) VALUES (?1, ?2, 1, 'asr')", params![format!("{id}-v1"), id])?;
        c.execute(
            "INSERT INTO transcript_versions(id, meeting_id, version_no, source, parent_version_id, is_current) VALUES (?1, ?2, 2, 'manual', ?3, 1)",
            params![format!("{id}-v2"), id, format!("{id}-v1")],
        )?;
        for v in ["v1", "v2"] {
            c.execute(
                "INSERT INTO transcript_segments(id, version_id, seq, speaker_id, start_ms, end_ms, raw_text) VALUES (?1, ?2, 0, ?3, 0, 1000, '延後一週')",
                params![format!("{id}-{v}-s0"), format!("{id}-{v}"), format!("{id}-spA")],
            )?;
        }
        let content = json!([{ "key": "decisions", "items": [{ "text": "延後", "speakerIds": [format!("{id}-spA")] }] }]);
        c.execute(
            "INSERT INTO summaries(id, meeting_id, version_no, transcript_version_id, template_snapshot_json, model_name, content_json, content_text, is_current)
             VALUES (?1, ?2, 1, ?3, '{}', 'm', ?4, '決議\n延後', 1)",
            params![format!("{id}-sum"), id, format!("{id}-v2"), content.to_string()],
        )?;
        c.execute(
            "INSERT INTO summary_sources(summary_id, section_key, item_index, segment_id) VALUES (?1, 'decisions', 0, ?2)",
            params![format!("{id}-sum"), format!("{id}-v2-s0")],
        )?;
        Ok(())
    })
    .unwrap();
}

fn count(c: &Connection, sql: &str, id: &str) -> i64 {
    c.query_row(sql, [id], |r| r.get(0)).unwrap()
}

#[test]
fn update_replaces_details_and_drops_unused_tags() {
    let e = env();
    seed(&e, "m1");
    e.db.with(|c| {
        let u = MeetingUpdate { title: "  新名稱 ".into(), meeting_date: "2026-11-30".into(), tags: vec!["財務".into(), "財務".into()], notes: Some("備註\n第二行".into()) };
        update(c, "m1", &u)?;
        let (title, date, notes): (String, String, Option<String>) =
            c.query_row("SELECT title, meeting_date, notes FROM meetings WHERE id = 'm1'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        assert_eq!((title.as_str(), date.as_str(), notes.as_deref()), ("新名稱", "2026-11-30", Some("備註\n第二行")));
        let tags: Vec<String> = c.prepare("SELECT name FROM tags ORDER BY name")?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        assert_eq!(tags, ["財務"], "產品 is no longer used");
        // The FTS title follows the rename.
        assert_eq!(library::search(c, &LibraryQuery { text: "新名稱".into(), ..Default::default() })?.items.len(), 1);

        let bad = |f: fn(&mut MeetingUpdate)| {
            let mut u = MeetingUpdate { title: "x".into(), meeting_date: "2026-01-01".into(), tags: vec![], notes: None };
            f(&mut u);
            u
        };
        assert!(matches!(update(c, "m1", &bad(|u| u.title = "  ".into())), Err(AppError::InvalidInput(_))));
        assert!(matches!(update(c, "m1", &bad(|u| u.meeting_date = "".into())), Err(AppError::InvalidInput(_))));
        assert!(matches!(update(c, "m1", &bad(|u| u.meeting_date = "1/2".into())), Err(AppError::InvalidInput(_))));
        assert!(matches!(update(c, "m1", &bad(|u| u.tags = (0..21).map(|i| i.to_string()).collect())), Err(AppError::InvalidInput(_))));
        assert!(matches!(update(c, "nope", &bad(|_| {})), Err(AppError::NotFound(_))));
        Ok(())
    })
    .unwrap();
}

#[test]
fn flags_and_tags_apply_to_many() {
    let e = env();
    seed(&e, "m1");
    seed(&e, "m2");
    e.db.with(|c| {
        let ids = vec!["m1".to_string(), "m2".to_string()];
        assert_eq!(set_flags(c, &ids, Some(true), Some(true))?, 2);
        assert_eq!(count(c, "SELECT COUNT(*) FROM meetings WHERE is_favorite = 1 AND is_archived = 1 AND id <> ?1", ""), 2);
        set_flags(c, &ids[..1], None, Some(false))?;
        assert_eq!(count(c, "SELECT is_archived FROM meetings WHERE id = ?1", "m1"), 0);
        assert_eq!(count(c, "SELECT is_favorite FROM meetings WHERE id = ?1", "m1"), 1);
        assert!(matches!(set_flags(c, &[], Some(true), None), Err(AppError::InvalidInput(_))));

        add_tags(c, &ids, &["Q4".into(), "產品".into()])?;
        assert_eq!(count(c, "SELECT COUNT(*) FROM meeting_tags WHERE meeting_id = ?1", "m2"), 2);
        Ok(())
    })
    .unwrap();
}

#[test]
fn duplicate_copies_everything_and_shares_audio() {
    let e = env();
    seed(&e, "m1");
    let copy = e.db.with(|c| duplicate(c, "m1")).unwrap();
    e.db.with(|c| {
        let title: String = c.query_row("SELECT title FROM meetings WHERE id = ?1", [&copy], |r| r.get(0))?;
        assert_eq!(title, "週會（副本）");
        for (sql, n) in [
            ("SELECT COUNT(*) FROM speakers WHERE meeting_id = ?1", 2),
            ("SELECT COUNT(*) FROM transcript_versions WHERE meeting_id = ?1", 2),
            ("SELECT COUNT(*) FROM transcript_versions WHERE meeting_id = ?1 AND is_current = 1", 1),
            ("SELECT COUNT(*) FROM transcript_segments s JOIN transcript_versions v ON v.id = s.version_id WHERE v.meeting_id = ?1", 2),
            ("SELECT COUNT(*) FROM summaries WHERE meeting_id = ?1 AND is_current = 1", 1),
            ("SELECT COUNT(*) FROM summary_sources ss JOIN summaries su ON su.id = ss.summary_id WHERE su.meeting_id = ?1", 1),
            ("SELECT COUNT(*) FROM meeting_tags WHERE meeting_id = ?1", 1),
            ("SELECT COUNT(*) FROM audio_files WHERE meeting_id = ?1 AND path LIKE 'meetings/m1/%'", 2),
        ] {
            assert_eq!(count(c, sql, &copy), n, "{sql}");
        }
        // No row of the copy points back at the original's ids.
        assert_eq!(
            count(c, "SELECT COUNT(*) FROM transcript_segments s JOIN transcript_versions v ON v.id = s.version_id
                      WHERE v.meeting_id = ?1 AND (s.speaker_id LIKE 'm1-%' OR s.id LIKE 'm1-%')", &copy),
            0
        );
        let parent: Option<String> =
            c.query_row("SELECT parent_version_id FROM transcript_versions WHERE meeting_id = ?1 AND version_no = 2", [&copy], |r| r.get(0))?;
        assert!(parent.is_some_and(|p| !p.starts_with("m1-")));
        let content: String = c.query_row("SELECT content_json FROM summaries WHERE meeting_id = ?1", [&copy], |r| r.get(0))?;
        assert!(!content.contains("m1-spA"), "speaker ids in the summary are remapped");
        let speaker_in_summary = c.query_row(
            "SELECT COUNT(*) FROM speakers WHERE meeting_id = ?1 AND instr(?2, id) > 0",
            params![copy, content],
            |r| r.get::<_, i64>(0),
        )?;
        assert_eq!(speaker_in_summary, 1);
        // Both meetings are searchable on their own.
        let hits = library::search(c, &LibraryQuery { text: "延後一週".into(), ..Default::default() })?;
        assert_eq!(hits.items.len(), 2);
        Ok(())
    })
    .unwrap();
}

#[test]
fn duplicate_and_delete_refuse_busy_meetings() {
    let e = env();
    seed(&e, "m1");
    e.db.with(|c| {
        c.execute("INSERT INTO processing_jobs(id, kind, meeting_id, status) VALUES ('j', 'summarize', 'm1', 'running')", [])?;
        Ok(())
    })
    .unwrap();
    assert_eq!(e.db.with(|c| duplicate(c, "m1")).unwrap_err().code(), "MEETING_BUSY");
    let plan = e.db.with(|c| delete_plan(&e.paths, c, &["m1".into()])).unwrap();
    assert_eq!(plan.busy, ["週會"]);
    assert_eq!(delete(&e.paths, &e.db, &["m1".into()]).unwrap_err().code(), "MEETING_BUSY");
    assert!(exists(&e.paths, "meetings/m1/audio/original.mp3"));
}

#[test]
fn delete_lists_files_and_keeps_shared_audio() {
    let e = env();
    seed(&e, "m1");
    let copy = e.db.with(|c| duplicate(c, "m1")).unwrap();

    // Deleting the original keeps the audio the copy still plays.
    let plan = e.db.with(|c| delete_plan(&e.paths, c, &["m1".into()])).unwrap();
    let listed: Vec<&str> = plan.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(listed, ["meetings/m1/work/checkpoint/asr.json"]);
    assert_eq!(plan.shared_kept, 3, "original, recognition input, waveform");
    assert_eq!(plan.total_bytes, 30);
    let report = delete(&e.paths, &e.db, &["m1".into()]).unwrap();
    assert_eq!((report.deleted, report.files_removed, report.files_pending), (1, 1, 0));
    assert!(exists(&e.paths, "meetings/m1/audio/original.mp3"));
    assert!(!exists(&e.paths, "meetings/m1/work/checkpoint"));

    // The last meeting using them takes the shared files and the folder with it.
    let plan = e.db.with(|c| delete_plan(&e.paths, c, std::slice::from_ref(&copy))).unwrap();
    assert_eq!(plan.files.len(), 3);
    assert_eq!(plan.total_bytes, 1520);
    delete(&e.paths, &e.db, &[copy]).unwrap();
    assert!(!exists(&e.paths, "meetings/m1"));
    e.db.with(|c| {
        assert_eq!(count(c, "SELECT COUNT(*) FROM search_refs WHERE ?1 = ?1", ""), 0, "index rows go with the meetings");
        assert_eq!(count(c, "SELECT COUNT(*) FROM tags WHERE ?1 = ?1", ""), 0);
        Ok(())
    })
    .unwrap();
}

#[test]
fn delete_rejects_unknown_ids() {
    let e = env();
    seed(&e, "m1");
    assert!(matches!(e.db.with(|c| delete_plan(&e.paths, c, &["m1".into(), "zz".into()])), Err(AppError::NotFound(_))));
    assert!(matches!(delete(&e.paths, &e.db, &[]), Err(AppError::InvalidInput(_))));
}

#[test]
fn pending_deletions_are_retried_unless_back_in_use() {
    let e = env();
    seed(&e, "m1");
    write(&e.paths, "meetings/old/audio/x.wav", 10);
    e.db.with(|c| {
        c.execute("INSERT INTO pending_file_deletions(path) VALUES ('meetings/old/audio/x.wav')", [])?;
        c.execute("INSERT INTO pending_file_deletions(path) VALUES ('meetings/m1/audio/original.mp3')", [])?;
        c.execute("INSERT INTO pending_file_deletions(path) VALUES ('meetings/gone/a.txt')", [])?;
        Ok(())
    })
    .unwrap();
    assert_eq!(retry_pending_deletions(&e.paths, &e.db).unwrap(), 2);
    assert!(!exists(&e.paths, "meetings/old"));
    assert!(exists(&e.paths, "meetings/m1/audio/original.mp3"));
    e.db.with(|c| {
        assert_eq!(count(c, "SELECT COUNT(*) FROM pending_file_deletions WHERE ?1 = ?1", ""), 0);
        Ok(())
    })
    .unwrap();
}
