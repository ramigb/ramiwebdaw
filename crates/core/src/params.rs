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
/// order. The first 18 are the original basic-synth contract; the
/// `os_*` ids extend the same instrument schema with the DVN-1
/// "Osmium" engine (`synth_model` = 1). `wave`/`os_osc2_wave`: 0 =
/// sine, 1 = saw, 2 = square, 3 = triangle. `mono`: 0 = poly, 1 = mono
/// (retriggering single voice that `glide_ms` slides between
/// overlapping notes). Mod-matrix sources: 0 off, 1 LFO 1, 2 LFO 2,
/// 3 filter envelope, 4 velocity, 5 key, 6 per-voice random.
/// Destinations: 0 none, 1 pitch, 2 osc 2 pitch, 3 pulse width,
/// 4 cutoff, 5 resonance, 6 drive, 7 pan, 8 amp.
pub const SYNTH_PARAMS: &[ParamDesc] = &[
    ParamDesc {
        id: "wave",
        name: "Wave (0 sine, 1 saw, 2 square, 3 triangle)",
        min: 0.0,
        max: 3.0,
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

    ParamDesc {
        id: "synth_model",
        name: "Synth model (0 Basic, 1 DVN-1 Osmium)",
        min: 0.0,
        max: 1.0,
        default: 0.0,
        unit: None,
        kind: ParamKind::Int,
    },
    ParamDesc {
        id: "os_osc1_octave",
        name: "Osmium osc 1 octave",
        min: -2.0,
        max: 2.0,
        default: 0.0,
        unit: Some("octaves"),
        kind: ParamKind::Int,
    },
    ParamDesc {
        id: "os_osc1_detune",
        name: "Osmium osc 1 detune",
        min: -100.0,
        max: 100.0,
        default: 0.0,
        unit: Some("cents"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "os_osc1_pw",
        name: "Osmium osc 1 pulse width",
        min: 0.05,
        max: 0.95,
        default: 0.5,
        unit: None,
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "os_osc1_level",
        name: "Osmium osc 1 level",
        min: 0.0,
        max: 1.0,
        default: 0.8,
        unit: None,
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "os_osc2_wave",
        name: "Osmium osc 2 wave (0 sine, 1 saw, 2 square, 3 triangle)",
        min: 0.0,
        max: 3.0,
        default: 1.0,
        unit: None,
        kind: ParamKind::Int,
    },
    ParamDesc {
        id: "os_osc2_octave",
        name: "Osmium osc 2 octave",
        min: -2.0,
        max: 2.0,
        default: 0.0,
        unit: Some("octaves"),
        kind: ParamKind::Int,
    },
    ParamDesc {
        id: "os_osc2_detune",
        name: "Osmium osc 2 detune",
        min: -100.0,
        max: 100.0,
        default: 7.0,
        unit: Some("cents"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "os_osc2_pw",
        name: "Osmium osc 2 pulse width",
        min: 0.05,
        max: 0.95,
        default: 0.5,
        unit: None,
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "os_osc2_level",
        name: "Osmium osc 2 level",
        min: 0.0,
        max: 1.0,
        default: 0.45,
        unit: None,
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "os_osc2_sync",
        name: "Osmium osc 2 sync",
        min: 0.0,
        max: 1.0,
        default: 0.0,
        unit: None,
        kind: ParamKind::Int,
    },
    ParamDesc {
        id: "os_sub_level",
        name: "Osmium sub oscillator level",
        min: 0.0,
        max: 1.0,
        default: 0.0,
        unit: None,
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "os_noise_level",
        name: "Osmium noise level",
        min: 0.0,
        max: 1.0,
        default: 0.0,
        unit: None,
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "os_noise_color",
        name: "Osmium noise color",
        min: 0.0,
        max: 1.0,
        default: 0.35,
        unit: None,
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "os_filter_keytrack",
        name: "Osmium filter key tracking",
        min: 0.0,
        max: 1.0,
        default: 0.3,
        unit: None,
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "os_lfo1_rate_hz",
        name: "Osmium LFO 1 rate",
        min: 0.01,
        max: 30.0,
        default: 1.0,
        unit: Some("Hz"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "os_lfo1_shape",
        name: "Osmium LFO 1 shape (0 sine, 1 triangle, 2 saw, 3 square, 4 random)",
        min: 0.0,
        max: 4.0,
        default: 1.0,
        unit: None,
        kind: ParamKind::Int,
    },
    ParamDesc {
        id: "os_lfo2_rate_hz",
        name: "Osmium LFO 2 rate",
        min: 0.01,
        max: 30.0,
        default: 0.25,
        unit: Some("Hz"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "os_lfo2_shape",
        name: "Osmium LFO 2 shape (0 sine, 1 triangle, 2 saw, 3 square, 4 random)",
        min: 0.0,
        max: 4.0,
        default: 0.0,
        unit: None,
        kind: ParamKind::Int,
    },

    ParamDesc {
        id: "os_mod1_src",
        name: "Osmium mod 1 source (0 off, 1 LFO1, 2 LFO2, 3 filter env, 4 velocity, 5 key, 6 random)",
        min: 0.0,
        max: 6.0,
        default: 1.0,
        unit: None,
        kind: ParamKind::Int,
    },
    ParamDesc {
        id: "os_mod1_dst",
        name: "Osmium mod 1 destination (0 none, 1 pitch, 2 osc2 pitch, 3 pulse width, 4 cutoff, 5 resonance, 6 drive, 7 pan, 8 amp)",
        min: 0.0,
        max: 8.0,
        default: 4.0,
        unit: None,
        kind: ParamKind::Int,
    },
    ParamDesc {
        id: "os_mod1_amt",
        name: "Osmium mod 1 amount",
        min: -1.0,
        max: 1.0,
        default: 0.15,
        unit: None,
        kind: ParamKind::Float,
    },

    ParamDesc {
        id: "os_mod2_src",
        name: "Osmium mod 2 source (0 off, 1 LFO1, 2 LFO2, 3 filter env, 4 velocity, 5 key, 6 random)",
        min: 0.0,
        max: 6.0,
        default: 2.0,
        unit: None,
        kind: ParamKind::Int,
    },
    ParamDesc {
        id: "os_mod2_dst",
        name: "Osmium mod 2 destination (0 none, 1 pitch, 2 osc2 pitch, 3 pulse width, 4 cutoff, 5 resonance, 6 drive, 7 pan, 8 amp)",
        min: 0.0,
        max: 8.0,
        default: 3.0,
        unit: None,
        kind: ParamKind::Int,
    },
    ParamDesc {
        id: "os_mod2_amt",
        name: "Osmium mod 2 amount",
        min: -1.0,
        max: 1.0,
        default: 0.1,
        unit: None,
        kind: ParamKind::Float,
    },

    ParamDesc {
        id: "os_mod3_src",
        name: "Osmium mod 3 source (0 off, 1 LFO1, 2 LFO2, 3 filter env, 4 velocity, 5 key, 6 random)",
        min: 0.0,
        max: 6.0,
        default: 0.0,
        unit: None,
        kind: ParamKind::Int,
    },
    ParamDesc {
        id: "os_mod3_dst",
        name: "Osmium mod 3 destination (0 none, 1 pitch, 2 osc2 pitch, 3 pulse width, 4 cutoff, 5 resonance, 6 drive, 7 pan, 8 amp)",
        min: 0.0,
        max: 8.0,
        default: 0.0,
        unit: None,
        kind: ParamKind::Int,
    },
    ParamDesc {
        id: "os_mod3_amt",
        name: "Osmium mod 3 amount",
        min: -1.0,
        max: 1.0,
        default: 0.0,
        unit: None,
        kind: ParamKind::Float,
    },

    ParamDesc {
        id: "os_spread",
        name: "Osmium stereo voice spread",
        min: 0.0,
        max: 1.0,
        default: 0.25,
        unit: None,
        kind: ParamKind::Float,
    },
];

/// The descriptor for synth param `id`, if `id` is registered.
pub fn synth_param(id: &str) -> Option<&'static ParamDesc> {
    SYNTH_PARAMS.iter().find(|d| d.id == id)
}
