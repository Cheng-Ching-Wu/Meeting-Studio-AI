//! Errors crossing the IPC boundary carry a stable `code` for the UI and a
//! Traditional Chinese `message` that tells the user what to do. Internal
//! details go to the log, never to the message, and never contain
//! credentials or transcript text.

use serde::Serialize;

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("{}", if db_full(.0) { DISK_FULL_MESSAGE } else { "資料庫錯誤" })]
    Database(#[from] rusqlite::Error),

    #[error("{}", io_message(.0))]
    Io(#[from] std::io::Error),

    #[error("{0}")]
    InvalidInput(String),

    #[error("找不到{0}")]
    NotFound(String),

    #[error("資料庫版本（{found}）比此版應用程式支援的版本（{supported}）新，請更新應用程式後再開啟")]
    SchemaTooNew { found: i64, supported: i64 },

    #[error("{0}")]
    Internal(String),

    /// A failure with its own stable code (AI engine, model downloads,
    /// credentials). `message` is already user-facing.
    #[error("{message}")]
    Coded { code: String, message: String },
}

pub const DISK_FULL_MESSAGE: &str = "磁碟空間不足，請清出空間後再試一次";

/// ERROR_DISK_FULL (112) and ERROR_HANDLE_DISK_FULL (39) on Windows.
pub fn io_full(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::StorageFull || matches!(e.raw_os_error(), Some(112 | 39))
}

fn db_full(e: &rusqlite::Error) -> bool {
    e.sqlite_error_code() == Some(rusqlite::ErrorCode::DiskFull)
}

fn io_message(e: &std::io::Error) -> String {
    if io_full(e) { DISK_FULL_MESSAGE.to_string() } else { format!("檔案存取失敗：{e}") }
}

impl AppError {
    /// Out of disk space, the way any part of the app may hit it.
    pub fn disk_full() -> Self {
        AppError::coded("DISK_FULL", DISK_FULL_MESSAGE)
    }

    pub fn code(&self) -> &str {
        match self {
            AppError::Database(e) if db_full(e) => "DISK_FULL",
            AppError::Database(_) => "DB_ERROR",
            AppError::Io(e) if io_full(e) => "DISK_FULL",
            AppError::Io(_) => "IO_ERROR",
            AppError::InvalidInput(_) => "INVALID_INPUT",
            AppError::NotFound(_) => "NOT_FOUND",
            AppError::SchemaTooNew { .. } => "DB_SCHEMA_TOO_NEW",
            AppError::Internal(_) => "INTERNAL",
            AppError::Coded { code, .. } => code,
        }
    }
}

#[derive(Serialize)]
struct WireError<'a> {
    code: &'a str,
    message: String,
}

impl Serialize for AppError {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        tracing::warn!(code = self.code(), detail = ?self, "command failed");
        WireError { code: self.code(), message: self.to_string() }.serialize(s)
    }
}

impl AppError {
    pub fn coded(code: &str, message: impl Into<String>) -> Self {
        AppError::Coded { code: code.to_string(), message: message.into() }
    }
}

pub type AppResult<T> = Result<T, AppError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_disk_is_named_wherever_it_comes_from() {
        let io = AppError::from(std::io::Error::from_raw_os_error(112));
        assert_eq!((io.code(), io.to_string().as_str()), ("DISK_FULL", DISK_FULL_MESSAGE));
        assert_eq!(AppError::from(std::io::Error::from(std::io::ErrorKind::StorageFull)).code(), "DISK_FULL");
        let db = AppError::from(rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_FULL), None));
        assert_eq!((db.code(), db.to_string().as_str()), ("DISK_FULL", DISK_FULL_MESSAGE));
        let other = AppError::from(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        assert_eq!(other.code(), "IO_ERROR");
        assert!(other.to_string().starts_with("檔案存取失敗"));
    }
}
