//! Numbers for the overview page (F-13). Counts come from the database;
//! sizes from the folders on disk.

use std::fs;
use std::path::Path;

use rusqlite::Connection;
use serde::Serialize;

use crate::error::AppResult;
use crate::paths::AppPaths;

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    pub meeting_count: i64,
    pub total_duration_ms: i64,
    /// Meetings dated this calendar month (local), and their length.
    pub month_meeting_count: i64,
    pub month_duration_ms: i64,
    pub summarized_count: i64,
    /// Summaries made before the transcript last changed.
    pub stale_summaries: i64,
    pub active_jobs: i64,
    pub failed_jobs: i64,
    pub archived_count: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Storage {
    pub meetings_bytes: u64,
    pub models_bytes: u64,
    pub database_bytes: u64,
    /// Free space on the drive holding the data folder, when it can be read.
    pub free_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OverviewStats {
    #[serde(flatten)]
    pub counts: Counts,
    pub storage: Storage,
}

/// `month` is the local month as YYYY-MM; archived meetings are left out
/// of every meeting figure except `archived_count`.
pub fn counts(c: &Connection, month: &str) -> AppResult<Counts> {
    Ok(c.query_row(
        "SELECT
           (SELECT count(*) FROM meetings WHERE is_archived = 0),
           (SELECT COALESCE(sum(duration_ms), 0) FROM meetings WHERE is_archived = 0),
           (SELECT count(*) FROM meetings WHERE is_archived = 0 AND substr(meeting_date, 1, 7) = ?1),
           (SELECT COALESCE(sum(duration_ms), 0) FROM meetings WHERE is_archived = 0 AND substr(meeting_date, 1, 7) = ?1),
           (SELECT count(*) FROM meetings WHERE is_archived = 0 AND summary_status = 'done'),
           (SELECT count(*) FROM meetings WHERE is_archived = 0 AND summary_status = 'stale'),
           (SELECT count(*) FROM processing_jobs WHERE status IN ('queued','running','paused')),
           (SELECT count(*) FROM processing_jobs WHERE status IN ('failed','interrupted')),
           (SELECT count(*) FROM meetings WHERE is_archived = 1)",
        [month],
        |r| {
            Ok(Counts {
                meeting_count: r.get(0)?,
                total_duration_ms: r.get(1)?,
                month_meeting_count: r.get(2)?,
                month_duration_ms: r.get(3)?,
                summarized_count: r.get(4)?,
                stale_summaries: r.get(5)?,
                active_jobs: r.get(6)?,
                failed_jobs: r.get(7)?,
                archived_count: r.get(8)?,
            })
        },
    )?)
}

/// Total size of the files under `dir` (0 when it does not exist).
pub fn dir_size(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => dir_size(&e.path()),
            Ok(t) if t.is_file() => e.metadata().map(|m| m.len()).unwrap_or(0),
            _ => 0,
        })
        .sum()
}

pub fn storage(paths: &AppPaths) -> Storage {
    let db_name = paths.database.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let database_bytes = ["", "-wal", "-shm"]
        .iter()
        .filter_map(|suffix| fs::metadata(paths.data_dir.join(format!("{db_name}{suffix}"))).ok())
        .map(|m| m.len())
        .sum();
    Storage {
        meetings_bytes: dir_size(&paths.meetings_dir),
        models_bytes: dir_size(&paths.models_dir),
        database_bytes,
        free_bytes: crate::hardware::free_space(&paths.data_dir),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    #[test]
    fn counts_split_this_month_and_skip_archived() {
        let db = Db::open_in_memory().unwrap();
        db.with(|c| {
            c.execute_batch(
                "INSERT INTO meetings(id, title, meeting_date, duration_ms, summary_status) VALUES
                   ('a', 'a', '2026-12-01', 60000, 'done'),
                   ('b', 'b', '2026-12-14', 30000, 'stale'),
                   ('c', 'c', '2026-11-30', 1000, 'none');
                 INSERT INTO meetings(id, title, meeting_date, duration_ms, is_archived) VALUES ('d', 'd', '2026-12-02', 5000, 1);
                 INSERT INTO processing_jobs(id, kind, status) VALUES
                   ('j1', 'export', 'running'), ('j2', 'export', 'failed'), ('j3', 'export', 'interrupted'), ('j4', 'export', 'succeeded');",
            )?;
            let n = counts(c, "2026-12")?;
            assert_eq!(
                n,
                Counts {
                    meeting_count: 3,
                    total_duration_ms: 91_000,
                    month_meeting_count: 2,
                    month_duration_ms: 90_000,
                    summarized_count: 1,
                    stale_summaries: 1,
                    active_jobs: 1,
                    failed_jobs: 2,
                    archived_count: 1,
                }
            );
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn sizes_add_up_nested_files() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("a/b")).unwrap();
        fs::write(dir.path().join("a/x"), [0u8; 10]).unwrap();
        fs::write(dir.path().join("a/b/y"), [0u8; 5]).unwrap();
        assert_eq!(dir_size(dir.path()), 15);
        assert_eq!(dir_size(&dir.path().join("missing")), 0);
    }
}
