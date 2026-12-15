//! First-run installation of the AI engine (installed app only).
//!
//! The installer ships the engine's project (`pyproject.toml`, `uv.lock`,
//! `src/`) and `uv.exe` as resources, not Python itself: PyTorch with CUDA
//! makes the environment 7–8 GB. Setup copies the project into the data
//! folder and runs `uv sync --frozen`, which downloads a managed Python and
//! exactly the locked packages. Downloads land in uv's cache inside the same
//! folder, so a cancelled or failed setup continues where it stopped.
//!
//! ```text
//! <data>/engine/
//!   project/            copy of the bundled project; .venv inside
//!   python/             managed Python (UV_PYTHON_INSTALL_DIR)
//!   uv-cache/           downloads (UV_CACHE_DIR)
//!   installed.json      fingerprint of the project that was synced
//! ```
//!
//! The fingerprint covers the lock file and the engine source. When an app
//! update ships a different one, the engine counts as not installed until
//! setup runs again (fast: only what changed is downloaded).

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use sha2::{Digest, Sha256};

use super::{EngineManager, Launch};
use crate::error::{AppError, AppResult};

/// Rough size of the finished environment (Python, PyTorch with CUDA, the
/// rest), for the progress bar and the disk check.
pub const EXPECTED_BYTES: u64 = 8_000_000_000;
/// Free space required before starting: the environment plus headroom.
const REQUIRED_FREE_BYTES: u64 = 10_000_000_000;
pub const MARKER: &str = "installed.json";
/// Lines of uv's error output kept for the log.
const ERROR_LINES: usize = 20;

/// The engine files the installer ships, under the resource folder.
#[derive(Debug, Clone)]
pub struct Bundle {
    /// `pyproject.toml`, `uv.lock`, `src/`.
    pub project: PathBuf,
    pub uv: PathBuf,
}

impl Bundle {
    pub fn find(resource_dir: &Path) -> Option<Self> {
        let b = Self { project: resource_dir.join("engine"), uv: resource_dir.join("uv").join("uv.exe") };
        (b.project.join("uv.lock").is_file() && b.uv.is_file()).then_some(b)
    }
}

/// Files that make up the engine project, relative to its folder, sorted.
fn project_files(project: &Path) -> AppResult<Vec<PathBuf>> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> AppResult<()> {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let name = entry.file_name();
            if name == "__pycache__" || name == ".venv" {
                continue;
            }
            if entry.file_type()?.is_dir() {
                walk(root, &path, out)?;
            } else if let Ok(rel) = path.strip_prefix(root) {
                out.push(rel.to_path_buf());
            }
        }
        Ok(())
    }
    let mut out = vec![PathBuf::from("pyproject.toml"), PathBuf::from("uv.lock")];
    walk(project, &project.join("src"), &mut out)?;
    out.sort();
    Ok(out)
}

/// sha256 over the project's file names and contents.
pub fn fingerprint(project: &Path) -> AppResult<String> {
    let mut h = Sha256::new();
    for rel in project_files(project)? {
        h.update(rel.to_string_lossy().replace('\\', "/").as_bytes());
        h.update([0]);
        h.update(std::fs::read(project.join(&rel))?);
        h.update([0]);
    }
    Ok(hex::encode(h.finalize()))
}

pub fn python_path(root: &Path) -> PathBuf {
    root.join("project").join(".venv").join("Scripts").join("python.exe")
}

/// The installed engine's Python, if it matches the bundled project.
pub fn installed_python(root: &Path, bundle: &Bundle) -> Result<PathBuf, String> {
    let python = python_path(root);
    if !python.is_file() {
        return Err("AI 引擎尚未安裝。請到「模型管理」或首次設定的「AI 引擎」步驟安裝（需下載約 3–4 GB）。".into());
    }
    let marker: Option<serde_json::Value> =
        std::fs::read(root.join(MARKER)).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let installed = marker.as_ref().and_then(|m| m.get("fingerprint")).and_then(|f| f.as_str());
    match fingerprint(&bundle.project) {
        Ok(f) if installed == Some(f.as_str()) => Ok(python),
        Ok(_) => Err("應用程式已更新，AI 引擎也需要更新。請到「模型管理」按「安裝 AI 引擎」（只會下載有變動的部分）。".into()),
        Err(e) => Err(format!("無法讀取安裝檔內的 AI 引擎：{e}")),
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum SetupState {
    /// Nothing to do, or not started.
    #[serde(rename_all = "camelCase")]
    Idle { available: bool },
    #[serde(rename_all = "camelCase")]
    Running { stage: String, bytes: u64, expected_bytes: u64 },
    #[serde(rename_all = "camelCase")]
    Failed { code: String, message: String },
    Done,
}

pub type SetupListener = Box<dyn Fn(&SetupState) + Send + Sync>;

pub struct EngineSetup {
    bundle: Option<Bundle>,
    root: PathBuf,
    launch: Launch,
    engine: Arc<EngineManager>,
    state: Mutex<SetupState>,
    cancel: Arc<AtomicBool>,
    listener: SetupListener,
}

fn dir_size(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => dir_size(&e.path()),
            Ok(_) => e.metadata().map(|m| m.len()).unwrap_or(0),
            Err(_) => 0,
        })
        .sum()
}

fn copy_project(from: &Path, to: &Path) -> AppResult<()> {
    // Old sources go; the environment (.venv) stays so sync only updates it.
    match std::fs::remove_dir_all(to.join("src")) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    for rel in project_files(from)? {
        let dst = to.join(&rel);
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(from.join(&rel), dst)?;
    }
    Ok(())
}

impl EngineSetup {
    /// `launch` is the engine launch to use once installed (its `python` is
    /// replaced by the installed one).
    pub fn new(
        bundle: Option<Bundle>,
        root: PathBuf,
        launch: Launch,
        engine: Arc<EngineManager>,
        listener: SetupListener,
    ) -> Arc<Self> {
        let available = bundle.is_some();
        Arc::new(Self {
            bundle,
            root,
            launch,
            engine,
            state: Mutex::new(SetupState::Idle { available }),
            cancel: Arc::new(AtomicBool::new(false)),
            listener,
        })
    }

    pub fn state(&self) -> SetupState {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set(&self, s: SetupState) {
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = s.clone();
        (self.listener)(&s);
    }

    /// Start installing in the background. Errors only for "cannot start".
    pub fn start(self: &Arc<Self>) -> AppResult<()> {
        let Some(bundle) = self.bundle.clone() else {
            return Err(AppError::coded("ENGINE_SETUP_UNAVAILABLE", "這個版本沒有附 AI 引擎安裝檔（開發版請在 engine 資料夾執行 uv sync）"));
        };
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if matches!(*st, SetupState::Running { .. }) {
                return Ok(());
            }
            *st = SetupState::Running { stage: "prepare".into(), bytes: 0, expected_bytes: EXPECTED_BYTES };
        }
        self.cancel.store(false, Ordering::Relaxed);
        let me = self.clone();
        std::thread::Builder::new().name("engine-setup".into()).spawn(move || {
            let result = me.run(&bundle);
            match result {
                Ok(()) => me.set(SetupState::Done),
                Err(e) if e.code() == "CANCELLED" => me.set(SetupState::Idle { available: true }),
                Err(e) => {
                    tracing::warn!(code = e.code(), "engine setup failed: {e}");
                    me.set(SetupState::Failed { code: e.code().to_string(), message: e.to_string() });
                }
            }
        })?;
        Ok(())
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    fn run(&self, bundle: &Bundle) -> AppResult<()> {
        std::fs::create_dir_all(&self.root)?;
        if let Some(free) = crate::hardware::free_space(&self.root) {
            let have = dir_size(&self.root);
            if free + have < REQUIRED_FREE_BYTES {
                return Err(AppError::coded(
                    "DISK_FULL",
                    format!(
                        "磁碟空間不足：安裝 AI 引擎需要約 {:.0} GB，目前可用 {:.1} GB",
                        REQUIRED_FREE_BYTES as f64 / 1e9,
                        free as f64 / 1e9
                    ),
                ));
            }
        }
        // The engine must not hold files that sync replaces.
        self.engine.stop();
        let project = self.root.join("project");
        copy_project(&bundle.project, &project)?;
        let print = fingerprint(&project)?;

        let mut cmd = Command::new(&bundle.uv);
        cmd.args(["sync", "--frozen", "--no-dev", "--managed-python", "--no-progress"])
            .current_dir(&project);
        // Only our settings: a user's uv or pip variables (another index, a
        // system Python) must not change what gets installed.
        for (key, _) in std::env::vars_os() {
            let k = key.to_string_lossy().to_ascii_uppercase();
            if k.starts_with("UV_") || k.starts_with("PIP_") || k == "VIRTUAL_ENV" || k.starts_with("PYTHON") {
                cmd.env_remove(&key);
            }
        }
        cmd.env("UV_CACHE_DIR", self.root.join("uv-cache"))
            .env("UV_PYTHON_INSTALL_DIR", self.root.join("python"))
            .env("UV_PROJECT_ENVIRONMENT", project.join(".venv"))
            .env("UV_NO_CONFIG", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn()?;
        let mut stderr = child.stderr.take().ok_or_else(|| AppError::Internal("無法讀取 uv 輸出".into()))?;
        let tail = std::thread::spawn(move || {
            let mut text = String::new();
            let _ = stderr.read_to_string(&mut text);
            let lines: Vec<String> = BufReader::new(text.as_bytes()).lines().map_while(Result::ok).collect();
            lines[lines.len().saturating_sub(ERROR_LINES)..].join("\n")
        });

        let started = Instant::now();
        let status = loop {
            if self.cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(crate::jobs::cancelled());
            }
            if let Some(status) = child.try_wait()? {
                break status;
            }
            let bytes = dir_size(&self.root.join("uv-cache")) + dir_size(&self.root.join("python"));
            self.set(SetupState::Running { stage: "download".into(), bytes, expected_bytes: EXPECTED_BYTES });
            std::thread::sleep(Duration::from_secs(1));
        };
        let errors = tail.join().unwrap_or_default();
        if !status.success() {
            // uv names packages and URLs, not user data.
            tracing::warn!(code = status.code(), "uv sync failed:\n{errors}");
            if crate::hardware::free_space(&self.root).is_some_and(|free| free < 200_000_000) {
                return Err(AppError::disk_full());
            }
            return Err(AppError::coded(
                "ENGINE_SETUP_FAILED",
                "AI 引擎下載或安裝失敗，請確認網路連線後重試；已下載的部分會保留。詳細資訊已寫入記錄檔",
            ));
        }
        tracing::info!(seconds = started.elapsed().as_secs(), "engine environment synced");

        self.set(SetupState::Running { stage: "verify".into(), bytes: EXPECTED_BYTES, expected_bytes: EXPECTED_BYTES });
        let python = python_path(&self.root);
        if !python.is_file() {
            return Err(AppError::coded("ENGINE_SETUP_FAILED", "AI 引擎安裝後找不到 Python，請重試"));
        }
        std::fs::write(self.root.join(MARKER), serde_json::json!({ "fingerprint": print }).to_string())?;
        self.engine.set_launch(Ok(Launch { python, ..self.launch.clone() }));
        // The window gets the engine state from the engine itself.
        let engine = self.engine.clone();
        std::thread::spawn(move || {
            if let Err(e) = engine.start() {
                tracing::warn!(code = e.code(), "engine did not start after setup: {e}");
            }
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(dir: &Path) {
        std::fs::create_dir_all(dir.join("src/meeting_engine/__pycache__")).unwrap();
        std::fs::write(dir.join("pyproject.toml"), "[project]").unwrap();
        std::fs::write(dir.join("uv.lock"), "version = 1").unwrap();
        std::fs::write(dir.join("src/meeting_engine/__init__.py"), "").unwrap();
        std::fs::write(dir.join("src/meeting_engine/__pycache__/x.pyc"), "junk").unwrap();
    }

    #[test]
    fn the_fingerprint_follows_lock_and_sources_only() {
        let d = tempfile::tempdir().unwrap();
        project(d.path());
        let a = fingerprint(d.path()).unwrap();
        std::fs::write(d.path().join("src/meeting_engine/__pycache__/x.pyc"), "other").unwrap();
        assert_eq!(fingerprint(d.path()).unwrap(), a, "caches do not count");
        std::fs::write(d.path().join("src/meeting_engine/__init__.py"), "x = 1").unwrap();
        assert_ne!(fingerprint(d.path()).unwrap(), a);
    }

    #[test]
    fn copies_replace_old_sources_and_keep_the_environment() {
        let d = tempfile::tempdir().unwrap();
        let (from, to) = (d.path().join("bundle"), d.path().join("project"));
        project(&from);
        std::fs::create_dir_all(to.join("src/stale")).unwrap();
        std::fs::write(to.join("src/stale/old.py"), "").unwrap();
        std::fs::create_dir_all(to.join(".venv")).unwrap();
        copy_project(&from, &to).unwrap();
        assert!(!to.join("src/stale").exists());
        assert!(to.join(".venv").exists());
        assert!(!to.join("src/meeting_engine/__pycache__").exists());
        assert_eq!(fingerprint(&from).unwrap(), fingerprint(&to).unwrap());
    }

    #[test]
    fn an_outdated_install_is_not_used() {
        let d = tempfile::tempdir().unwrap();
        let (bundle_dir, root) = (d.path().join("res"), d.path().join("engine"));
        project(&bundle_dir.join("engine"));
        std::fs::create_dir_all(bundle_dir.join("uv")).unwrap();
        std::fs::write(bundle_dir.join("uv/uv.exe"), "").unwrap();
        let bundle = Bundle::find(&bundle_dir).unwrap();
        assert!(installed_python(&root, &bundle).unwrap_err().contains("尚未安裝"));

        let python = python_path(&root);
        std::fs::create_dir_all(python.parent().unwrap()).unwrap();
        std::fs::write(&python, "").unwrap();
        assert!(installed_python(&root, &bundle).unwrap_err().contains("需要更新"));
        let print = fingerprint(&bundle.project).unwrap();
        std::fs::write(root.join(MARKER), serde_json::json!({ "fingerprint": print }).to_string()).unwrap();
        assert_eq!(installed_python(&root, &bundle).unwrap(), python);
    }
}
