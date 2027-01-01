//! Error types returned by `marktiny-core`.

use std::path::PathBuf;

use thiserror::Error;

/// Errors that can occur when loading or validating a Markdown document.
#[derive(Debug, Error)]
pub enum CoreError {
    /// Underlying filesystem I/O failure while reading a document.
    #[error("failed to read document '{path}': {source}")]
    Io {
        /// Path that failed to open or read.
        path: PathBuf,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },
    /// Input bytes did not contain valid UTF-8.
    #[error("document contains invalid UTF-8 starting at byte offset {offset}")]
    InvalidUtf8 {
        /// Byte index where UTF-8 validation first failed.
        offset: usize,
    },
}
