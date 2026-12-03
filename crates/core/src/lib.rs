//! RamiWebDAW core: Loro document schema, typed project model,
//! Command/Query dispatch, undo, branches, history.

pub mod capture;
pub mod command;
mod conflict;
pub mod core;
pub mod dice;
pub mod doc;
pub mod effects;
pub mod gm;
pub mod media;
mod midi_file;
pub mod model;
pub mod params;
pub mod phrase;
pub mod soundfont;
pub mod taste;
pub mod theory;

pub use crate::capture::{BeatHit, BeatLabel, HumNote};
pub use crate::core::{
    analyze_features, base64_encode, compare_features, spectrogram_json, AnalyzeOpts,
    AudioDeviceInfo, AudioRegion, AuditionTarget, CaptureSource, Core, CoreError, DispatchOk,
    PluginInfo, PreviewSource, RecordingState, StemSplit, StemTrack, TranscribeOpts,
    TransportState, ViewState, ANALYZE_FEATURES, CAPTURE_RECORD_BARS_MAX, DEFAULT_BUFFER_SIZE,
    DEFAULT_SAMPLE_RATE, MAX_DISPLAY_NAME_CHARS, METER_FLOOR_DB, STEM_NAMES, VALID_BUFFER_SIZES,
    VALID_SAMPLE_RATES,
};
pub use command::{
    AutoSliceMethod, Command, NewNote, NoteGestures, NoteUpdate, PartialGainEdit,
    PreviewParamTarget, Query, SecRange, TickRange,
};
pub use doc::{
    DocError, HistoryEntry, Materialized, Moment, Origin, OriginParseError, ProjectDoc, RemoteEdit,
};
pub use effects::{default_effect, effect_params};
pub use gm::{
    gm_program_preset_id, gm_program_role, parse_gm_program_preset_id, GM_PERCUSSION,
    GM_PERCUSSION_PRESET_ID, GM_PROGRAM_NAMES,
};
pub use model::{
    energy_at, mean_energy, slicer_max_markers, AudioDerivation, AudioFile, AutomationLane,
    AutomationPoint, AutomationTarget, ChatMsg, ChatRole, Clip, Effect, EffectKind, EnergyPoint,
    Instrument, KeySignature, LoopRegion, Metronome, Note, NotePerformance, Pad, PadMode,
    PandoraEffect, PandoraParamDesc, Pattern, PatternOrigin, Performance, PluginRef, PluginSlot,
    Project, ResynthModel, ResynthMorphTarget, ResynthPartial, ReturnBus, SamplerMode, Section,
    Slot, Strip, Take, Track, TrackKind, TrackRole, Vibrato, AUTOMATION_LANES_MAX,
    AUTOMATION_POINTS_MAX, BAR_TICKS, CHAT_CHIP_MAX_CHARS, CHAT_MAX_CHIPS, CHAT_TEXT_MAX_CHARS,
    CLIP_GAIN_MAX_DB, CLIP_GAIN_MIN_DB, DEFAULT_FADE_CURVE, DEFAULT_KEY_ROOT, DEFAULT_KEY_SCALE,
    DEFAULT_NAME, DEFAULT_PATTERN_LEN, DEFAULT_TEMPO, DEFAULT_VELOCITY, ENERGY_POINTS_MAX,
    FADE_CURVES, MASTER_LIMITER_CEILING_DB, MASTER_LIMITER_ID, MELODIC_ROOT_DEFAULT,
    NAME_MAX_CHARS, PAD_ATTACK_MAX_MS, PAD_CHOKE_MAX, PAD_DECAY_MAX_MS, PAD_GAIN_MAX_DB,
    PAD_GAIN_MIN_DB, PAD_PAN_MAX, PAD_PAN_MIN, PAD_PITCH_MAX, PAD_PITCH_MIN,
    PAD_RELEASE_DEFAULT_MS, PAD_RELEASE_MAX_MS, PATTERN_LEN_MAX, PATTERN_LEN_MIN, PATTERN_LEN_STEP,
    PERF_CURVE_MAX_POINTS, PPQ, RESYNTH_ATTACK_MAX_MS, RESYNTH_BRIGHTNESS_MAX,
    RESYNTH_BRIGHTNESS_MIN, RESYNTH_DECAY_MAX, RESYNTH_DECAY_MIN, RESYNTH_MAX_ENV_POINTS,
    RESYNTH_MAX_PARTIALS, RESYNTH_NOISE_BANDS, RESYNTH_PARTIAL_GAIN_MAX, SCHEMA_VERSION,
    SEND_MAX_DB, SEND_MIN_DB, SLICER_EDGE_MS, SLICER_MAX_MARKERS, SLICER_ROOT_DEFAULT, STEP_TICKS,
    STRIP_FX_MAX, STRIP_PAN_MAX, STRIP_PAN_MIN, STRIP_VOLUME_MAX_DB, STRIP_VOLUME_MIN_DB,
    TEMPO_MAX, TEMPO_MIN, TRACK_COLOR_COUNT,
};
pub use params::{synth_param, ParamDesc, ParamKind, SYNTH_PARAMS};
pub use taste::{TasteProfile, TasteStats, TasteStore};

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
