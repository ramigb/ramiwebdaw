//! The pinned model manifest (`crates/ml/models.toml`), embedded at compile
//! time. Every model file has a pinned URL, SHA-256, and byte size.

use std::sync::OnceLock;

use serde::Deserialize;

use crate::MlError;

const MANIFEST: &str = include_str!("../models.toml");

/// One model in `models.toml`.
#[derive(Debug, Deserialize)]
pub struct Model {
    /// Short unique name, e.g. `"clap"`. Also the subdirectory name under the
    /// models dir.
    pub name: String,
    /// What the model is, for humans/agents.
    pub description: String,
    /// SPDX license of the model weights.
    pub license: String,
    /// Upstream project page.
    pub homepage: String,
    /// `"soundfont"` for a free SoundFont (`.sf2`) the Browser offers;
    /// empty for an AI model.
    #[serde(default)]
    pub kind: String,
    /// Attribution the license asks for, shown next to the download.
    #[serde(default)]
    pub credit: String,
    /// Files the model needs, each pinned by URL + SHA-256.
    pub files: Vec<ModelFile>,
}

/// One downloadable file of a [`Model`].
#[derive(Debug, Deserialize)]
pub struct ModelFile {
    /// Path relative to the model dir, e.g. `"onnx/audio_model_quantized.onnx"`.
    pub path: String,
    /// Pinned download URL (usually commit-pinned).
    pub url: String,
    /// Expected SHA-256, lowercase hex.
    pub sha256: String,
    /// Expected size in bytes.
    pub size: u64,
}

#[derive(Deserialize)]
struct Manifest {
    model: Vec<Model>,
}

static MODELS: OnceLock<Vec<Model>> = OnceLock::new();

/// All models in the manifest. Parsed once on first call.
///
/// Panics only if `models.toml` itself is malformed — it is embedded at
/// compile time, so that is a build bug, not user/remote input.
pub fn models() -> &'static [Model] {
    MODELS.get_or_init(|| {
        toml::from_str::<Manifest>(MANIFEST)
            .expect("crates/ml/models.toml failed to parse")
            .model
    })
}

/// Look up a model by name. The error lists the valid names.
pub fn model(name: &str) -> Result<&'static Model, MlError> {
    models()
        .iter()
        .find(|m| m.name == name)
        .ok_or_else(|| MlError::UnknownModel {
            name: name.to_string(),
            available: models().iter().map(|m| m.name.clone()).collect(),
        })
}
