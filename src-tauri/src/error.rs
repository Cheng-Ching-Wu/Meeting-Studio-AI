//! Errors crossing the IPC boundary carry a stable `code` for the UI and a
//! Traditional Chinese `message` that tells the user what to do. Internal
//! details go to the log, never to the message, and never contain
//! credentials or transcript text.

use serde::Serialize;

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("資料庫錯誤")]
    Database(#[from] rusqlite::Error),

    #[error("檔案存取失敗：{0}")]
    Io(#[from] std::io::Error),

    #[error("{0}")]
    InvalidInput(String),

    #[error("找不到{0}")]
    NotFound(String),

    #[error("資料庫版本（{found}）比此版應用程式支援的版本（{supported}）新，請更新應用程式後再開啟")]
    SchemaTooNew { found: i64, supported: i64 },

    #[error("{0}")]
    Internal(String),

    /// Raised by or about the AI engine; `code` comes from the engine
    /// protocol (docs/IPC_PROTOCOL.md) and `message` is already user-facing.
    #[error("{message}")]
    Engine { code: String, message: String },
}

impl AppError {
    pub fn code(&self) -> &str {
        match self {
            AppError::Database(_) => "DB_ERROR",
            AppError::Io(_) => "IO_ERROR",
            AppError::InvalidInput(_) => "INVALID_INPUT",
            AppError::NotFound(_) => "NOT_FOUND",
            AppError::SchemaTooNew { .. } => "DB_SCHEMA_TOO_NEW",
            AppError::Internal(_) => "INTERNAL",
            AppError::Engine { code, .. } => code,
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

pub type AppResult<T> = Result<T, AppError>;
