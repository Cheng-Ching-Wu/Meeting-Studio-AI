//! SQLite access. One connection behind a mutex is enough for a desktop app;
//! long work runs on blocking threads and keeps transactions short.

pub mod settings;

use std::path::Path;
use std::sync::Mutex;

use rusqlite::{Connection, OpenFlags};

use crate::error::{AppError, AppResult};

const IMPORT_PARTS_SQL: &str = include_str!("../../migrations/0006_import_parts.sql");
const CHATGPT_ACCOUNTS_SQL: &str = include_str!("../../migrations/0007_chatgpt_accounts.sql");

/// Ordered migrations. Never edit a shipped entry: add a new one.
const MIGRATIONS: &[(&str, &str)] = &[
    ("0001_init", include_str!("../../migrations/0001_init.sql")),
    ("0002_model_errors", include_str!("../../migrations/0002_model_errors.sql")),
    ("0003_summary_templates", include_str!("../../migrations/0003_summary_templates.sql")),
    ("0004_recording", include_str!("../../migrations/0004_recording.sql")),
    ("0005_cloud_summary", include_str!("../../migrations/0005_cloud_summary.sql")),
    ("0006_import_parts", IMPORT_PARTS_SQL),
    ("0007_chatgpt_accounts", CHATGPT_ACCOUNTS_SQL),
    ("0008_restore_cloud_summary_models", include_str!("../../migrations/0008_restore_cloud_summary_models.sql")),
    ("0009_export_templates", include_str!("../../migrations/0009_export_templates.sql")),
];

pub const SCHEMA_VERSION: i64 = MIGRATIONS.len() as i64;

pub struct Db {
    conn: Mutex<Connection>,
}

impl Db {
    pub fn open(path: &Path) -> AppResult<Self> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> AppResult<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> AppResult<Self> {
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;",
        )?;
        migrate(&mut conn)?;
        Ok(Self { conn: Mutex::new(conn) })
    }

    /// Run `f` with the connection. Keep the closure short: it holds the lock.
    pub fn with<T>(&self, f: impl FnOnce(&mut Connection) -> AppResult<T>) -> AppResult<T> {
        let mut guard = self.conn.lock().map_err(|_| AppError::Internal("資料庫連線狀態異常，請重新啟動應用程式".into()))?;
        f(&mut guard)
    }
}

fn migrate(conn: &mut Connection) -> AppResult<()> {
    let current: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if current > SCHEMA_VERSION {
        return Err(AppError::SchemaTooNew { found: current, supported: SCHEMA_VERSION });
    }
    let current = reconcile_development_schema(conn, current)?;
    for (i, (name, sql)) in MIGRATIONS.iter().enumerate().skip(current as usize) {
        let version = i as i64 + 1;
        tracing::info!(migration = name, version, "applying migration");
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", version)?;
        tx.commit()?;
    }
    Ok(())
}

// Development builds used overlapping schema numbers for import and sign-in.
fn reconcile_development_schema(conn: &mut Connection, current: i64) -> AppResult<i64> {
    if !(5..=7).contains(&current) {
        return Ok(current);
    }
    let tx = conn.transaction()?;
    let has_import_parts: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('meetings') WHERE name = 'audio_layout')",
        [], |r| r.get(0),
    )?;
    let has_chatgpt_accounts: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'chatgpt_accounts')",
        [], |r| r.get(0),
    )?;
    if has_chatgpt_accounts && !has_import_parts {
        tx.execute_batch(IMPORT_PARTS_SQL)?;
    }
    let canonical_version = if has_chatgpt_accounts { 7 } else if has_import_parts { 6 } else { current };
    tx.pragma_update(None, "user_version", canonical_version)?;
    tx.commit()?;
    Ok(canonical_version)
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Db {
        Db::open_in_memory().unwrap()
    }

    fn add_meeting(c: &Connection, id: &str, title: &str) {
        c.execute("INSERT INTO meetings(id, title, meeting_date) VALUES (?1, ?2, '2026-12-11')", (id, title)).unwrap();
    }

    fn search(c: &Connection, q: &str) -> Vec<(String, String)> {
        let mut st = c
            .prepare(
                "SELECT r.source, r.meeting_id FROM search_index s JOIN search_refs r ON r.id = s.rowid
                 WHERE search_index MATCH ?1 ORDER BY r.source",
            )
            .unwrap();
        st.query_map([format!("\"{q}\"")], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect()
    }

    #[test]
    fn migrates_and_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.db");
        drop(Db::open(&p).unwrap());
        let db = Db::open(&p).unwrap(); // second open must not re-run migrations
        let v: i64 = db.with(|c| Ok(c.query_row("PRAGMA user_version", [], |r| r.get(0))?)).unwrap();
        assert_eq!(v, SCHEMA_VERSION);
    }

    #[test]
    fn upgrades_development_databases_with_overlapping_schema_versions() {
        for (version, has_cloud, has_parts, has_accounts) in [
            (5, true, false, false),  // cloud summary
            (5, false, true, false),  // original multi-file import
            (6, true, true, false),  // multi-file import on main
            (6, true, false, true),  // early ChatGPT sign-in
            (6, false, true, true),  // original multi-file import, then sign-in
            (7, true, false, true),  // ChatGPT sign-in after its cloud repair
            (7, true, true, true),   // ChatGPT sign-in on main
        ] {
            let conn = Connection::open_in_memory().unwrap();
            for (_, sql) in &MIGRATIONS[..4] {
                conn.execute_batch(sql).unwrap();
            }
            if has_cloud {
                conn.execute_batch(MIGRATIONS[4].1).unwrap();
                conn.execute_batch(
                    "INSERT INTO cloud_summary_models(id, name, provider, endpoint, model, context, output, revision)
                     VALUES ('cloud-fixture', 'Fixture', 'open_ai', 'https://example.test/v1/chat/completions',
                       'fixture-model', 8192, 1024, 'r');",
                ).unwrap();
            }
            if has_parts {
                conn.execute_batch(IMPORT_PARTS_SQL).unwrap();
            }
            add_meeting(&conn, "meeting", "Fixture");
            conn.execute(
                "INSERT INTO audio_files(id, meeting_id, kind, path) VALUES ('audio', 'meeting', 'original', 'audio.wav')",
                [],
            ).unwrap();
            if has_parts {
                conn.execute(
                    "INSERT INTO audio_files(id, meeting_id, kind, path, part_index, offset_ms)
                     VALUES ('part', 'meeting', 'import_part', 'part.wav', 2, 42000)",
                    [],
                ).unwrap();
            }
            if has_accounts {
                conn.execute_batch(CHATGPT_ACCOUNTS_SQL).unwrap();
                conn.execute(
                    "INSERT INTO chatgpt_accounts(id, client_id, subject, label, revision, active)
                     VALUES ('a', 'oaiapp_fixture', 'fixture-subject', 'Fixture', 'r', 1)",
                    [],
                ).unwrap();
            }
            conn.pragma_update(None, "user_version", version).unwrap();

            let db = Db::init(conn).unwrap();
            db.with(|c| {
                assert_eq!(c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?, SCHEMA_VERSION);
                assert_eq!(c.query_row("SELECT count(*) FROM cloud_summary_models", [], |r| r.get::<_, i64>(0))?, i64::from(has_cloud));
                assert_eq!(c.query_row("SELECT count(*) FROM chatgpt_accounts WHERE active = 1", [], |r| r.get::<_, i64>(0))?, i64::from(has_accounts));
                assert_eq!(c.query_row("SELECT path FROM audio_files WHERE id = 'audio'", [], |r| r.get::<_, String>(0))?, "audio.wav");
                if has_parts {
                    assert_eq!(c.query_row("SELECT part_index, offset_ms FROM audio_files WHERE id = 'part'", [],
                        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?, (2, 42000));
                }
                Ok(())
            }).unwrap();
        }
    }

    #[test]
    fn refuses_newer_schema() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.db");
        drop(Db::open(&p).unwrap());
        Connection::open(&p).unwrap().pragma_update(None, "user_version", 99).unwrap();
        assert!(matches!(Db::open(&p), Err(AppError::SchemaTooNew { found: 99, .. })));
    }

    #[test]
    fn has_no_action_item_tables() {
        let db = db();
        let names: Vec<String> = db
            .with(|c| {
                let mut st = c.prepare("SELECT name FROM sqlite_master WHERE type = 'table'")?;
                let v = st.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
                Ok(v)
            })
            .unwrap();
        for n in &names {
            let l = n.to_lowercase();
            assert!(!l.contains("action") && !l.contains("todo") && !l.contains("task"), "unexpected table {n}");
        }
    }

    #[test]
    fn deleting_meeting_cascades_and_cleans_search() {
        let db = db();
        db.with(|c| {
            add_meeting(c, "m1", "登入系統改版週會");
            c.execute("INSERT INTO speakers(id, meeting_id, label) VALUES ('s1','m1','A')", [])?;
            c.execute(
                "INSERT INTO transcript_versions(id, meeting_id, version_no, source, is_current) VALUES ('v1','m1',1,'asr',1)",
                [],
            )?;
            c.execute(
                "INSERT INTO transcript_segments(id, version_id, seq, speaker_id, start_ms, end_ms, raw_text, normalized_text)
                 VALUES ('g1','v1',1,'s1',0,5200,'讲者分离的部分','講者分離的部分')",
                [],
            )?;
            assert_eq!(search(c, "講者分離").len(), 1);
            c.execute("DELETE FROM meetings WHERE id = 'm1'", [])?;
            for t in ["speakers", "transcript_versions", "transcript_segments", "search_refs"] {
                let n: i64 = c.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get(0))?;
                assert_eq!(n, 0, "{t} not cleaned");
            }
            let n: i64 = c.query_row("SELECT count(*) FROM search_index", [], |r| r.get(0))?;
            assert_eq!(n, 0);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn search_follows_edits_and_titles() {
        let db = db();
        db.with(|c| {
            add_meeting(c, "m1", "專案週會");
            c.execute("INSERT INTO transcript_versions(id, meeting_id, version_no, source) VALUES ('v1','m1',1,'asr')", [])?;
            c.execute(
                "INSERT INTO transcript_segments(id, version_id, seq, start_ms, end_ms, raw_text, normalized_text)
                 VALUES ('g1','v1',1,0,1000,'x','整合測試下週完成')",
                [],
            )?;
            assert_eq!(search(c, "整合測試"), vec![("segment".into(), "m1".into())]);

            // edited text wins and the index follows it
            c.execute("UPDATE transcript_segments SET edited_text = '效能測試下週完成' WHERE id = 'g1'", [])?;
            assert!(search(c, "整合測試").is_empty());
            assert_eq!(search(c, "效能測試").len(), 1);

            c.execute("UPDATE meetings SET title = '登入系統週會' WHERE id = 'm1'", [])?;
            assert!(search(c, "專案週會").is_empty());
            assert_eq!(search(c, "登入系統"), vec![("title".into(), "m1".into())]);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn only_one_current_transcript_version() {
        let db = db();
        let r = db.with(|c| {
            add_meeting(c, "m1", "t");
            c.execute("INSERT INTO transcript_versions(id, meeting_id, version_no, source, is_current) VALUES ('v1','m1',1,'asr',1)", [])?;
            Ok(c.execute(
                "INSERT INTO transcript_versions(id, meeting_id, version_no, source, is_current) VALUES ('v2','m1',2,'manual',1)",
                [],
            )?)
        });
        assert!(r.is_err());
    }

    #[test]
    fn replace_rule_needs_replacement() {
        let db = db();
        let r = db.with(|c| Ok(c.execute("INSERT INTO vocabulary(id, kind, term) VALUES ('1','replace','Pianote')", [])?));
        assert!(r.is_err());
    }
}
