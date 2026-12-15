//! Backup and restore (F-12).
//!
//! A backup is a ZIP holding `manifest.json`, a consistent snapshot of the
//! database (`VACUUM INTO`, taken while the connection lock is held) and the
//! `meetings/` folder. Models, cache and logs stay out: they can be
//! downloaded or rebuilt.
//!
//! Restoring cannot replace a database the app has open, so it runs in two
//! steps. The `backup` job checks the archive and unpacks it into
//! `restore-staging/`, verifying every file's SHA-256, then writes a marker.
//! At the next start, before the database is opened, [`apply_pending_restore`]
//! moves the current data into `pre-restore-<time>/` (kept, not deleted) and
//! the staged data into place, putting everything back if a move fails.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::db::{self, Db};
use crate::error::{AppError, AppResult};
use crate::jobs::{JobContext, JobHandler, cancelled};
use crate::paths::{AppPaths, resolve_within};

pub const FORMAT: &str = "meeting-studio-backup";
pub const FORMAT_VERSION: u32 = 1;
const MANIFEST: &str = "manifest.json";
const DB_ENTRY: &str = "meeting-studio.db";
const MEETINGS_PREFIX: &str = "meetings/";
const STAGING: &str = "restore-staging";
const MARKER: &str = "restore-pending.json";
const CHUNK: usize = 1 << 20;
/// Already-compressed audio gains nothing from deflate.
const STORED_EXTENSIONS: &[&str] = &["mp3", "m4a", "aac", "ogg", "opus", "webm", "mp4", "flac"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ManifestFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub format: String,
    pub format_version: u32,
    pub app_version: String,
    pub schema_version: i64,
    pub created_at: String,
    pub meeting_count: i64,
    pub files: Vec<ManifestFile>,
}

// -- creating ----------------------------------------------------------------

fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    for e in entries {
        let e = e?;
        let t = e.file_type()?;
        if t.is_dir() {
            walk(&e.path(), out)?;
        } else if t.is_file() {
            out.push(e.path());
        }
    }
    Ok(())
}

fn entry_name(root: &Path, file: &Path) -> Option<String> {
    let rel = file.strip_prefix(root).ok()?;
    Some(rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/"))
}

fn options_for(name: &str, size: u64) -> SimpleFileOptions {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    let method = if STORED_EXTENSIONS.contains(&ext.as_str()) { CompressionMethod::Stored } else { CompressionMethod::Deflated };
    SimpleFileOptions::default().compression_method(method).large_file(size >= u32::MAX as u64)
}

/// Copies `src` into the open ZIP entry while hashing it.
fn copy_hashed(mut src: impl Read, dst: &mut impl Write, cancel: &dyn Fn() -> AppResult<()>, mut on_bytes: impl FnMut(u64)) -> AppResult<(u64, String)> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    let mut total = 0u64;
    loop {
        cancel()?;
        let n = src.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        dst.write_all(&buf[..n])?;
        total += n as u64;
        on_bytes(n as u64);
    }
    Ok((total, hex::encode(hasher.finalize())))
}

/// A suggested name: 「Meeting Studio 備份 2026-12-14.zip」.
pub fn suggested_name() -> String {
    format!("Meeting Studio 備份 {}.zip", chrono::Local::now().format("%Y-%m-%d"))
}

fn check_target(path: &Path) -> AppResult<()> {
    if !path.is_absolute() || path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() != Some("zip") {
        return Err(AppError::InvalidInput("請選擇 .zip 的儲存位置".into()));
    }
    if !path.parent().is_some_and(Path::is_dir) {
        return Err(AppError::InvalidInput("儲存的資料夾不存在".into()));
    }
    Ok(())
}

/// Writes a backup to `target`. `progress` gets a fraction in 0..=1.
pub fn create(
    paths: &AppPaths,
    db: &Db,
    target: &Path,
    cancel: &dyn Fn() -> AppResult<()>,
    progress: &dyn Fn(&str, f64),
) -> AppResult<Manifest> {
    check_target(target)?;
    if target.starts_with(&paths.data_dir) {
        return Err(AppError::InvalidInput("備份檔不能存在應用程式的資料夾裡，請選擇其他位置".into()));
    }
    fs::create_dir_all(&paths.cache_dir)?;
    let snapshot = paths.cache_dir.join(format!("backup-{}.db", db::new_id()));
    let partial = target.with_extension("zip.partial");
    let result = (|| -> AppResult<Manifest> {
        progress("建立資料庫快照", 0.0);
        let (schema_version, meeting_count) = db.with(|c| {
            c.execute("VACUUM INTO ?1", [snapshot.to_string_lossy()])?;
            let v: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
            let n: i64 = c.query_row("SELECT COUNT(*) FROM meetings", [], |r| r.get(0))?;
            Ok((v, n))
        })?;

        let mut files = Vec::new();
        walk(&paths.meetings_dir, &mut files)?;
        let sizes: Vec<u64> = files.iter().map(|f| fs::metadata(f).map(|m| m.len()).unwrap_or(0)).collect();
        let db_size = fs::metadata(&snapshot)?.len();
        let total = (db_size + sizes.iter().sum::<u64>()).max(1);
        if let Some(free) = crate::hardware::free_space(target.parent().unwrap_or(target)).filter(|free| *free < total) {
            return Err(AppError::coded(
                "DISK_FULL",
                format!("目的地空間不足：最多需要 {:.1} GB，目前可用 {:.1} GB", total as f64 / 1e9, free as f64 / 1e9),
            ));
        }

        let mut zip = ZipWriter::new(File::create(&partial)?);
        let mut done = 0u64;
        let mut entries = Vec::new();
        let mut add = |zip: &mut ZipWriter<File>, name: String, src: &Path, size: u64, done: &mut u64| -> AppResult<()> {
            zip.start_file(name.as_str(), options_for(&name, size)).map_err(zip_err)?;
            let (written, sha256) = copy_hashed(File::open(src)?, zip, cancel, |n| {
                *done += n;
                progress("寫入備份", *done as f64 / total as f64 * 0.98);
            })?;
            entries.push(ManifestFile { path: name, size: written, sha256 });
            Ok(())
        };
        add(&mut zip, DB_ENTRY.into(), &snapshot, db_size, &mut done)?;
        let meetings_root = paths.data_dir.as_path();
        for (f, size) in files.iter().zip(&sizes) {
            let Some(name) = entry_name(meetings_root, f) else { continue };
            add(&mut zip, name, f, *size, &mut done)?;
        }
        let manifest = Manifest {
            format: FORMAT.into(),
            format_version: FORMAT_VERSION,
            app_version: env!("CARGO_PKG_VERSION").into(),
            schema_version,
            created_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            meeting_count,
            files: entries,
        };
        zip.start_file(MANIFEST, SimpleFileOptions::default()).map_err(zip_err)?;
        zip.write_all(&serde_json::to_vec_pretty(&manifest).map_err(|e| AppError::Internal(e.to_string()))?)?;
        zip.finish().map_err(zip_err)?.sync_all()?;
        fs::rename(&partial, target)?;
        progress("完成", 1.0);
        Ok(manifest)
    })();
    let _ = fs::remove_file(&snapshot);
    if result.is_err() {
        let _ = fs::remove_file(&partial);
    }
    result
}

fn zip_err(e: zip::result::ZipError) -> AppError {
    match e {
        zip::result::ZipError::Io(e) => e.into(),
        e => AppError::coded("BACKUP_INVALID", format!("備份檔格式錯誤：{e}")),
    }
}

// -- checking ----------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupInfo {
    pub created_at: String,
    pub app_version: String,
    pub schema_version: i64,
    pub meeting_count: i64,
    pub file_count: usize,
    pub total_bytes: u64,
    /// The backup's database is older; it is upgraded when the app starts.
    pub needs_upgrade: bool,
}

fn invalid(msg: impl Into<String>) -> AppError {
    AppError::coded("BACKUP_INVALID", msg.into())
}

/// An entry name the restore may write: the database, or a file under
/// `meetings/` without any way out of it.
fn allowed_entry(name: &str) -> bool {
    if name == DB_ENTRY {
        return true;
    }
    name.starts_with(MEETINGS_PREFIX)
        && !name.ends_with('/')
        && !name.contains('\\')
        // `a:b` would write to an NTFS alternate data stream of `a`.
        && !name.chars().any(|c| c == ':' || c.is_control())
        && name.split('/').all(|part| !part.is_empty() && part != "." && part != "..")
        && resolve_within(Path::new("C:/x"), name).is_ok()
}

fn read_manifest(zip: &mut ZipArchive<File>) -> AppResult<Manifest> {
    let mut text = String::new();
    zip.by_name(MANIFEST)
        .map_err(|_| invalid("這不是 Meeting Studio 的備份檔（缺少 manifest.json）"))?
        .take(16 << 20)
        .read_to_string(&mut text)?;
    let m: Manifest = serde_json::from_str(&text).map_err(|_| invalid("備份檔的 manifest.json 無法讀取"))?;
    if m.format != FORMAT {
        return Err(invalid("這不是 Meeting Studio 的備份檔"));
    }
    if m.format_version > FORMAT_VERSION {
        return Err(invalid("這個備份檔由較新版本的 Meeting Studio 建立，請先更新應用程式"));
    }
    if m.schema_version > db::SCHEMA_VERSION {
        return Err(AppError::coded(
            "BACKUP_TOO_NEW",
            format!("備份的資料庫版本（{}）比目前的應用程式（{}）新，請先更新應用程式再還原", m.schema_version, db::SCHEMA_VERSION),
        ));
    }
    if !m.files.iter().any(|f| f.path == DB_ENTRY) {
        return Err(invalid("備份檔裡沒有資料庫"));
    }
    let mut seen = std::collections::HashSet::new();
    for f in &m.files {
        if !allowed_entry(&f.path) || !seen.insert(f.path.as_str()) {
            return Err(invalid(format!("備份檔含有不允許的路徑：{}", f.path)));
        }
        if f.sha256.len() != 64 || !f.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid("備份檔的檢查碼格式錯誤"));
        }
        let entry = zip.by_name(&f.path).map_err(|_| invalid(format!("備份檔缺少檔案：{}", f.path)))?;
        if entry.size() != f.size {
            return Err(invalid(format!("備份檔的檔案大小不符：{}", f.path)));
        }
    }
    Ok(m)
}

fn open_zip(path: &Path) -> AppResult<ZipArchive<File>> {
    let f = File::open(path).map_err(|e| invalid(format!("無法開啟備份檔：{e}")))?;
    ZipArchive::new(f).map_err(|_| invalid("這不是有效的 ZIP 檔"))
}

/// Reads and checks the manifest without unpacking anything.
pub fn inspect(path: &Path) -> AppResult<BackupInfo> {
    let m = read_manifest(&mut open_zip(path)?)?;
    Ok(BackupInfo {
        needs_upgrade: m.schema_version < db::SCHEMA_VERSION,
        total_bytes: m.files.iter().map(|f| f.size).sum(),
        file_count: m.files.len(),
        created_at: m.created_at,
        app_version: m.app_version,
        schema_version: m.schema_version,
        meeting_count: m.meeting_count,
    })
}

// -- restoring ---------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Marker {
    source: String,
    staged_at: String,
}

/// Unpacks `path` into the staging folder, checking every file, and marks
/// the restore to happen at the next start.
pub fn stage(paths: &AppPaths, path: &Path, cancel: &dyn Fn() -> AppResult<()>, progress: &dyn Fn(&str, f64)) -> AppResult<BackupInfo> {
    let info = inspect(path)?;
    let mut zip = open_zip(path)?;
    let manifest = read_manifest(&mut zip)?;
    let staging = paths.data_dir.join(STAGING);
    let marker = paths.data_dir.join(MARKER);
    let _ = fs::remove_file(&marker);
    if staging.exists() {
        fs::remove_dir_all(&staging)?;
    }
    if let Some(free) = crate::hardware::free_space(&paths.data_dir).filter(|free| *free < info.total_bytes + 200_000_000) {
        return Err(AppError::coded(
            "DISK_FULL",
            format!("磁碟空間不足：還原需要約 {:.1} GB，目前可用 {:.1} GB", info.total_bytes as f64 / 1e9, free as f64 / 1e9),
        ));
    }
    let result = (|| -> AppResult<()> {
        let total = info.total_bytes.max(1);
        let mut done = 0u64;
        for f in &manifest.files {
            let dest = resolve_within(&staging, &f.path)?;
            fs::create_dir_all(dest.parent().expect("entry has a parent"))?;
            let entry = zip.by_name(&f.path).map_err(zip_err)?;
            let mut out = File::create(&dest)?;
            let (size, sha) = copy_hashed(entry, &mut out, cancel, |n| {
                done += n;
                progress("解壓並檢查檔案", done as f64 / total as f64 * 0.95);
            })?;
            out.sync_all()?;
            if size != f.size || sha != f.sha256 {
                return Err(invalid(format!("備份檔已損壞：{} 的檢查碼不符", f.path)));
            }
        }
        progress("檢查資料庫", 0.97);
        let check = rusqlite::Connection::open_with_flags(staging.join(DB_ENTRY), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let ok: String = check.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        if ok != "ok" {
            return Err(invalid("備份裡的資料庫無法通過完整性檢查"));
        }
        drop(check);
        let m = Marker { source: path.display().to_string(), staged_at: chrono::Utc::now().to_rfc3339() };
        fs::write(&marker, serde_json::to_vec(&m).map_err(|e| AppError::Internal(e.to_string()))?)?;
        progress("等待重新啟動", 1.0);
        Ok(())
    })();
    if let Err(e) = result {
        let _ = fs::remove_dir_all(&staging);
        return Err(e);
    }
    Ok(info)
}

pub fn restore_pending(paths: &AppPaths) -> bool {
    paths.data_dir.join(MARKER).is_file()
}

/// Drops a staged restore the user decided against.
pub fn cancel_pending(paths: &AppPaths) -> AppResult<()> {
    let _ = fs::remove_file(paths.data_dir.join(MARKER));
    let staging = paths.data_dir.join(STAGING);
    if staging.exists() {
        fs::remove_dir_all(staging)?;
    }
    Ok(())
}

/// The live data a restore replaces, relative to the data folder.
fn live_items(paths: &AppPaths) -> Vec<(PathBuf, String)> {
    let db_name = paths.database.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| DB_ENTRY.into());
    [db_name.clone(), format!("{db_name}-wal"), format!("{db_name}-shm"), "meetings".into()]
        .into_iter()
        .map(|n| (paths.data_dir.join(&n), n))
        .collect()
}

const RESULT: &str = "restore-result.json";

/// What the last startup restore did, for the app to tell the user once.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreResult {
    pub ok: bool,
    pub message: String,
    /// Where the data from before the restore was kept.
    pub kept: Option<String>,
}

/// Runs at startup, before the database is opened. Applies a staged
/// restore; on failure the previous data is put back. Either way the
/// outcome is left in `restore-result.json` for the UI.
pub fn apply_pending_restore(paths: &AppPaths) -> Option<RestoreResult> {
    let marker = paths.data_dir.join(MARKER);
    if !marker.is_file() {
        return None;
    }
    let result = match swap_in(paths) {
        Ok(kept) => RestoreResult {
            ok: true,
            message: "已從備份還原".into(),
            kept: Some(kept.display().to_string()),
        },
        Err(e) => {
            tracing::error!(code = e.code(), "restore failed: {e}");
            RestoreResult { ok: false, message: e.to_string(), kept: None }
        }
    };
    let _ = fs::remove_file(&marker);
    let _ = fs::write(paths.data_dir.join(RESULT), serde_json::to_vec(&result).unwrap_or_default());
    Some(result)
}

/// Reads and clears the outcome of the last startup restore.
pub fn take_restore_result(paths: &AppPaths) -> Option<RestoreResult> {
    let path = paths.data_dir.join(RESULT);
    let bytes = fs::read(&path).ok()?;
    let _ = fs::remove_file(&path);
    serde_json::from_slice(&bytes).ok()
}

fn swap_in(paths: &AppPaths) -> AppResult<PathBuf> {
    let staging = paths.data_dir.join(STAGING);
    let staged_db = staging.join(DB_ENTRY);
    let staged_meetings = staging.join("meetings");
    if !staged_db.is_file() {
        return Err(invalid("找不到待還原的資料，已取消這次還原"));
    }
    let keep = paths.data_dir.join(format!("pre-restore-{}", chrono::Local::now().format("%Y%m%d-%H%M%S")));
    fs::create_dir_all(&keep)?;
    // Every rename done so far, to undo in reverse order on failure.
    let mut done: Vec<(PathBuf, PathBuf)> = Vec::new();
    let step = |from: &Path, to: &Path, done: &mut Vec<(PathBuf, PathBuf)>| -> io::Result<()> {
        fs::rename(from, to)?;
        done.push((from.to_path_buf(), to.to_path_buf()));
        Ok(())
    };
    let result = (|| -> io::Result<()> {
        for (live, name) in live_items(paths) {
            if live.exists() {
                step(&live, &keep.join(&name), &mut done)?;
            }
        }
        step(&staged_db, &paths.database, &mut done)?;
        if staged_meetings.exists() {
            step(&staged_meetings, &paths.meetings_dir, &mut done)?;
        } else {
            fs::create_dir_all(&paths.meetings_dir)?;
        }
        Ok(())
    })();
    if let Err(e) = result {
        for (from, to) in done.iter().rev() {
            let _ = fs::rename(to, from);
        }
        let _ = fs::remove_dir(&keep);
        let _ = fs::create_dir_all(&paths.meetings_dir);
        return Err(AppError::coded("RESTORE_FAILED", format!("還原失敗，已恢復原本的資料：{e}")));
    }
    let _ = fs::remove_dir_all(&staging);
    tracing::info!(kept = %keep.display(), "backup restored");
    Ok(keep)
}

// -- job ---------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", tag = "mode")]
pub enum BackupRequest {
    Create { path: String },
    Restore { path: String },
    /// Copy the data to another folder for a move (see `location`).
    Relocate { path: String },
}

pub struct BackupJob {
    pub paths: AppPaths,
    pub db: Arc<Db>,
    /// Where the move marker goes (the default data folder).
    pub default_dir: PathBuf,
}

impl JobHandler for BackupJob {
    fn run(&self, ctx: &JobContext) -> AppResult<()> {
        let request: BackupRequest =
            serde_json::from_value(ctx.params.clone()).map_err(|_| AppError::InvalidInput("備份設定無法讀取".into()))?;
        let cancel = || if ctx.is_cancelled() { Err(cancelled()) } else { Ok(()) };
        let progress = |stage: &str, f: f64| ctx.progress(stage, Some(f.clamp(0.0, 1.0)));
        match request {
            BackupRequest::Create { path } => {
                let m = create(&self.paths, &self.db, Path::new(&path), &cancel, &progress)?;
                tracing::info!(files = m.files.len(), meetings = m.meeting_count, "backup written");
            }
            BackupRequest::Restore { path } => {
                stage(&self.paths, Path::new(&path), &cancel, &progress)?;
            }
            BackupRequest::Relocate { path } => {
                crate::location::copy_for_move(&self.default_dir, &self.paths.data_dir, Path::new(&path), &cancel, &progress)?;
            }
        }
        Ok(())
    }
}

/// Summary of the folders kept by earlier restores, newest first.
pub fn kept_copies(paths: &AppPaths) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(&paths.data_dir)
        .map(|it| {
            it.flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.starts_with("pre-restore-"))
                .collect()
        })
        .unwrap_or_default();
    names.sort_by(|a, b| b.cmp(a));
    names
}

#[cfg(test)]
mod tests;
