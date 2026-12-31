use std::path::PathBuf;
use thiserror::Error;

/// Unified error type for mobi operations.
#[derive(Debug, Error)]
pub enum MobiError {
    #[error("file does not exist: {0}")]
    FileNotFound(PathBuf),

    #[error("path is not a file: {0}")]
    NotAFile(PathBuf),

    #[error("cannot read file {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to open PDF document '{path}': {message}")]
    PdfOpen { path: PathBuf, message: String },

    #[error("PDF error: {0}")]
    Pdf(String),

    #[error("page index {0} is out of range")]
    PageOutOfRange(usize),

    #[error("invalid keybinding configuration: {0}")]
    KeybindConfig(String),

    #[error("bookmark storage error: {0}")]
    BookmarkStorage(String),

    #[error("file watcher error: {0}")]
    Watcher(String),

    #[error("internal worker error: {0}")]
    Internal(String),

    #[error("{0}")]
    Startup(String),
}

impl serde::Serialize for MobiError {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

pub type Result<T> = std::result::Result<T, MobiError>;
