//! Where the app keeps its data. Everything lives under one data directory so
//! backup / restore can cover the database and its files together.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::error::{AppError, AppResult};

#[derive(Debug, Clone, Serialize)]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub database: PathBuf,
    pub meetings_dir: PathBuf,
    pub models_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub logs_dir: PathBuf,
}

impl AppPaths {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            database: data_dir.join("meeting-studio.db"),
            meetings_dir: data_dir.join("meetings"),
            models_dir: data_dir.join("models"),
            cache_dir: data_dir.join("cache"),
            logs_dir: data_dir.join("logs"),
            data_dir,
        }
    }

    pub fn ensure(&self) -> AppResult<()> {
        for d in [&self.data_dir, &self.meetings_dir, &self.models_dir, &self.cache_dir, &self.logs_dir] {
            std::fs::create_dir_all(d)?;
        }
        Ok(())
    }

    /// Resolve a path stored in the database (relative to the data dir) and
    /// refuse anything that would escape it.
    pub fn resolve_stored(&self, stored: &str) -> AppResult<PathBuf> {
        resolve_within(&self.data_dir, stored)
    }
}

pub fn resolve_within(root: &Path, rel: &str) -> AppResult<PathBuf> {
    let rel_path = Path::new(rel);
    if rel_path.is_absolute()
        || rel_path.components().any(|c| {
            matches!(c, std::path::Component::ParentDir | std::path::Component::Prefix(_) | std::path::Component::RootDir)
        })
    {
        return Err(AppError::InvalidInput("檔案路徑不合法".into()));
    }
    Ok(root.join(rel_path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_escaping_paths() {
        let root = Path::new("C:/data");
        assert!(resolve_within(root, "meetings/a/audio.flac").is_ok());
        assert!(resolve_within(root, "../secret").is_err());
        assert!(resolve_within(root, "meetings/../../x").is_err());
        assert!(resolve_within(root, "C:/Windows/system32").is_err());
        assert!(resolve_within(root, "/etc/passwd").is_err());
    }
}
