//! The instrument param registry — one public descriptor per synth
//! param, so the engine's voices, materialize's clamping, and
//! `list_param_descriptors`' output all read the same ids, ranges and
//! defaults (docs/architecture.md §3.1: "every param has a registered
//! descriptor").

/// How a param value is interpreted — the JSON descriptor's `"kind"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamKind {
    /// A continuous `f64` inside `min`..=`max`.
    Float,
    /// An integer inside `min`..=`max` (stored as `f64` in the doc).
    Int,
}

impl ParamKind {
    /// The descriptor JSON kind string (`"float"` or `"int"`).
    pub fn as_str(self) -> &'static str {
        match self {
            ParamKind::Float => "float",
            ParamKind::Int => "int",
        }
    }
}

/// One registered instrument parameter: the contract between the doc
/// schema, materialize's clamping, the engine voices and
/// `list_param_descriptors`.
#[derive(Debug, Clone, Copy)]
pub struct ParamDesc {
    /// The param id — the `params` map key and descriptor `"name"`.
    pub id: &'static str,
    /// Human display name.
    pub name: &'static str,
    /// Inclusive minimum.
    pub min: f64,
    /// Inclusive maximum.
    pub max: f64,
    /// Value a missing stored param resolves to.
    pub default: f64,
    /// Display unit (`"dB"`, `"Hz"`, `"ms"`, …); `None` when unitless.
    pub unit: Option<&'static str>,
    /// Whether the value is a continuous float or an integer.
    pub kind: ParamKind,
}

/// Every [`Instrument::Synth`](crate::Instrument) param in descriptor
/// order — 18 params covering oscillator, filter + filter envelope,
/// amp envelope, pitch envelope, drive and mono/glide. `wave`: 0 =
/// sine, 1 = saw, 2 = square. `mono`: 0 = poly, 1 = mono (retriggering
/// single voice that `glide_ms` slides between overlapping notes).
pub const SYNTH_PARAMS: &[ParamDesc] = &[
    ParamDesc {
        id: "wave",
        name: "Wave (0 sine, 1 saw, 2 square)",
        min: 0.0,
        max: 2.0,
        default: 1.0,
        unit: None,
        kind: ParamKind::Int,
    },
    ParamDesc {
        id: "gain_db",
        name: "Gain",
        min: -60.0,
        max: 12.0,
        default: 0.0,
        unit: Some("dB"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "cutoff_hz",
        name: "Filter cutoff",
        min: 20.0,
        max: 20_000.0,
        default: 8_000.0,
        unit: Some("Hz"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "resonance",
        name: "Filter resonance",
        min: 0.0,
        max: 1.0,
        default: 0.1,
        unit: None,
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "filter_env_oct",
        name: "Filter env amount",
        min: 0.0,
        max: 8.0,
        default: 0.0,
        unit: Some("octaves"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "amp_attack_ms",
        name: "Amp attack",
        min: 0.0,
        max: 5_000.0,
        default: 2.0,
        unit: Some("ms"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "amp_decay_ms",
        name: "Amp decay",
        min: 0.0,
        max: 10_000.0,
        default: 300.0,
        unit: Some("ms"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "amp_sustain",
        name: "Amp sustain",
        min: 0.0,
        max: 1.0,
        default: 0.8,
        unit: None,
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "amp_release_ms",
        name: "Amp release",
        min: 0.0,
        max: 10_000.0,
        default: 200.0,
        unit: Some("ms"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "filt_attack_ms",
        name: "Filter env attack",
        min: 0.0,
        max: 5_000.0,
        default: 2.0,
        unit: Some("ms"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "filt_decay_ms",
        name: "Filter env decay",
        min: 0.0,
        max: 10_000.0,
        default: 300.0,
        unit: Some("ms"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "filt_sustain",
        name: "Filter env sustain",
        min: 0.0,
        max: 1.0,
        default: 0.5,
        unit: None,
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "filt_release_ms",
        name: "Filter env release",
        min: 0.0,
        max: 10_000.0,
        default: 200.0,
        unit: Some("ms"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "pitch_env_semis",
        name: "Pitch env amount",
        min: -24.0,
        max: 24.0,
        default: 0.0,
        unit: Some("semitones"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "pitch_env_decay_ms",
        name: "Pitch env decay",
        min: 1.0,
        max: 2_000.0,
        default: 50.0,
        unit: Some("ms"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "drive",
        name: "Drive",
        min: 0.0,
        max: 1.0,
        default: 0.0,
        unit: None,
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "mono",
        name: "Mono (0 poly, 1 mono)",
        min: 0.0,
        max: 1.0,
        default: 0.0,
        unit: None,
        kind: ParamKind::Int,
    },
    ParamDesc {
        id: "glide_ms",
        name: "Glide (portamento)",
        min: 0.0,
        max: 2_000.0,
        default: 0.0,
        unit: Some("ms"),
        kind: ParamKind::Float,
    },
];

/// The descriptor for synth param `id`, if `id` is registered.
pub fn synth_param(id: &str) -> Option<&'static ParamDesc> {
    SYNTH_PARAMS.iter().find(|d| d.id == id)
}
