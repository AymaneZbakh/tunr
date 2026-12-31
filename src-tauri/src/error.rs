//! Application error type. Every fallible backend path returns [`AppResult`];
//! errors cross the IPC boundary as a typed, redacted [`IpcError`].

use serde::{Serialize, Serializer};
use ts_rs::TS;

use crate::logging::redact;

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("network error: {0}")]
    Network(#[from] reqwest::Error),
    #[error("secure storage error: {0}")]
    SecureStorage(#[from] keyring::Error),
    #[error("migration error: {0}")]
    Migration(String),
    #[error("playback engine unavailable: {0}")]
    PlayerUnavailable(String),
    #[error("playback error: {0}")]
    Playback(String),
    #[error("{0}")]
    Unauthorized(String),
    #[error("{0}")]
    Provider(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("operation cancelled")]
    Cancelled,
    #[error("internal error: {0}")]
    Internal(String),
}

pub type AppResult<T> = Result<T, AppError>;

/// Stable error category the frontend can branch on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ErrorKind {
    Database,
    Io,
    Serialization,
    Network,
    SecureStorage,
    Migration,
    PlayerUnavailable,
    Playback,
    Unauthorized,
    Provider,
    InvalidInput,
    Cancelled,
    Internal,
}

/// Shape of every rejected IPC call.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct IpcError {
    pub kind: ErrorKind,
    pub message: String,
}

impl AppError {
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::Database(_) => ErrorKind::Database,
            Self::Io(_) => ErrorKind::Io,
            Self::Serialization(_) => ErrorKind::Serialization,
            Self::Network(_) => ErrorKind::Network,
            Self::SecureStorage(_) => ErrorKind::SecureStorage,
            Self::Migration(_) => ErrorKind::Migration,
            Self::PlayerUnavailable(_) => ErrorKind::PlayerUnavailable,
            Self::Playback(_) => ErrorKind::Playback,
            Self::Unauthorized(_) => ErrorKind::Unauthorized,
            Self::Provider(_) => ErrorKind::Provider,
            Self::InvalidInput(_) => ErrorKind::InvalidInput,
            Self::Cancelled => ErrorKind::Cancelled,
            Self::Internal(_) => ErrorKind::Internal,
        }
    }

    pub fn to_ipc(&self) -> IpcError {
        IpcError { kind: self.kind(), message: redact(&self.to_string()) }
    }
}

impl Serialize for AppError {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_ipc().serialize(serializer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_as_redacted_ipc_error() {
        let err = AppError::Playback("failed to open http://bob:hunter2@example.com/live/bob/hunter2/1.ts".into());
        let json = serde_json::to_value(&err).unwrap();
        assert_eq!(json["kind"], "playback");
        let msg = json["message"].as_str().unwrap();
        assert!(!msg.contains("hunter2"), "secret leaked: {msg}");
    }
}
