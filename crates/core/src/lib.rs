//! RamiWebDAW core: Loro document schema, typed project model,
//! Command/Query dispatch, undo, branches, history.

pub mod command;
mod conflict;
pub mod core;
pub mod dice;
pub mod doc;
pub mod media;
pub mod model;
pub mod params;
pub mod theory;

pub use crate::core::{
    analyze_features, AnalyzeOpts, AudioDeviceInfo, Core, CoreError, DispatchOk, PreviewSource,
    RecordingState, TransportState, ViewState, ANALYZE_FEATURES,
};
pub use command::{AutoSliceMethod, Command, NewNote, NoteUpdate, Query, SecRange, TickRange};
pub use doc::{DocError, HistoryEntry, Materialized, Moment, Origin, OriginParseError, ProjectDoc};
pub use model::{
    slicer_max_markers, AudioDerivation, AudioFile, ChatMsg, ChatRole, Clip, Instrument,
    KeySignature, LoopRegion, Metronome, Note, Pad, PadMode, Pattern, PatternOrigin, Project,
    SamplerMode, Section, Slot, Take, Track, TrackKind, TrackRole, BAR_TICKS, CHAT_CHIP_MAX_CHARS,
    CHAT_MAX_CHIPS, CHAT_TEXT_MAX_CHARS, CLIP_GAIN_MAX_DB, CLIP_GAIN_MIN_DB, DEFAULT_FADE_CURVE,
    DEFAULT_KEY_ROOT, DEFAULT_KEY_SCALE, DEFAULT_NAME, DEFAULT_PATTERN_LEN, DEFAULT_TEMPO,
    DEFAULT_VELOCITY, FADE_CURVES, MELODIC_ROOT_DEFAULT, NAME_MAX_CHARS, PAD_ATTACK_MAX_MS,
    PAD_CHOKE_MAX, PAD_DECAY_MAX_MS, PAD_GAIN_MAX_DB, PAD_GAIN_MIN_DB, PAD_PAN_MAX, PAD_PAN_MIN,
    PAD_PITCH_MAX, PAD_PITCH_MIN, PAD_RELEASE_DEFAULT_MS, PAD_RELEASE_MAX_MS, PATTERN_LEN_MAX,
    PATTERN_LEN_MIN, PATTERN_LEN_STEP, PPQ, SCHEMA_VERSION, SLICER_EDGE_MS, SLICER_MAX_MARKERS,
    SLICER_ROOT_DEFAULT, STEP_TICKS, TEMPO_MAX, TEMPO_MIN, TRACK_COLOR_COUNT,
};
pub use params::{synth_param, ParamDesc, ParamKind, SYNTH_PARAMS};

/// Returns this crate's package name.
pub fn crate_name() -> &'static str {
    "rdaw-core"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_stub_works() {
        assert_eq!(crate_name(), "rdaw-core");
    }
}
