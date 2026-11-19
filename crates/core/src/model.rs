//! Typed project model — the materialized view of the Loro document.
//!
//! `Project` is what queries, the engine compiler, and the UI mirror read.
//! It is rebuilt from the doc by [`crate::doc::ProjectDoc::materialize`];
//! out-of-range values are clamped and invalid structures dropped with a
//! warning there, so every `Project` is always valid.

use serde::{Deserialize, Serialize};

/// Version of the document schema this build understands.
pub const SCHEMA_VERSION: u32 = 1;

/// Minimum project tempo in BPM (inclusive).
pub const TEMPO_MIN: f64 = 40.0;
/// Maximum project tempo in BPM (inclusive).
pub const TEMPO_MAX: f64 = 300.0;
/// Default project tempo in BPM.
pub const DEFAULT_TEMPO: f64 = 120.0;
/// Default project name.
pub const DEFAULT_NAME: &str = "Untitled";
/// Maximum project name length in characters (validity invariant: materialize
/// truncates anything longer and commands reject anything longer).
pub const NAME_MAX_CHARS: usize = 100;
/// Pulses per quarter note. 4/4 only: 1 bar = 3840 ticks, 1 step (16th) = 240.
pub const PPQ: u32 = 960;

/// A materialized RamiWebDAW project (M0 scope: header fields only).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    /// Document schema version; see [`SCHEMA_VERSION`].
    pub schema_version: u32,
    /// Project name shown in the UI and used for the default file name.
    pub name: String,
    /// Tempo in beats per minute, always within [`TEMPO_MIN`]..=[`TEMPO_MAX`].
    pub tempo_bpm: f64,
}

impl Default for Project {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            name: DEFAULT_NAME.to_string(),
            tempo_bpm: DEFAULT_TEMPO,
        }
    }
}
