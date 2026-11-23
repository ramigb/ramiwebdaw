//! RamiWebDAW local ML: ONNX runtime, model download/verify, CLAP, Demucs,
//! Basic Pitch, embedding index.

mod basic_pitch;
mod clap;
mod demucs;
mod download;
mod drums;
mod error;
mod index;
mod manifest;
mod runtime;

use std::path::PathBuf;

pub use basic_pitch::{
    BasicPitch, NoteEvent, TranscribeOptions, AUDIO_N_SAMPLES, BASIC_PITCH_SR, FFT_HOP,
};
pub use clap::{cosine, Clap, EMBED_DIM};
#[doc(hidden)]
pub use clap::{
    log_mel_features, mel_filter_edges, pad_to_max_len, CLAP_FRAMES, CLAP_MELS, MAX_SAMPLES,
};
pub use demucs::{resample_linear, Demucs, DEMUCS_SR, SEGMENT, STEMS};
pub use download::{download_files, download_model, model_path, model_ready, FileOpener, Progress};
pub use drums::{zero_shot_drum_scores, DrumPrompts, CLAP_DRUM_MARGIN, DRUM_PROMPTS};
pub use error::MlError;
pub use index::{
    index_dir, index_file_for, spawn_index, Embedder, FolderIndex, IndexJob, IndexProgress,
};
pub use manifest::{model, models, Model, ModelFile};
pub use runtime::{runtime_available, session};

/// Returns this crate's package name.
pub fn crate_name() -> &'static str {
    "rdaw-ml"
}

/// Directory where downloaded models live: `$RDAW_MODELS_DIR` if set, else
/// `%APPDATA%\ramiwebdaw\models` on Windows or
/// `$XDG_DATA_HOME/ramiwebdaw/models` (defaulting `XDG_DATA_HOME` to
/// `$HOME/.local/share`) elsewhere. Same defaults as
/// `scripts/fetch-models.sh`.
pub fn models_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("RDAW_MODELS_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    data_dir().join("models")
}

/// App data root shared by [`models_dir`] and [`index::index_dir`]:
/// `%APPDATA%\ramiwebdaw` on Windows or `$XDG_DATA_HOME/ramiwebdaw`
/// (defaulting `XDG_DATA_HOME` to `$HOME/.local/share`) elsewhere.
#[cfg(windows)]
pub(crate) fn data_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()));
    base.join("ramiwebdaw")
}

#[cfg(not(windows))]
pub(crate) fn data_dir() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join(".local")
                .join("share")
        });
    base.join("ramiwebdaw")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ml_stub_works() {
        assert_eq!(crate_name(), "rdaw-ml");
    }
}
