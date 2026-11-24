//! Error type for `rdaw-ml`. Messages are written for both humans and LLM
//! tool callers: they say what went wrong and how to fix it.

use std::fmt;
use std::path::PathBuf;

/// Errors from model manifest lookup, download/verify, and ONNX Runtime.
#[derive(Debug)]
pub enum MlError {
    /// `models.toml` has no model with this name.
    UnknownModel {
        /// The name the caller passed.
        name: String,
        /// Valid model names, for the error message.
        available: Vec<String>,
    },
    /// The model exists in the manifest but its files are not all on disk.
    ModelNotDownloaded {
        /// The model name.
        name: String,
    },
    /// An expected model file is missing at a path the caller gave.
    ModelFileMissing {
        /// The missing file.
        path: PathBuf,
    },
    /// HTTP download failed.
    Download {
        /// Manifest-relative file path being fetched.
        path: String,
        /// URL fetched.
        url: String,
        /// Underlying error text.
        message: String,
    },
    /// Filesystem error while writing/verifying a download.
    Io {
        /// File involved.
        path: PathBuf,
        /// Underlying error.
        source: std::io::Error,
    },
    /// The server sent more bytes for a file than the manifest's pinned
    /// `size`; the download is cut off before writing the excess.
    FileTooLarge {
        /// Manifest-relative file path.
        path: String,
        /// Expected size from `models.toml`.
        expected_bytes: u64,
        /// Bytes received when the cap tripped.
        received_bytes: u64,
    },
    /// Downloaded bytes did not match the manifest SHA-256.
    HashMismatch {
        /// Manifest-relative file path.
        path: String,
        /// Hash from `models.toml`.
        expected: String,
        /// Hash of the downloaded bytes.
        actual: String,
    },
    /// The caller's cancel flag was set mid-download.
    Cancelled,
    /// The caller passed an unusable input (empty clip, empty text, NaN
    /// samples, ...). The message says what input is expected.
    InvalidInput {
        /// What was wrong and what to pass instead.
        message: String,
    },
    /// `tokenizer.json` failed to load or encode text.
    Tokenizer {
        /// Tokenizer file involved.
        path: PathBuf,
        /// Underlying error text.
        message: String,
    },
    /// ONNX Runtime itself is missing or failed to initialize — an
    /// environment problem, never a corrupt model file. Kept distinct
    /// from [`MlError::Ort`] so callers can tell "fix the runtime" from
    /// "the model may be bad".
    RuntimeUnavailable {
        /// What went wrong and how to install/point at the runtime.
        message: String,
    },
    /// ONNX Runtime error (session or model load — a corrupt file lands
    /// here too).
    Ort(String),
    /// Embedding-index build failed in a way that is not I/O or cancel
    /// (e.g. the background worker panicked).
    Index {
        /// What happened and what to do.
        message: String,
    },
}

impl fmt::Display for MlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownModel { name, available } => write!(
                f,
                "unknown model \"{name}\". Available: {}",
                available.join(", ")
            ),
            Self::ModelNotDownloaded { name } => write!(
                f,
                "model \"{name}\" is not downloaded. Run download_model {{\"name\":\"{name}\"}} or scripts/fetch-models.sh"
            ),
            Self::ModelFileMissing { path } => write!(
                f,
                "model file not found: {}. If it belongs to a manifest model, download it with download_model or scripts/fetch-models.sh; otherwise check the path",
                path.display()
            ),
            Self::Download {
                path,
                url,
                message,
            } => write!(
                f,
                "failed to download \"{path}\" from {url}: {message}. Check the network connection and retry"
            ),
            Self::Io { path, source } => {
                write!(f, "I/O error on {}: {source}", path.display())
            }
            Self::FileTooLarge {
                path,
                expected_bytes,
                received_bytes,
            } => write!(
                f,
                "download of \"{path}\" exceeded the manifest size of {expected_bytes} bytes (stopped at {received_bytes}); the partial file was deleted — the server sent the wrong file, retry download_model"
            ),
            Self::HashMismatch {
                path,
                expected,
                actual,
            } => write!(
                f,
                "hash mismatch for \"{path}\": expected sha256 {expected}, got {actual}. The partial file was deleted; retry the download"
            ),
            Self::Cancelled => write!(f, "download cancelled"),
            Self::InvalidInput { message } => write!(f, "invalid input: {message}"),
            Self::Tokenizer { path, message } => {
                write!(f, "tokenizer error on {}: {message}", path.display())
            }
            Self::RuntimeUnavailable { message } => {
                write!(f, "onnx runtime error: {message}")
            }
            Self::Ort(message) => write!(f, "onnx runtime error: {message}"),
            Self::Index { message } => write!(f, "index error: {message}"),
        }
    }
}

impl std::error::Error for MlError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}
