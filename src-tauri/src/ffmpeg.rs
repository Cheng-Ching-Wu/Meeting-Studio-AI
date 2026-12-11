//! Finding FFmpeg. Audio is decoded with the FFmpeg command-line tools
//! (Phase 0 4.5), so all that matters is a working `ffmpeg.exe` and
//! `ffprobe.exe` side by side. Nothing here downloads anything.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FfmpegSource {
    /// `MEETING_STUDIO_FFMPEG_DIR`.
    Override,
    /// Shipped with the installer.
    Bundled,
    /// The repository's `.tools/ffmpeg` (debug builds only).
    Development,
    /// Found on `PATH`.
    SystemPath,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum FfmpegStatus {
    #[serde(rename_all = "camelCase")]
    Ready { version: String, dir: String, source: FfmpegSource },
    #[serde(rename_all = "camelCase")]
    NotFound { message: String },
    /// Found, but it does not run.
    #[serde(rename_all = "camelCase")]
    Broken { dir: String, source: FfmpegSource, message: String },
}

fn has_tools(dir: &Path) -> bool {
    dir.join("ffmpeg.exe").is_file() && dir.join("ffprobe.exe").is_file()
}

/// Folders to look in, best first.
fn candidates(resource_dir: Option<&Path>) -> Vec<(PathBuf, FfmpegSource)> {
    let mut out = Vec::new();
    if let Some(dir) = std::env::var_os("MEETING_STUDIO_FFMPEG_DIR") {
        out.push((PathBuf::from(dir), FfmpegSource::Override));
    }
    if let Some(res) = resource_dir {
        out.push((res.join("ffmpeg"), FfmpegSource::Bundled));
    }
    if cfg!(debug_assertions) {
        // .tools/ffmpeg/<release name>/bin
        let tools = Path::new(env!("CARGO_MANIFEST_DIR")).join("../.tools/ffmpeg");
        if let Ok(entries) = std::fs::read_dir(&tools) {
            let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path().join("bin")).collect();
            dirs.sort();
            out.extend(dirs.into_iter().rev().map(|d| (d, FfmpegSource::Development)));
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        out.extend(std::env::split_paths(&path).map(|d| (d, FfmpegSource::SystemPath)));
    }
    out
}

pub fn locate(resource_dir: Option<&Path>) -> Option<(PathBuf, FfmpegSource)> {
    candidates(resource_dir).into_iter().find(|(dir, _)| has_tools(dir)).map(|(dir, src)| {
        let dir = std::path::absolute(&dir).unwrap_or(dir);
        (dir, src)
    })
}

fn command(exe: &Path) -> Command {
    let mut cmd = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// "ffmpeg version n8.1.4-20-g... Copyright (c) ..." → "n8.1.4-20-g...".
pub fn parse_version(first_line: &str) -> Option<String> {
    let rest = first_line.split_once(" version ")?.1;
    let v = rest.split_whitespace().next()?;
    (!v.is_empty()).then(|| v.to_string())
}

fn run_version(exe: &Path) -> Result<String, String> {
    let out = command(exe).args(["-hide_banner", "-version"]).output().map_err(|e| format!("無法執行：{e}"))?;
    if !out.status.success() {
        return Err(format!("執行失敗（結束代碼 {}）", out.status.code().unwrap_or(-1)));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    parse_version(text.lines().next().unwrap_or_default()).ok_or_else(|| "無法讀取版本".to_string())
}

/// Locate FFmpeg and check that both tools actually run.
pub fn status(resource_dir: Option<&Path>) -> FfmpegStatus {
    let Some((dir, source)) = locate(resource_dir) else {
        return FfmpegStatus::NotFound { message: "找不到 FFmpeg（需要 ffmpeg.exe 與 ffprobe.exe）".into() };
    };
    let shown = dir.display().to_string();
    let checked = run_version(&dir.join("ffmpeg.exe")).and_then(|v| run_version(&dir.join("ffprobe.exe")).map(|_| v));
    match checked {
        Ok(version) => FfmpegStatus::Ready { version, dir: shown, source },
        Err(message) => {
            tracing::warn!(?source, "ffmpeg found but does not run: {message}");
            FfmpegStatus::Broken { dir: shown, source, message }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_line() {
        assert_eq!(
            parse_version("ffmpeg version n8.1-latest-win64-lgpl-shared-8.1 Copyright (c) 2000-2025").as_deref(),
            Some("n8.1-latest-win64-lgpl-shared-8.1")
        );
        assert_eq!(parse_version("ffprobe version 7.1 Copyright").as_deref(), Some("7.1"));
        assert_eq!(parse_version("garbage"), None);
    }

    #[test]
    fn needs_both_tools() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!has_tools(dir.path()));
        std::fs::write(dir.path().join("ffmpeg.exe"), b"").unwrap();
        assert!(!has_tools(dir.path()));
        std::fs::write(dir.path().join("ffprobe.exe"), b"").unwrap();
        assert!(has_tools(dir.path()));
    }

    /// In a debug build on a machine with `.tools/ffmpeg`, the real tools run.
    #[test]
    fn development_copy_runs_if_present() {
        if let Some((_, FfmpegSource::Development)) = locate(None) {
            assert!(matches!(status(None), FfmpegStatus::Ready { .. }));
        }
    }
}
