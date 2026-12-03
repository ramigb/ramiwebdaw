//! RamiWebDAW analysis: pure level, loudness, silence, band-energy,
//! tempo, pitch, key and spectrogram functions on `&[f32]` mono
//! samples + a sample rate.
//!
//! Every function is total: empty, tiny or non-finite input returns
//! [`DB_FLOOR`], `None` or an empty vec, never a panic. NaN and ±∞
//! samples count as 0.

pub mod auditory;
mod bands;
mod biquad;
mod bpm;
pub mod diff;
pub mod drums;
mod key;
mod levels;
mod lufs;
pub mod masking;
mod onsets;
mod pitch;
mod png;
pub mod resynth;
mod silences;
mod spectrogram;
pub mod stereo;
pub mod timing;
pub mod tuning;

pub use auditory::{
    cam_to_hz, erb_hz, hz_to_cam, outer_middle_ear_db, quiet_threshold_excitation, sones_to_phons,
    AuditoryConfig, AuditoryModel, AuditoryRepresentation, AUDITORY_HOP_SEC, NOMINAL_SPL_AT_0DBFS,
    N_ERB,
};
pub use bands::{spectrum_bands, BAND_CENTERS};
pub use bpm::bpm;
pub use diff::{
    analyze_audio_diff, AudioDiffReport, DIFF_MEAN_LOUDNESS_JND_PCT, DIFF_P95_LOUDNESS_JND_PCT,
    LEVEL_DIFF_JND_DB, SPECTRAL_DIFF_JND_DB,
};
pub use drums::{classify_hit, label_hits, DrumClass};
pub use key::{key, Key};
pub use levels::{duration, peak_db, peaks, rms_db};
pub use lufs::{lra_stereo, lufs_integrated, lufs_integrated_stereo, true_peak_db_stereo};
pub use masking::{
    analyze_masking, analyze_pumping, analyze_tonal_balance, FreqRegion, MaskingCulprit,
    PumpingReport, StemAuditory, TonalBalanceReport, TrackMasking, BURIED_DB, MASKING_JND_DB,
    N_REGIONS, PUMPING_JND_DB, TONAL_EXCESS_JND_DB,
};
pub use onsets::{onset_strength, onsets};
pub use pitch::{pitch, pitch_track, Pitch};
pub use resynth::{
    analyze_note, render_note, ruler, NoteModel, PartialTrack, Ruler, MAX_PARTIALS, NOISE_BANDS,
};
pub use silences::silences;
pub use spectrogram::{spectrogram_png, PlotRect, Spectrogram, SpectrogramOpts, XAxis, PPQ};
pub use stereo::{
    analyze_artifacts, analyze_artifacts_except, analyze_stereo, ArtifactReport, ClickEvent,
    ClicksReport, ClippingReport, DcOffsetReport, LowEndStereoReport, StereoReport, CLICK_JND_AMP,
    CLIP_RUN_JND_SAMPLES, DC_OFFSET_JND, LOW_END_CUTOFF_HZ, LOW_END_MONO_JND_DB,
    PHASE_CANCEL_JND_DB, STEREO_BALANCE_JND_DB, TRUE_PEAK_OVERSHOOT_JND_DB,
};
pub use timing::{
    analyze_stem_timing, detect_flams, ratio_to_d_prime, timing_jnd_ms, AudibilityTier,
    ExpectedHit, FlamEvent, GammatoneBank, HitTiming, TimingPattern, TimingReport, FLAM_FUSION_MS,
    FLAM_JND_MS, PROVISIONAL_TIMING_JND_FLOOR_MS,
};
pub use tuning::{
    analyze_audio_clip_tuning, analyze_stem_tuning, detect_unison_beating, hz_to_midi,
    midi_note_name, midi_to_hz, BeatingRelation, ExpectedNote, NoteTuning, TuningReport,
    UnisonBeatingEvent, TUNING_JND_CENTS, UNISON_BEATING_JND_CENTS,
};

/// Level returned when a measurement has no finite answer — empty or
/// silent input, an all-gated loudness, a band above Nyquist.
/// −120 dB is below any threshold a caller can plausibly compare
/// against, so it doubles as "negative infinity" for JSON results.
pub const DB_FLOOR: f32 = -120.0;
