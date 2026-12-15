//! How to start the engine process: which Python, with which environment.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Environment set for the engine on top of what it sets itself
/// (engine/src/meeting_engine/privacy.py): defence in depth for privacy.
const ENGINE_ENV: &[(&str, &str)] = &[
    ("PYANNOTE_METRICS_ENABLED", "false"),
    ("HF_HUB_DISABLE_TELEMETRY", "1"),
    ("HF_HUB_OFFLINE", "1"),
    ("TRANSFORMERS_OFFLINE", "1"),
    ("DO_NOT_TRACK", "1"),
    ("CUDA_DEVICE_ORDER", "PCI_BUS_ID"),
    ("PYTHONUNBUFFERED", "1"),
    ("PYTHONIOENCODING", "utf-8"),
    ("PYTHONUTF8", "1"),
];

/// Never let the engine inherit these from the user's environment.
const STRIPPED_ENV: &[&str] =
    &["HF_TOKEN", "HUGGING_FACE_HUB_TOKEN", "PYTHONPATH", "PYTHONHOME", "PYTHONSTARTUP", "VIRTUAL_ENV"];

#[derive(Debug, Clone)]
pub struct Launch {
    pub python: PathBuf,
    pub models_dir: PathBuf,
    /// The only folder the engine may write to (a meeting's work files).
    pub meetings_dir: PathBuf,
    pub cache_dir: PathBuf,
}

impl Launch {
    /// Find the engine runtime.
    ///
    /// 1. `MEETING_STUDIO_ENGINE_PYTHON`: explicit override (development).
    /// 2. Debug builds: the repository's `engine/.venv` (created by `uv sync`).
    /// 3. Installed app: the environment first-run setup created
    ///    (`installed`, see [`super::setup`]); its error explains what to do.
    pub fn resolve(
        installed: Option<Result<PathBuf, String>>,
        models_dir: PathBuf,
        meetings_dir: PathBuf,
        cache_dir: PathBuf,
    ) -> Result<Self, String> {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(p) = std::env::var_os("MEETING_STUDIO_ENGINE_PYTHON") {
            candidates.push(PathBuf::from(p));
        }
        if cfg!(debug_assertions) {
            candidates.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../engine/.venv/Scripts/python.exe"));
        }
        let mut installed_err = None;
        match installed {
            Some(Ok(p)) => candidates.push(p),
            Some(Err(e)) => installed_err = Some(e),
            None => {}
        }
        match candidates.into_iter().find(|p| p.is_file()) {
            Some(python) => {
                let python = std::path::absolute(&python).unwrap_or(python);
                tracing::info!(python = %python.display(), "engine runtime found");
                Ok(Self { python, models_dir, meetings_dir, cache_dir })
            }
            None if installed_err.is_some() => Err(installed_err.unwrap_or_default()),
            None => Err(if cfg!(debug_assertions) {
                "找不到 AI 引擎執行環境。開發環境請在 engine 資料夾執行 uv sync。".to_string()
            } else {
                "找不到 AI 引擎執行環境，請重新安裝應用程式。".to_string()
            }),
        }
    }

    pub fn command(&self) -> Command {
        let mut cmd = Command::new(&self.python);
        // -I: isolated mode (ignore PYTHON* variables, user site-packages and
        // the current directory), so only the bundled environment is used.
        cmd.args(["-I", "-m", "meeting_engine"])
            .current_dir(&self.cache_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for key in STRIPPED_ENV {
            cmd.env_remove(key);
        }
        cmd.envs(ENGINE_ENV.iter().copied())
            .env("HF_HOME", self.models_dir.join("huggingface"))
            .env("TORCH_HOME", self.models_dir.join("torch"))
            .env("MEETING_ENGINE_MODELS_DIR", &self.models_dir)
            .env("MEETING_ENGINE_MEETINGS_DIR", &self.meetings_dir)
            .env("MEETING_ENGINE_CACHE_DIR", &self.cache_dir);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        cmd
    }
}
