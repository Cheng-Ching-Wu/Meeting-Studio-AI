//! Where the data folder lives, and moving it to another folder or drive.
//!
//! The default folder (`%LOCALAPPDATA%\com.meetingstudio.app`) always stays:
//! it holds WebView2's profile and `location.json`, which names the data
//! folder once the user has moved it. Without the pointer the default folder
//! is the data folder, so installs from before this feature are unaffected.
//!
//! A move runs in two steps, like a restore. A `backup` job in `relocate`
//! mode copies every file except the open database into the target and
//! writes `move-pending.json`. At the next start, before the database is
//! opened, [`apply_pending_move`] copies whatever changed since, writes the
//! database there with `VACUUM INTO`, checks it, and only then points
//! `location.json` at the new folder. Nothing is deleted from the old folder
//! until the user asks for it ([`delete_previous`]).
//!
//! The engine's Python environment (`engine/project/.venv`) is not copied: it
//! holds absolute paths and hardlinks into uv's cache. The cache and the
//! managed Python are copied, and setup rebuilds the environment from them
//! after the move without downloading.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};

pub const POINTER: &str = "location.json";
const PENDING: &str = "move-pending.json";
const RESULT: &str = "move-result.json";
const DB_NAME: &str = "meeting-studio.db";
const CHUNK: usize = 1 << 20;
/// Headroom the target drive must have beyond the data itself.
const HEADROOM_BYTES: u64 = 1_000_000_000;
/// WebView2's profile and this module's control files: they belong to the
/// default folder, are never copied, and do not make a folder "not empty".
const DEFAULT_ONLY: &[&str] = &["EBWebView", POINTER, PENDING, RESULT];
/// Also never copied: a staged restore (it would be applied at the new place
/// by surprise) and the database, which is written at the switch.
const NOT_COPIED: &[&str] = &["restore-staging", "restore-pending.json", DB_NAME, "meeting-studio.db-wal", "meeting-studio.db-shm"];
/// Rebuilt after the move instead of copied (see the module comment).
const REBUILT: &[&str] = &["engine/project/.venv"];
/// What the app keeps in a data folder, for deleting the old copy.
const DATA_ENTRIES: &[&str] = &[
    DB_NAME,
    "meeting-studio.db-wal",
    "meeting-studio.db-shm",
    "meetings",
    "models",
    "cache",
    "logs",
    "engine",
    "restore-staging",
    "restore-pending.json",
    "restore-result.json",
    "probe-report.json",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pointer {
    data_dir: PathBuf,
    /// The folder the data was moved away from, until its copy is deleted.
    #[serde(default)]
    previous: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pending {
    source: PathBuf,
    target: PathBuf,
    staged_at: String,
}

/// Where this start finds the data.
#[derive(Debug, Clone, PartialEq)]
pub enum Location {
    Ready(PathBuf),
    /// `location.json` names a folder without a database (a drive that is
    /// not connected, a renamed folder), or cannot be read (`None`).
    Missing(Option<PathBuf>),
}

fn invalid(msg: impl Into<String>) -> AppError {
    AppError::InvalidInput(msg.into())
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> io::Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Writes through a temporary file so a crash leaves the old content.
fn write_json(path: &Path, value: &impl Serialize) -> AppResult<()> {
    let tmp = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| AppError::Internal(e.to_string()))?;
    {
        let mut f = File::create(&tmp)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

fn read_pointer(default_dir: &Path) -> io::Result<Option<Pointer>> {
    read_json(&default_dir.join(POINTER))
}

pub fn resolve(default_dir: &Path) -> Location {
    match read_pointer(default_dir) {
        Ok(None) => Location::Ready(default_dir.to_path_buf()),
        Ok(Some(p)) if p.data_dir.join(DB_NAME).is_file() => Location::Ready(p.data_dir),
        Ok(Some(p)) => Location::Missing(Some(p.data_dir)),
        Err(e) => {
            tracing::error!("location.json unreadable: {e}");
            Location::Missing(None)
        }
    }
}

/// The folder the data was moved away from, while its copy is still there.
pub fn previous(default_dir: &Path) -> Option<PathBuf> {
    read_pointer(default_dir).ok().flatten().and_then(|p| p.previous).filter(|p| p.exists())
}

// -- comparing paths ---------------------------------------------------------

/// Windows paths compare case-insensitively and either slash.
fn norm(p: &Path) -> String {
    p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    norm(a) == norm(b)
}

/// `a` is strictly inside `b`.
fn inside(a: &Path, b: &Path) -> bool {
    norm(a).starts_with(&format!("{}\\", norm(b)))
}

fn system_folders() -> Vec<PathBuf> {
    ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432", "SystemRoot"]
        .iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .collect()
}

fn cloud_folders() -> Vec<PathBuf> {
    ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"].iter().filter_map(std::env::var_os).map(PathBuf::from).collect()
}

/// Folder names the common sync clients use.
fn looks_synced(p: &Path) -> bool {
    p.components().any(|c| {
        let n = c.as_os_str().to_string_lossy().to_lowercase();
        n.starts_with("onedrive") || n == "dropbox" || n == "google drive" || n == "my drive" || n == "我的雲端硬碟" || n == "iclouddrive"
    }) || cloud_folders().iter().any(|c| same_path(p, c) || inside(p, c))
}

fn existing_ancestor(p: &Path) -> Option<&Path> {
    p.ancestors().find(|a| a.is_dir())
}

// -- listing -----------------------------------------------------------------

#[derive(Debug)]
struct Entry {
    /// Relative path with `/` separators.
    rel: String,
    size: u64,
    modified: Option<SystemTime>,
}

fn copied(rel: &str) -> bool {
    let top = rel.split('/').next().unwrap_or(rel);
    !DEFAULT_ONLY.contains(&top)
        && !NOT_COPIED.contains(&top)
        && !REBUILT.iter().any(|r| rel == *r || rel.starts_with(&format!("{r}/")))
}

/// Every file a move copies, relative to `root`.
fn list(root: &Path) -> io::Result<Vec<Entry>> {
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<Entry>) -> io::Result<()> {
        let entries = match fs::read_dir(dir) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        for e in entries {
            let e = e?;
            let name = e.file_name().to_string_lossy().into_owned();
            let rel = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
            if !copied(&rel) {
                continue;
            }
            let t = e.file_type()?;
            if t.is_dir() {
                walk(&e.path(), &rel, out)?;
            } else if t.is_file() {
                let m = e.metadata()?;
                out.push(Entry { rel, size: m.len(), modified: m.modified().ok() });
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(root, "", &mut out)?;
    Ok(out)
}

/// Bytes a move copies, the database included.
pub fn data_size(root: &Path) -> u64 {
    list(root).map(|l| l.iter().map(|e| e.size).sum()).unwrap_or(0)
        + ["", "-wal"].iter().filter_map(|s| fs::metadata(root.join(format!("{DB_NAME}{s}"))).ok()).map(|m| m.len()).sum::<u64>()
}

/// Same size and, within FAT's two seconds, the same modification time.
fn up_to_date(e: &Entry, dest: &Path) -> bool {
    let Ok(m) = fs::metadata(dest) else { return false };
    if m.len() != e.size {
        return false;
    }
    match (e.modified, m.modified().ok()) {
        (Some(a), Some(b)) => a.duration_since(b).or_else(|_| b.duration_since(a)).is_ok_and(|d| d.as_secs() < 2),
        _ => false,
    }
}

fn copy_file(src: &Path, dst: &Path, cancel: &dyn Fn() -> AppResult<()>, mut on_bytes: impl FnMut(u64)) -> AppResult<()> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut from = File::open(src)?;
    let meta = from.metadata()?;
    let mut to = File::create(dst)?;
    let mut buf = vec![0u8; CHUNK];
    let mut written = 0u64;
    loop {
        cancel()?;
        let n = from.read(&mut buf)?;
        if n == 0 {
            break;
        }
        to.write_all(&buf[..n])?;
        written += n as u64;
        on_bytes(n as u64);
    }
    to.sync_all()?;
    if let Ok(t) = meta.modified() {
        to.set_modified(t)?;
    }
    if written != meta.len() {
        return Err(AppError::Internal(format!("複製後的檔案大小不符：{}", dst.display())));
    }
    Ok(())
}

/// Makes `target` hold the same copied files as `source`: copies what is
/// missing or changed and removes files the source no longer has. `progress`
/// gets a fraction in 0..=1 of the bytes to copy.
fn sync(source: &Path, target: &Path, cancel: &dyn Fn() -> AppResult<()>, progress: &dyn Fn(f64)) -> AppResult<()> {
    fs::create_dir_all(target)?;
    let files = list(source)?;
    let todo: Vec<&Entry> = files.iter().filter(|e| !up_to_date(e, &target.join(&e.rel))).collect();
    let total = todo.iter().map(|e| e.size).sum::<u64>().max(1);
    let mut done = 0u64;
    for e in todo {
        copy_file(&source.join(&e.rel), &target.join(&e.rel), cancel, |n| {
            done += n;
            progress(done as f64 / total as f64);
        })?;
    }
    let keep: HashSet<&str> = files.iter().map(|e| e.rel.as_str()).collect();
    for stale in list(target)?.iter().filter(|e| !keep.contains(e.rel.as_str())) {
        let _ = fs::remove_file(target.join(&stale.rel));
    }
    Ok(())
}

// -- checking a target -------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MovePreview {
    pub target: String,
    /// What the move copies.
    pub bytes: u64,
    pub free_bytes: Option<u64>,
    /// Allowed, but the user should know (sync folders, network drives).
    pub warnings: Vec<String>,
}

fn empty_enough(dir: &Path) -> io::Result<bool> {
    for e in fs::read_dir(dir)? {
        let name = e?.file_name().to_string_lossy().into_owned();
        if !DEFAULT_ONLY.contains(&name.as_str()) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Checks that `target` can take the data now in `current`.
pub fn check_target(current: &Path, target: &Path) -> AppResult<MovePreview> {
    if !target.is_absolute() {
        return Err(invalid("請選擇完整的資料夾路徑"));
    }
    if same_path(target, current) {
        return Err(invalid("這已經是目前的資料位置"));
    }
    if inside(target, current) {
        return Err(invalid("不能選在目前的資料夾裡面"));
    }
    if inside(current, target) {
        return Err(invalid("不能選目前資料夾的上層資料夾，請選擇或建立一個空的資料夾"));
    }
    if system_folders().iter().any(|s| same_path(target, s) || inside(target, s)) {
        return Err(invalid("不能放在 Program Files 或 Windows 資料夾裡，請選擇其他位置"));
    }
    if target.exists() {
        if !target.is_dir() {
            return Err(invalid("選擇的位置不是資料夾"));
        }
        if !empty_enough(target)? {
            return Err(AppError::coded("TARGET_NOT_EMPTY", "請選擇空的資料夾，或在選擇時建立一個新資料夾"));
        }
    }
    let Some(base) = existing_ancestor(target) else {
        return Err(invalid("找不到這個磁碟，請確認磁碟已連接"));
    };
    // A real write: permissions, read-only media, a full drive.
    let probe = base.join(format!(".meeting-studio-write-test-{}", std::process::id()));
    fs::write(&probe, b"ok").map_err(|_| invalid("沒有權限寫入這個位置，請選擇其他資料夾"))?;
    let _ = fs::remove_file(&probe);

    let bytes = data_size(current);
    let free_bytes = crate::hardware::free_space(base);
    if let Some(free) = free_bytes.filter(|f| *f < bytes + HEADROOM_BYTES) {
        return Err(AppError::coded(
            "DISK_FULL",
            format!("空間不足：需要約 {:.1} GB，這個磁碟目前可用 {:.1} GB", (bytes + HEADROOM_BYTES) as f64 / 1e9, free as f64 / 1e9),
        ));
    }
    let mut warnings = Vec::new();
    if target.to_string_lossy().starts_with("\\\\") || crate::hardware::is_remote_drive(base) {
        warnings.push("這是網路磁碟。連線不穩或中斷時可能讀不到資料，也可能損壞資料庫，建議使用這台電腦的磁碟。".into());
    }
    if looks_synced(target) {
        warnings.push("這個位置看起來在雲端同步資料夾裡（OneDrive、Google 雲端硬碟、Dropbox 等）。同步程式可能鎖住或回復資料庫檔案而造成損壞，建議選擇不會同步的資料夾。".into());
    }
    Ok(MovePreview { target: target.display().to_string(), bytes, free_bytes, warnings })
}

// -- moving ------------------------------------------------------------------

/// Removes the app's data entries from `dir` (leaves anything else).
fn remove_data_entries(dir: &Path) -> AppResult<()> {
    for e in fs::read_dir(dir)? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        if !(DATA_ENTRIES.contains(&name.as_str()) || name.starts_with("pre-restore-")) {
            continue;
        }
        if e.file_type()?.is_dir() {
            fs::remove_dir_all(e.path())?;
        } else {
            fs::remove_file(e.path())?;
        }
    }
    Ok(())
}

/// Step one, run by the job: copy everything but the database and mark the
/// switch for the next start. A failed or cancelled copy is cleaned up.
pub fn copy_for_move(
    default_dir: &Path,
    current: &Path,
    target: &Path,
    cancel: &dyn Fn() -> AppResult<()>,
    progress: &dyn Fn(&str, f64),
) -> AppResult<()> {
    if pending_target(default_dir).is_some() {
        return Err(invalid("已經有一個等待重新啟動的搬移"));
    }
    progress("檢查新位置", 0.0);
    check_target(current, target)?;
    let created = !target.exists();
    let result = sync(current, target, cancel, &|f| progress("複製到新位置", f * 0.99)).and_then(|()| {
        let p = Pending { source: current.to_path_buf(), target: target.to_path_buf(), staged_at: chrono::Utc::now().to_rfc3339() };
        write_json(&default_dir.join(PENDING), &p)
    });
    if let Err(e) = result {
        let _ = if created { fs::remove_dir_all(target) } else { remove_data_entries(target).map_err(io::Error::other) };
        return Err(e);
    }
    progress("等待重新啟動", 1.0);
    Ok(())
}

pub fn pending_target(default_dir: &Path) -> Option<PathBuf> {
    read_json::<Pending>(&default_dir.join(PENDING)).ok().flatten().map(|p| p.target)
}

/// Drops a copied move the user decided against, with the copied files.
pub fn cancel_pending(default_dir: &Path) -> AppResult<()> {
    let Some(p) = read_json::<Pending>(&default_dir.join(PENDING))? else { return Ok(()) };
    fs::remove_file(default_dir.join(PENDING))?;
    if p.target.is_dir() {
        remove_data_entries(&p.target)?;
        if !same_path(&p.target, default_dir) {
            let _ = fs::remove_dir(&p.target); // only if nothing else is left
        }
    }
    Ok(())
}

/// What the last startup move did, for the app to tell the user once.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveResult {
    pub ok: bool,
    pub message: String,
    pub from: String,
    pub to: String,
}

fn write_database(source_db: &Path, target_db: &Path) -> AppResult<()> {
    for s in ["", "-wal", "-shm"] {
        let _ = fs::remove_file(PathBuf::from(format!("{}{s}", target_db.display())));
    }
    let result = (|| -> AppResult<()> {
        let c = rusqlite::Connection::open(source_db)?;
        c.execute("VACUUM INTO ?1", [target_db.to_string_lossy()])?;
        drop(c);
        let check = rusqlite::Connection::open_with_flags(target_db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let ok: String = check.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        if ok != "ok" {
            return Err(AppError::Internal("新位置的資料庫沒有通過完整性檢查".into()));
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(target_db);
    }
    result
}

/// Step two, at startup before the database is opened. Returns the folder to
/// use from now on (the old one when the move failed) and the outcome.
pub fn apply_pending_move(default_dir: &Path, current: &Path) -> Option<(PathBuf, MoveResult)> {
    let marker = default_dir.join(PENDING);
    let pending = match read_json::<Pending>(&marker) {
        Ok(Some(p)) => p,
        Ok(None) => return None,
        Err(e) => {
            tracing::error!("move marker unreadable: {e}");
            let _ = fs::remove_file(&marker);
            return None;
        }
    };
    let target = pending.target.clone();
    let outcome = (|| -> AppResult<()> {
        if !same_path(&pending.source, current) {
            return Err(invalid("資料位置在準備搬移後變過了，已取消這次搬移"));
        }
        if !target.is_dir() {
            return Err(invalid("找不到新的資料位置，請確認磁碟已連接"));
        }
        // Whatever changed after the copy (a new meeting, a recording).
        sync(current, &target, &|| Ok(()), &|_| {})?;
        write_database(&current.join(DB_NAME), &target.join(DB_NAME))?;
        write_json(&default_dir.join(POINTER), &Pointer { data_dir: target.clone(), previous: Some(current.to_path_buf()) })
    })();
    let _ = fs::remove_file(&marker);
    let (dir, result) = match outcome {
        Ok(()) => {
            tracing::info!("data moved");
            (target.clone(), MoveResult { ok: true, message: "資料已搬到新位置".into(), from: current.display().to_string(), to: target.display().to_string() })
        }
        Err(e) => {
            tracing::error!(code = e.code(), "data move failed: {e}");
            let _ = fs::remove_file(target.join(DB_NAME));
            (
                current.to_path_buf(),
                MoveResult {
                    ok: false,
                    message: format!("搬移沒有完成，繼續使用原本的位置：{e}"),
                    from: current.display().to_string(),
                    to: target.display().to_string(),
                },
            )
        }
    };
    let _ = write_json(&default_dir.join(RESULT), &result);
    Some((dir, result))
}

/// Reads and clears the outcome of the last startup move.
pub fn take_result(default_dir: &Path) -> Option<MoveResult> {
    let path = default_dir.join(RESULT);
    let r = read_json(&path).ok().flatten();
    let _ = fs::remove_file(&path);
    r
}

/// Deletes the data left in the folder the data was moved away from.
pub fn delete_previous(default_dir: &Path, current: &Path) -> AppResult<()> {
    let Some(mut pointer) = read_pointer(default_dir)? else { return Err(invalid("沒有舊位置的資料")) };
    let Some(previous) = pointer.previous.clone() else { return Err(invalid("沒有舊位置的資料")) };
    if same_path(&previous, current) || inside(current, &previous) {
        return Err(invalid("舊位置就是目前使用中的資料夾，不能刪除"));
    }
    if previous.is_dir() {
        remove_data_entries(&previous)?;
        if !same_path(&previous, default_dir) {
            let _ = fs::remove_dir(&previous);
        }
    }
    pointer.previous = None;
    write_json(&default_dir.join(POINTER), &pointer)
}

// -- recovery (the data folder is missing) -----------------------------------

/// Points at a folder the user picked that already holds the data (another
/// drive letter, a renamed folder).
pub fn use_existing(default_dir: &Path, dir: &Path) -> AppResult<()> {
    if !dir.join(DB_NAME).is_file() {
        return Err(invalid("這個資料夾裡沒有 Meeting Studio 的資料（找不到 meeting-studio.db）"));
    }
    write_json(&default_dir.join(POINTER), &Pointer { data_dir: dir.to_path_buf(), previous: None })
}

/// Goes back to the default folder, whatever is there.
pub fn use_default(default_dir: &Path) -> AppResult<()> {
    match fs::remove_file(default_dir.join(POINTER)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests;
