//! Typed project model — the materialized view of the Loro document.
//!
//! `Project` is what queries, the engine compiler, and the UI mirror read.
//! It is rebuilt from the doc by [`crate::doc::ProjectDoc::materialize`];
//! out-of-range values are clamped and invalid structures dropped with a
//! warning there, so every `Project` is always valid.
//!
//! Field names follow docs/architecture.md §3.1 so later milestones extend
//! this file rather than rename it.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Version of the document schema this build understands.
pub const SCHEMA_VERSION: u32 = 1;

/// Minimum project tempo in BPM (inclusive).
pub const TEMPO_MIN: f64 = 40.0;
/// Maximum project tempo in BPM (inclusive).
pub const TEMPO_MAX: f64 = 300.0;
/// Default project tempo in BPM.
pub const DEFAULT_TEMPO: f64 = 90.0;
/// Default project name.
pub const DEFAULT_NAME: &str = "Untitled";
/// Maximum project name length in characters (validity invariant: materialize
/// truncates anything longer and commands reject anything longer).
pub const NAME_MAX_CHARS: usize = 100;
/// Pulses per quarter note. 4/4 only: 1 bar = 3840 ticks, 1 step (16th) = 240.
pub const PPQ: u32 = 960;
/// Ticks in one 4/4 bar at [`PPQ`] 960.
pub const BAR_TICKS: u64 = 3840;
/// Ticks in one 16th-note step.
pub const STEP_TICKS: u64 = 240;
/// Minimum pattern length in ticks (one 16th step).
pub const PATTERN_LEN_MIN: u64 = STEP_TICKS;
/// Maximum pattern length in ticks (64 bars).
pub const PATTERN_LEN_MAX: u64 = BAR_TICKS * 64;
/// Pattern lengths must be a multiple of this many ticks.
pub const PATTERN_LEN_STEP: u64 = STEP_TICKS;
/// Default pattern length: one bar.
pub const DEFAULT_PATTERN_LEN: u64 = BAR_TICKS;
/// Number of palette colors a track can take (the UI theme ships 12).
pub const TRACK_COLOR_COUNT: u8 = 12;
/// Minimum sampler pad gain in dB.
pub const PAD_GAIN_MIN_DB: f64 = -60.0;
/// Maximum sampler pad gain in dB.
pub const PAD_GAIN_MAX_DB: f64 = 12.0;
/// Minimum pad pan (-1 = hard left; default 0 = center).
pub const PAD_PAN_MIN: f64 = -1.0;
/// Maximum pad pan (1 = hard right).
pub const PAD_PAN_MAX: f64 = 1.0;
/// Lowest pad pitch offset in semitones.
pub const PAD_PITCH_MIN: f64 = -24.0;
/// Highest pad pitch offset in semitones.
pub const PAD_PITCH_MAX: f64 = 24.0;
/// Maximum pad attack time in milliseconds.
pub const PAD_ATTACK_MAX_MS: f64 = 5000.0;
/// Maximum pad decay time in milliseconds.
pub const PAD_DECAY_MAX_MS: f64 = 5000.0;
/// Maximum pad release time in milliseconds.
pub const PAD_RELEASE_MAX_MS: f64 = 10_000.0;
/// Default pad release time in milliseconds.
pub const PAD_RELEASE_DEFAULT_MS: f64 = 5.0;
/// Largest choke group index (0 = no choke group).
pub const PAD_CHOKE_MAX: u64 = 16;
/// Default note velocity when the doc does not carry one.
pub const DEFAULT_VELOCITY: f64 = 0.8;
/// Default project key root (canonical sharp spelling).
pub const DEFAULT_KEY_ROOT: &str = "C";
/// Default project key scale.
pub const DEFAULT_KEY_SCALE: &str = "minor";
/// Maximum chat message text length in characters (`add_chat_message`
/// rejects longer; materialize truncates longer with a warning).
pub const CHAT_TEXT_MAX_CHARS: usize = 20_000;
/// Maximum tool-call chips on one chat message.
pub const CHAT_MAX_CHIPS: usize = 50;
/// Maximum chip label length in characters.
pub const CHAT_CHIP_MAX_CHARS: usize = 160;
/// Default melodic-sampler root when the doc does not carry one: MIDI 60
/// (C4), the conventional sample-root mapping.
pub const MELODIC_ROOT_DEFAULT: u8 = 60;
/// Default slicer root key: MIDI 36 (C1) — the starter kit's first pad
/// (kick), so slice rows line up with the kit's.
pub const SLICER_ROOT_DEFAULT: u8 = 36;
/// Hard cap on a slicer's marker count — `set_slice_markers` also
/// enforces `root_key + index <= 127`, which binds first for root > 0.
pub const SLICER_MAX_MARKERS: usize = 128;
/// The ~2 ms click guard the slicer fades each slice edge with —
/// `slicer_to_kit` writes it as each pad's `attack_ms`/`release_ms`
/// so a converted slicer renders identically.
pub const SLICER_EDGE_MS: f64 = 2.0;
/// Lowest strip volume the doc stores in dB: −inf ("off") is written
/// as this floor.
pub const STRIP_VOLUME_MIN_DB: f64 = -120.0;
/// Highest strip volume in dB.
pub const STRIP_VOLUME_MAX_DB: f64 = 6.0;
/// Lowest send level in dB.
pub const SEND_MIN_DB: f64 = -120.0;
/// Highest send level in dB.
pub const SEND_MAX_DB: f64 = 6.0;
/// Strip pan lower bound (-1 = hard left; default 0 = center).
pub const STRIP_PAN_MIN: f64 = -1.0;
/// Strip pan upper bound (1 = hard right).
pub const STRIP_PAN_MAX: f64 = 1.0;
/// Maximum insert effects in one strip's chain (docs/product.md §6.6).
pub const STRIP_FX_MAX: usize = 8;
/// The stock master limiter's ceiling in dBFS (docs/product.md §6.6).
pub const MASTER_LIMITER_CEILING_DB: f64 = -0.3;
/// The id [`Strip::default_master`] gives its synthesized limiter —
/// deterministic so every peer materializes the same strip from a doc
/// that carries no master.
pub const MASTER_LIMITER_ID: &str = "master-limiter";
/// Maximum breakpoints on one automation lane —
/// `set_automation_points` rejects more (commands never silently
/// truncate) and materialize truncates with a warning.
pub const AUTOMATION_POINTS_MAX: usize = 4096;
/// Maximum breakpoints on the project's energy curve —
/// `set_energy_points` rejects more (commands never silently
/// truncate) and materialize truncates with a warning.
pub const ENERGY_POINTS_MAX: usize = 512;
/// Maximum automation lanes on one track (docs/product.md §6.7) —
/// materialize truncates with a warning.
pub const AUTOMATION_LANES_MAX: usize = 64;

/// The most markers a slicer rooted at `root_key` can hold: slice i
/// plays at `root_key + i`, which must stay ≤ 127.
pub fn slicer_max_markers(root_key: u8) -> usize {
    SLICER_MAX_MARKERS.min(128usize.saturating_sub(root_key as usize))
}

/// A materialized RamiWebDAW project (§3.1: header
/// fields, sections, the energy curve, tracks, patterns, slots, loop
/// region, metronome, chat).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    /// Document schema version; see [`SCHEMA_VERSION`].
    pub schema_version: u32,
    /// Project name shown in the UI and used for the default file name.
    pub name: String,
    /// Tempo in beats per minute, always within [`TEMPO_MIN`]..=[`TEMPO_MAX`].
    pub tempo_bpm: f64,
    /// The project's musical key (set by `set_key`, read by
    /// `scale_notes`/`chord_notes`).
    pub key: KeySignature,
    /// Named ranges on the ruler (Intro, Verse, Hook…), sorted by
    /// `start`. Sections may overlap — they are labels, not regions
    /// that own clips.
    pub sections: Vec<Section>,
    /// The project's energy curve: breakpoints sorted by `tick`, values
    /// in 0..=1 (0 = sparse, 1 = everything playing). Read with
    /// [`energy_at`]/[`mean_energy`] — piecewise-linear between points,
    /// the end values held flat outside the curve's range.
    #[serde(default)]
    pub energy: Vec<EnergyPoint>,
    /// Tracks in arrange order (the doc's `MovableList` order).
    pub tracks: Vec<Track>,
    /// Patterns keyed by pattern id.
    pub patterns: BTreeMap<String, Pattern>,
    /// Slots keyed by slot id. A slot is a stack of pattern alternatives
    /// attached to one track.
    pub slots: BTreeMap<String, Slot>,
    /// Optional loop region in ticks; when present `end` is always > `start`.
    pub loop_region: Option<LoopRegion>,
    /// Metronome settings.
    pub metronome: Metronome,
    /// Imported audio media keyed by audio id (`import_audio`). The doc
    /// holds metadata only — the bytes live under the media dir named
    /// by [`AudioFile::hash`]; peers fetch them by hash, never by path.
    pub audio: BTreeMap<String, AudioFile>,
    /// Send/return buses in mixer order (the doc's `MovableList`
    /// order); a fresh project ships "Reverb" and "Delay" returns.
    pub returns: Vec<ReturnBus>,
    /// The master channel strip — a doc carrying none materializes
    /// the stock master (limiter at [`MASTER_LIMITER_CEILING_DB`] dBFS).
    pub master: Strip,
    /// Agent-panel chat history, oldest first. Lives in the synced doc
    /// but outside undo/history (chat commits are undo-excluded and
    /// hidden from `list_history`).
    pub chat: Vec<ChatMsg>,
}

impl Default for Project {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            name: DEFAULT_NAME.to_string(),
            tempo_bpm: DEFAULT_TEMPO,
            key: KeySignature::default(),
            sections: Vec::new(),
            energy: Vec::new(),
            tracks: Vec::new(),
            patterns: BTreeMap::new(),
            slots: BTreeMap::new(),
            loop_region: None,
            metronome: Metronome::default(),
            audio: BTreeMap::new(),
            returns: Vec::new(),
            master: Strip::default_master(),
            chat: Vec::new(),
        }
    }
}

/// An imported audio file: the bytes were copied into the project's
/// media dir under `hash` as the file name (no extension — decoders
/// sniff content) and are never modified. The doc stores metadata
/// only; a source path must never appear here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioFile {
    /// Unique audio id (same as its key in [`Project::audio`]).
    pub id: String,
    /// BLAKE3 hex of the file's bytes — exactly 64 lowercase hex
    /// chars. This is the blob's file name inside the media dir and
    /// its sync address.
    pub hash: String,
    /// Display name: the source file's basename (no directories).
    pub name: String,
    /// Samples per second (> 0).
    pub sample_rate: u32,
    /// Channel count (> 0).
    pub channels: u16,
    /// Length in frames (samples per channel).
    pub frames: u64,
    /// Provenance when this file was derived from another project
    /// audio file (stem split, bounce, …); `None` for a plain import.
    #[serde(default)]
    pub derived_from: Option<AudioDerivation>,
    /// Import order, 1 = first; the latest import has the highest
    /// order; 0 = unknown (older project or a bad remote value).
    #[serde(default)]
    pub order: u64,
}

/// Where a derived [`AudioFile`] came from — e.g. `"stem:drums"` of
/// another audio id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioDerivation {
    /// Source audio id in the same project.
    pub audio: String,
    /// Derivation kind: `"stem:drums"`, `"stem:bass"`, `"bounce"`, …
    pub kind: String,
}

/// The latest imported [`AudioFile`] — the `project.audio` entry with
/// the highest `order`; ties (and all-`0` orders from an older
/// project) break on the highest id. This is what "latest imported
/// audio" means wherever a default source is picked — the map's key
/// order says nothing about import order.
pub fn latest_audio(project: &Project) -> Option<&AudioFile> {
    project
        .audio
        .values()
        .max_by(|a, b| (a.order, a.id.as_str()).cmp(&(b.order, b.id.as_str())))
}

/// Who wrote a chat message. Serializes as `"user"` or `"assistant"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatRole {
    /// A human's prompt.
    User,
    /// The agent's reply.
    Assistant,
}

impl ChatRole {
    /// The wire/doc string (`"user"` or `"assistant"`).
    pub fn as_str(&self) -> &'static str {
        match self {
            ChatRole::User => "user",
            ChatRole::Assistant => "assistant",
        }
    }
}

/// One agent-panel chat message, stored in the document's `chat` list
/// (see docs/architecture.md §3.1). Written by `add_chat_message` under
/// an undo-excluded origin; a `user`-role message pairs the human's
/// prompt, `assistant`-role the agent's reply with its tool-call chips.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatMsg {
    /// Unique message id (short random string, stable across peers).
    pub id: String,
    /// Who said it.
    pub role: ChatRole,
    /// Message text, at most [`CHAT_TEXT_MAX_CHARS`] characters.
    pub text: String,
    /// Tool-call chip labels (each at most [`CHAT_CHIP_MAX_CHARS`],
    /// at most [`CHAT_MAX_CHIPS`] of them).
    pub chips: Vec<String>,
    /// Commit origin that wrote the message (`"user:<peer>"` or
    /// `"agent:<peer>"`), empty when the doc did not carry one.
    pub origin: String,
    /// Unix timestamp (seconds) recorded when the message was written.
    pub timestamp: i64,
}

/// The project's musical key. `root` is a canonical sharp spelling
/// (`"C#"`, never `"Db"`) and `scale` one of the scale ids in
/// [`crate::theory::SCALES`] — materialize guarantees both are valid.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeySignature {
    /// Canonical sharp root name, e.g. `"A"` or `"F#"`.
    pub root: String,
    /// Scale id, e.g. `"minor"`, `"harmonic_minor"`, `"blues"`.
    pub scale: String,
}

impl Default for KeySignature {
    /// The product default: C minor.
    fn default() -> Self {
        Self {
            root: DEFAULT_KEY_ROOT.to_string(),
            scale: DEFAULT_KEY_SCALE.to_string(),
        }
    }
}

/// A named range on the ruler (Intro, Verse, Hook, Bridge, Outro, or a
/// custom name). `end` is always strictly greater than `start`;
/// sections may overlap — they are labels for orientation and
/// loop-selection, not regions that own clips.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Section {
    /// Unique section id (short random string, stable across peers).
    pub id: String,
    /// Display name, always non-empty and at most [`NAME_MAX_CHARS`].
    pub name: String,
    /// First tick of the section (inclusive).
    pub start: u64,
    /// Tick after the last section tick (exclusive), always > `start`.
    pub end: u64,
}

/// One breakpoint of the project's energy curve (see
/// [`Project::energy`]): the value at `tick`, linear to the next point.
/// Validity invariants (kept by `set_energy_points` and materialize):
/// sorted by `tick`, unique ticks, `value` in 0..=1, at most
/// [`ENERGY_POINTS_MAX`] points.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct EnergyPoint {
    /// Position on the song timeline in ticks (PPQ 960, 4/4: 1 bar =
    /// 3840, one 16th step = 240).
    pub tick: u64,
    /// Energy at `tick`, 0..=1: 0 = sparse (little playing), 1 = full
    /// (everything playing).
    pub value: f32,
}

/// The energy curve's value at `tick`: piecewise-linear between
/// breakpoints, the first point's value held flat before it and the
/// last point's after it, `0.0` on an empty curve.
///
/// `points` must be sorted by `tick` — materialized [`Project::energy`]
/// always is.
pub fn energy_at(points: &[EnergyPoint], tick: u64) -> f32 {
    match points {
        [] => return 0.0,
        [p] => return p.value,
        _ => {}
    }
    if tick <= points[0].tick {
        return points[0].value;
    }
    let last = &points[points.len() - 1];
    if tick >= last.tick {
        return last.value;
    }
    let i = match points.binary_search_by_key(&tick, |p| p.tick) {
        Ok(i) => return points[i].value,
        Err(i) => i,
    };
    let (a, b) = (points[i - 1], points[i]);
    let t = (tick - a.tick) as f32 / (b.tick - a.tick) as f32;
    a.value + (b.value - a.value) * t
}

/// The exact average of the energy curve over `start..end` (ticks) —
/// the curve is piecewise-linear, so each segment's trapezoid is exact
/// (this is an integral, not a sampled mean). `end <= start` reads the
/// point value at `start`; an empty curve is `0.0`. `fill_from_curve`
/// uses this per section.
///
/// `points` must be sorted by `tick` — materialized [`Project::energy`]
/// always is.
pub fn mean_energy(points: &[EnergyPoint], start: u64, end: u64) -> f32 {
    if points.is_empty() {
        return 0.0;
    }
    if end <= start {
        return energy_at(points, start);
    }
    // Knots: the range edges plus every breakpoint strictly inside —
    // the curve is linear on each knot span.
    let mut knots: Vec<u64> = Vec::with_capacity(points.len() + 2);
    knots.push(start);
    knots.extend(
        points
            .iter()
            .map(|p| p.tick)
            .filter(|&t| t > start && t < end),
    );
    knots.push(end);
    let mut area = 0.0_f64;
    for w in knots.windows(2) {
        let (t0, t1) = (w[0], w[1]);
        let (v0, v1) = (energy_at(points, t0) as f64, energy_at(points, t1) as f64);
        area += (v0 + v1) * 0.5 * (t1 - t0) as f64;
    }
    (area / (end - start) as f64) as f32
}

/// A loop region in ticks; `end` is always strictly greater than `start`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopRegion {
    /// First tick of the loop (inclusive).
    pub start: u64,
    /// Tick after the last looped tick (exclusive), always > `start`.
    pub end: u64,
}

/// Metronome settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Metronome {
    /// Whether the metronome clicks during playback. Default: false.
    pub enabled: bool,
}

/// A track in arrange order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Track {
    /// Unique track id (short random string, stable across peers).
    pub id: String,
    /// Display name, always non-empty.
    pub name: String,
    /// Palette color index, always < [`TRACK_COLOR_COUNT`].
    pub color: u8,
    /// Musical role, used by arrange helpers (fill-from-curve) and taste.
    pub role: TrackRole,
    /// What produces or plays sound on this track.
    pub kind: TrackKind,
    /// Clips on this track's timeline, unordered at the doc level.
    pub clips: Vec<Clip>,
    /// The track's mixer strip (docs/product.md §6.6). `strip.mute`
    /// and `strip.solo` only *mirror* `mute`/`solo` — the track fields
    /// stay the source of truth; the strip's own mute/solo state is
    /// meaningful on returns and master only.
    pub strip: Strip,
    /// Automation lanes on this track (docs/product.md §6.7) — at most
    /// one lane per [`AutomationTarget`], at most
    /// [`AUTOMATION_LANES_MAX`] lanes (materialize drops duplicates and
    /// truncates).
    #[serde(default)]
    pub automation: Vec<AutomationLane>,
    /// Track muted.
    pub mute: bool,
    /// Track soloed.
    pub solo: bool,
}

/// A track's musical role (docs/architecture.md §3.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TrackRole {
    /// Drums / percussion.
    Drums,
    /// Bass line.
    Bass,
    /// Chords / harmonic content.
    Chords,
    /// Lead / melody.
    Lead,
    /// Effects / ear candy.
    Fx,
    /// Vocal.
    Vocal,
    /// Anything else (default).
    #[default]
    Other,
}

impl TrackRole {
    /// Every variant — the `values` list `set_track_role` accepts.
    pub const ALL: &'static [TrackRole] = &[
        TrackRole::Drums,
        TrackRole::Bass,
        TrackRole::Chords,
        TrackRole::Lead,
        TrackRole::Fx,
        TrackRole::Vocal,
        TrackRole::Other,
    ];

    /// The wire/doc string (`"drums"`, `"bass"`, …).
    pub fn as_str(&self) -> &'static str {
        match self {
            TrackRole::Drums => "drums",
            TrackRole::Bass => "bass",
            TrackRole::Chords => "chords",
            TrackRole::Lead => "lead",
            TrackRole::Fx => "fx",
            TrackRole::Vocal => "vocal",
            TrackRole::Other => "other",
        }
    }

    /// Parses a wire string (`"drums"`, `"bass"`, …); `None` for
    /// anything else — commands turn that into an `invalid_args`
    /// listing [`TrackRole::ALL`].
    pub fn parse(s: &str) -> Option<TrackRole> {
        TrackRole::ALL.iter().copied().find(|r| r.as_str() == s)
    }
}

/// What produces or plays sound on a track. Serde-tagged by `"type"`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TrackKind {
    /// An instrument track (MIDI notes trigger `instrument`).
    Instrument {
        /// The instrument played by this track's patterns.
        instrument: Instrument,
    },
    /// An audio track: plays audio clips (a later milestone) and can
    /// be record-armed.
    Audio {
        /// Record-armed: the next recording captures onto this track.
        arm: bool,
        /// Input monitoring: pass the armed input through the track.
        monitor: bool,
    },
}

/// An instrument. Serde-tagged by `"type"`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Instrument {
    /// A sample player in one of several modes.
    Sampler {
        /// Which mode the sampler runs in.
        mode: SamplerMode,
    },
    /// A subtractive synth. `params` maps a param id from
    /// [`crate::params::SYNTH_PARAMS`] to its value — materialize fills
    /// every id the doc did not store with the descriptor's default, so
    /// a materialized map always carries the whole registry. `synth_model`
    /// selects the basic voice or the DVN-1 "Osmium" voice inside the
    /// same portable instrument schema.
    Synth {
        /// Synth params by id (`"wave"`, `"cutoff_hz"`, …), each inside
        /// its descriptor's range. See [`crate::params::SYNTH_PARAMS`].
        params: BTreeMap<String, f64>,
    },
    /// A General MIDI instrument identity. `program` is the MIDI-native
    /// program number 0–127 (human GM lists often show 1–128). When
    /// `percussion` is true the track uses the standard GM percussion key
    /// map instead of a melodic program. This stores only the musical
    /// identity — never a soundfont, sample library, synth or plugin —
    /// so better sound implementations can replace the backend without
    /// altering the composition.
    Gm {
        /// GM melodic program 0–127; ignored when `percussion` is true.
        program: u8,
        /// Use the standard GM percussion key map (MIDI channel 10 semantics).
        percussion: bool,
    },
    /// A preset from a user-loaded SoundFont (`.sf2`) — `set_soundfont`.
    /// The font file lives in the project media dir by content hash, like
    /// imported audio, so the song plays the same on every machine.
    #[serde(rename = "soundfont")]
    SoundFont {
        /// BLAKE3 hex hash of the `.sf2` blob in the media dir.
        font: String,
        /// The font's file name, for display.
        name: String,
        /// SoundFont bank 0–128 (128 = drum kits).
        bank: u16,
        /// Preset number 0–127 inside the bank.
        preset: u8,
        /// The preset's own name from the font, for display.
        preset_name: String,
    },
    /// An imported audio file chopped at slice markers: slice i spans
    /// `[markers_sec[i], markers_sec[i+1])` (the last runs to the audio
    /// end) and plays at MIDI key `root_key + i` — N markers give N
    /// slices.
    Slicer {
        /// The sliced file: an `AudioId` (a key of
        /// [`Project::audio`]) from `import_audio`.
        audio: String,
        /// Slice START times in seconds — finite, ≥ 0, below the
        /// audio duration, strictly increasing, at most
        /// [`slicer_max_markers`]`(root_key)` entries.
        markers_sec: Vec<f64>,
        /// MIDI note 0–127 slice 0 plays at; slice i plays
        /// `root_key + i` (≤ 127 by the marker-count cap).
        root_key: u8,
        /// Slicer params by id — none are registered yet, so a
        /// materialized map is empty; the field is here so gain,
        /// envelope, … params can land without a schema change.
        params: BTreeMap<String, f64>,
    },
    /// A hosted VST3 instrument — `set_plugin_instrument`.
    Plugin {
        /// Which plugin.
        plugin: PluginRef,
        /// Normalized 0–1 values by plugin param id.
        params: BTreeMap<String, f64>,
    },
    /// A playable additive + band-noise resynthesis instrument created from
    /// a single pitched note (`resynth_instrument`). Preserves the source's
    /// spectral envelope across pitches and optionally splices a derived ~30 ms
    /// attack blob into the rebuilt body.
    Resynth {
        /// Compact parametric note model stored in the Loro doc.
        model: ResynthModel,
    },
}

/// Maximum partials stored in a document [`ResynthModel`].
pub const RESYNTH_MAX_PARTIALS: usize = 48;
/// Maximum envelope sample points per partial / noise band in [`ResynthModel`].
pub const RESYNTH_MAX_ENV_POINTS: usize = 16;
/// Octave noise band count in [`ResynthModel`] (matches `BAND_CENTERS`).
pub const RESYNTH_NOISE_BANDS: usize = 10;
/// Maximum attack splice duration in ms.
pub const RESYNTH_ATTACK_MAX_MS: f64 = 100.0;
/// Brightness tilt range in dB/octave.
pub const RESYNTH_BRIGHTNESS_MIN: f64 = -12.0;
pub const RESYNTH_BRIGHTNESS_MAX: f64 = 12.0;
/// Decay stretch multiplier range.
pub const RESYNTH_DECAY_MIN: f64 = 0.25;
pub const RESYNTH_DECAY_MAX: f64 = 4.0;
/// Per-partial gain multiplier range.
pub const RESYNTH_PARTIAL_GAIN_MAX: f64 = 4.0;

/// One partial in a compact document [`ResynthModel`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResynthPartial {
    /// Ratio to `f0_hz` (e.g. `1.0`, `2.004`, … — preserves stretched partials).
    pub freq_ratio: f32,
    /// Per-partial sculpt gain multiplier (`0.0..=4.0`, default `1.0`).
    pub gain: f32,
    /// Compact linear amplitude envelope (length ≤ [`RESYNTH_MAX_ENV_POINTS`]).
    pub env: Vec<f32>,
}

/// Secondary compact partial/noise target for morphing (`sculpt_resynth`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResynthMorphTarget {
    /// Display name of the morph target source.
    pub source_name: String,
    /// Target partials (length ≤ [`RESYNTH_MAX_PARTIALS`]).
    pub partials: Vec<ResynthPartial>,
    /// Target per-point noise band RMS (length ≤ [`RESYNTH_MAX_ENV_POINTS`]).
    pub noise_bands: Vec<[f32; RESYNTH_NOISE_BANDS]>,
}

/// Compact sinusoidal + band-noise note model stored in the Loro doc.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResynthModel {
    /// Display name of the source note (e.g. `"piano_c4"`).
    pub source_name: String,
    /// Detected original fundamental frequency in Hz (`20.0..=4000.0`).
    pub f0_hz: f32,
    /// Nearest MIDI note (`0..=127`) for `f0_hz`.
    pub root_key: u8,
    /// Original note duration in seconds (`0.02..=10.0`).
    pub duration_sec: f32,
    /// Compact partials (length ≤ [`RESYNTH_MAX_PARTIALS`]).
    pub partials: Vec<ResynthPartial>,
    /// Per-point residual noise RMS across 10 octave bands (length ≤ [`RESYNTH_MAX_ENV_POINTS`]).
    pub noise_bands: Vec<[f32; RESYNTH_NOISE_BANDS]>,
    /// Optional derived ~30 ms attack audio blob id in [`Project::audio`].
    pub attack_audio: Option<String>,
    /// Attack splice length in ms (`0.0..=100.0`, default `30.0`).
    pub attack_ms: f32,
    /// Spectral brightness tilt in dB/octave (`-12.0..=12.0`, default `0.0`).
    pub brightness: f32,
    /// Decay time stretch factor (`0.25..=4.0`, default `1.0`).
    pub decay_stretch: f32,
    /// Optional envelope freeze time in seconds (`0.0..=duration_sec`).
    pub freeze_sec: Option<f32>,
    /// Morph blend toward `morph_target` (`0.0..=1.0`, default `0.0`).
    pub morph_amount: f32,
    /// Optional secondary note model to morph toward.
    pub morph_target: Option<Box<ResynthMorphTarget>>,
}

impl Default for ResynthModel {
    fn default() -> Self {
        Self {
            source_name: "note".to_string(),
            f0_hz: 261.6256,
            root_key: 60,
            duration_sec: 1.0,
            partials: vec![ResynthPartial {
                freq_ratio: 1.0,
                gain: 1.0,
                env: vec![0.6, 0.4, 0.2, 0.0],
            }],
            noise_bands: Vec::new(),
            attack_audio: None,
            attack_ms: 30.0,
            brightness: 0.0,
            decay_stretch: 1.0,
            freeze_sec: None,
            morph_amount: 0.0,
            morph_target: None,
        }
    }
}

impl ResynthModel {
    /// Compress a full [`rdaw_analysis::NoteModel`] into a compact document
    /// [`ResynthModel`] (at most [`RESYNTH_MAX_PARTIALS`] partials and
    /// [`RESYNTH_MAX_ENV_POINTS`] envelope points).
    pub fn from_analysis(
        source_name: String,
        analysis: &rdaw_analysis::NoteModel,
        attack_audio: Option<String>,
    ) -> Self {
        let f0 = analysis.f0_hz.clamp(20.0, 4000.0);
        let midi = (69.0 + 12.0 * (f64::from(f0) / 440.0).log2())
            .round()
            .clamp(0.0, 127.0) as u8;
        let duration_sec = analysis.duration_sec.clamp(0.02, 10.0);
        let n_env = analysis.num_frames.clamp(2, RESYNTH_MAX_ENV_POINTS);

        let resample_env = |src: &[f32]| -> Vec<f32> {
            if src.is_empty() {
                return vec![0.0; n_env];
            }
            let last = src.len() - 1;
            (0..n_env)
                .map(|i| {
                    let pos = if n_env > 1 {
                        (i as f64 / (n_env - 1) as f64) * last as f64
                    } else {
                        0.0
                    };
                    let idx0 = (pos.floor() as usize).min(last);
                    let idx1 = (idx0 + 1).min(last);
                    let frac = (pos - idx0 as f64) as f32;
                    let v = src[idx0] * (1.0 - frac) + src[idx1] * frac;
                    if v.is_finite() {
                        v.clamp(0.0, 2.0)
                    } else {
                        0.0
                    }
                })
                .collect()
        };

        let mut partials: Vec<ResynthPartial> = analysis
            .partials
            .iter()
            .take(RESYNTH_MAX_PARTIALS)
            .map(|p| ResynthPartial {
                freq_ratio: (p.mean_freq_hz / f0).clamp(0.25, 128.0),
                gain: 1.0,
                env: resample_env(&p.amp),
            })
            .collect();
        if partials.is_empty() {
            partials.push(ResynthPartial {
                freq_ratio: 1.0,
                gain: 1.0,
                env: vec![0.5, 0.25, 0.0],
            });
        }

        let noise_bands: Vec<[f32; RESYNTH_NOISE_BANDS]> = if analysis.noise_bands.is_empty() {
            Vec::new()
        } else {
            let last = analysis.noise_bands.len() - 1;
            (0..n_env)
                .map(|i| {
                    let pos = if n_env > 1 {
                        (i as f64 / (n_env - 1) as f64) * last as f64
                    } else {
                        0.0
                    };
                    let idx0 = (pos.floor() as usize).min(last);
                    let idx1 = (idx0 + 1).min(last);
                    let frac = (pos - idx0 as f64) as f32;
                    std::array::from_fn(|b| {
                        let v = analysis.noise_bands[idx0][b] * (1.0 - frac)
                            + analysis.noise_bands[idx1][b] * frac;
                        if v.is_finite() {
                            v.clamp(0.0, 2.0)
                        } else {
                            0.0
                        }
                    })
                })
                .collect()
        };

        Self {
            source_name: source_name.chars().take(NAME_MAX_CHARS).collect(),
            f0_hz: f0,
            root_key: midi,
            duration_sec,
            partials,
            noise_bands,
            attack_audio,
            attack_ms: 30.0,
            brightness: 0.0,
            decay_stretch: 1.0,
            freeze_sec: None,
            morph_amount: 0.0,
            morph_target: None,
        }
    }
}

/// A hosted VST3 plugin, named by class id only — never by a path: a
/// path in the doc would let a peer pick which native code loads.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PluginRef {
    /// VST3 class id, 32 uppercase hex characters.
    pub uid: String,
    /// Display name, kept so a machine without the plugin can name it.
    pub name: String,
    /// The plugin's own saved state, base64. Never serialized to UI or
    /// tool replies — it can be megabytes.
    #[serde(skip)]
    pub state: Option<String>,
}

/// One hosted plugin in a [`Project`] — see [`Project::plugins`].
#[derive(Debug, Clone, Copy)]
pub struct PluginSlot<'a> {
    /// The effect id, or the track id for an instrument.
    pub id: &'a str,
    /// The strip an effect sits on (track id, return id or `"master"`);
    /// `None` for a track's instrument.
    pub strip: Option<&'a str>,
    /// Which plugin.
    pub plugin: &'a PluginRef,
    /// Normalized 0–1 values by param id, applied after `plugin.state`.
    pub params: &'a BTreeMap<String, f64>,
}

impl Project {
    /// Every hosted plugin: instruments and inserts, all strips.
    pub fn plugins(&self) -> Vec<PluginSlot<'_>> {
        let instruments = self.tracks.iter().filter_map(|t| match &t.kind {
            TrackKind::Instrument {
                instrument: Instrument::Plugin { plugin, params },
            } => Some(PluginSlot {
                id: &t.id,
                strip: None,
                plugin,
                params,
            }),
            _ => None,
        });
        let strips = self
            .tracks
            .iter()
            .map(|t| (t.id.as_str(), &t.strip))
            .chain(self.returns.iter().map(|r| (r.id.as_str(), &r.strip)))
            .chain(std::iter::once(("master", &self.master)));
        let effects = strips.flat_map(|(sid, strip)| {
            strip.fx.iter().filter_map(move |e| {
                Some(PluginSlot {
                    id: &e.id,
                    strip: Some(sid),
                    plugin: e.plugin.as_ref()?,
                    params: &e.params,
                })
            })
        });
        instruments.chain(effects).collect()
    }
}

/// A sampler's playback mode. Serde-tagged by `"type"`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SamplerMode {
    /// A drum kit: a set of one-shot pads keyed by MIDI note.
    Kit {
        /// The kit's pads.
        pads: Vec<Pad>,
    },
    /// One sample pitched across the keyboard: note key `k` plays at
    /// `2^((k - root) / 12)` so `root` plays the sample at its original
    /// pitch.
    Melodic {
        /// Sample reference: `"kit:<name>"` for the bundled starter kit,
        /// an `AudioId` for imported audio, or a library path reference.
        sample: String,
        /// MIDI note 0–127 at which the sample plays unpitched.
        root: u8,
    },
}

/// One drum pad in a kit sampler. Fields after `gain_db` default when a
/// doc or JSON payload predates them, so old projects still load.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pad {
    /// Unique pad id (short random string, stable across peers).
    pub id: String,
    /// MIDI note that triggers this pad, 0–127.
    pub key: u8,
    /// Sample reference: `"kit:<name>"` for the bundled starter kit, an
    /// `AudioId` for imported audio, or a library path reference.
    pub sample: String,
    /// Pad gain in dB, within [`PAD_GAIN_MIN_DB`]..=[`PAD_GAIN_MAX_DB`].
    pub gain_db: f64,
    /// Stereo pan, [`PAD_PAN_MIN`]..=[`PAD_PAN_MAX`]; default 0 (center).
    #[serde(default)]
    pub pan: f64,
    /// Pitch offset in semitones, [`PAD_PITCH_MIN`]..=[`PAD_PITCH_MAX`];
    /// default 0.
    #[serde(default)]
    pub pitch: f64,
    /// Sample start as a fraction of the sample length, 0..=1; default 0.
    /// Always < `end`.
    #[serde(default)]
    pub start: f64,
    /// Sample end as a fraction of the sample length, 0..=1; default 1.
    /// Always > `start`.
    #[serde(default = "pad_end_default")]
    pub end: f64,
    /// Attack time in milliseconds, 0..=[`PAD_ATTACK_MAX_MS`]; default 0.
    #[serde(default)]
    pub attack_ms: f64,
    /// Decay time in milliseconds, 0..=[`PAD_DECAY_MAX_MS`]; default 0.
    #[serde(default)]
    pub decay_ms: f64,
    /// Sustain level 0..=1; default 1.
    #[serde(default = "pad_sustain_default")]
    pub sustain: f64,
    /// Release time in milliseconds, 0..=[`PAD_RELEASE_MAX_MS`];
    /// default [`PAD_RELEASE_DEFAULT_MS`].
    #[serde(default = "pad_release_default")]
    pub release_ms: f64,
    /// Choke group 0..=[`PAD_CHOKE_MAX`]; 0 = none. Pads sharing a group
    /// cut each other (the closed hat chokes the open hat).
    #[serde(default)]
    pub choke: u8,
    /// Playback mode; default one-shot.
    #[serde(default)]
    pub mode: PadMode,
    /// Pad muted (silenced during playback and render); default `false`.
    #[serde(default)]
    pub mute: bool,
    /// Pad soloed (while any pad on the kit is soloed, non-solo pads
    /// are silenced); default `false`.
    #[serde(default)]
    pub solo: bool,
}

impl Default for Pad {
    /// The defaults commands write and materialize assumes: centered,
    /// unpitched, full sample, no envelope, no choke, one-shot, unmuted,
    /// unsoloed. `id` and `sample` are empty — every real pad needs both.
    fn default() -> Self {
        Self {
            id: String::new(),
            key: 0,
            sample: String::new(),
            gain_db: 0.0,
            pan: 0.0,
            pitch: 0.0,
            start: 0.0,
            end: pad_end_default(),
            attack_ms: 0.0,
            decay_ms: 0.0,
            sustain: pad_sustain_default(),
            release_ms: pad_release_default(),
            choke: 0,
            mode: PadMode::default(),
            mute: false,
            solo: false,
        }
    }
}

const fn pad_end_default() -> f64 {
    1.0
}

const fn pad_sustain_default() -> f64 {
    1.0
}

const fn pad_release_default() -> f64 {
    PAD_RELEASE_DEFAULT_MS
}

/// How a pad plays its sample. Serializes as `"one_shot"` or `"gated"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PadMode {
    /// Play the sample to the end regardless of the note length (default).
    #[default]
    OneShot,
    /// Stop the sample at note-off (the release stage still applies).
    Gated,
}

impl PadMode {
    /// Every variant — the `values` list `list_param_descriptors`
    /// reports for `mode`.
    pub const ALL: &'static [PadMode] = &[PadMode::OneShot, PadMode::Gated];

    /// The wire/doc string (`"one_shot"` or `"gated"`).
    pub fn as_str(&self) -> &'static str {
        match self {
            PadMode::OneShot => "one_shot",
            PadMode::Gated => "gated",
        }
    }
}

/// A slot: a stack of pattern alternatives attached to one track. Clips
/// point at a slot, so switching the active alternative retargets every
/// linked clip at once.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Slot {
    /// Unique slot id (same as its key in [`Project::slots`]).
    pub id: String,
    /// Track this slot belongs to (id in [`Project::tracks`]).
    pub track: String,
    /// Alternative pattern ids (keys in [`Project::patterns`]), never empty.
    pub variants: Vec<String>,
    /// Index into `variants` of the pattern currently played by linked
    /// clips; always < `variants.len()`.
    pub active: usize,
    /// Index into `variants` marked as the keeper (the one to keep when the
    /// stack is cleaned), if any. Always < `variants.len()` when set.
    pub keeper: Option<usize>,
}

/// A pattern: a named grid of notes that loops over `length_ticks`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pattern {
    /// Unique pattern id (same as its key in [`Project::patterns`]).
    pub id: String,
    /// Display name, always non-empty.
    pub name: String,
    /// Loop length in ticks ([`PATTERN_LEN_MIN`]..=[`PATTERN_LEN_MAX`],
    /// a multiple of [`PATTERN_LEN_STEP`]).
    pub length_ticks: u64,
    /// Swing amount 0..=1 (0 = straight; applied at schedule time).
    pub swing: f64,
    /// Per-row step counts for the step sequencer: MIDI key (0–127) →
    /// steps (1..= the pattern's step count `length_ticks /
    /// [`STEP_TICKS`]). Rows without an entry use the pattern's step
    /// count; `toggle_step` on a row of length `L` writes/removes at
    /// every position ≡ `step` (mod `L`) across the pattern.
    #[serde(default)]
    pub row_lengths: BTreeMap<u8, u32>,
    /// The notes, unordered at the doc level.
    pub notes: Vec<Note>,
    /// How the pattern was created.
    pub origin: PatternOrigin,
    /// How the notes are played: per-note gestures over the written notes
    /// (`set_performance`). Empty = played as written.
    #[serde(default)]
    pub performance: Performance,
}

/// A pattern's performance layer (docs/ideas/player-plan.md): gestures by
/// note id that every instrument follows as far as it can. The written notes
/// never change; `on: false` plays them flat for A/B.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Performance {
    /// false = play the written notes flat (the A/B bypass).
    pub on: bool,
    /// Gestures by note id. Ids of deleted notes are dropped at materialize.
    pub notes: BTreeMap<String, NotePerformance>,
}

impl Default for Performance {
    fn default() -> Self {
        Self {
            on: true,
            notes: BTreeMap::new(),
        }
    }
}

/// Max points in a [`NotePerformance`] curve.
pub const PERF_CURVE_MAX_POINTS: usize = 32;
/// `shift_ms` range: room for rubato that adds up over a phrase.
pub const PERF_SHIFT_MS_MAX: f32 = 2000.0;
/// `gate` range.
pub const PERF_GATE_MIN: f32 = 0.05;
/// Let-ring on plucked strings rings several written lengths.
pub const PERF_GATE_MAX: f32 = 16.0;
/// Curve time range in ms from the note's (shifted) onset.
pub const PERF_CURVE_MS_MAX: f32 = 12_000.0;
/// `bend` range in cents.
pub const PERF_BEND_CENTS_MAX: f32 = 2400.0;

/// One note's gestures; all optional.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct NotePerformance {
    /// Ms late (+) or early (−), ±2000.
    #[serde(skip_serializing_if = "is_zero_f32")]
    pub shift_ms: f32,
    /// Length × written, 0.05–16.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gate: Option<f32>,
    /// Pitch: ≤32 `[ms 0–12000, cents ±2400]` points, linear.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub bend: Vec<[f32; 2]>,
    /// Added to `bend`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vibrato: Option<Vibrato>,
    /// Loudness: ≤32 `[ms, 0–1]` points, linear.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub expr: Vec<[f32; 2]>,
    /// Legato from the note before (one-note lines).
    #[serde(skip_serializing_if = "is_false")]
    pub slur: bool,
}

fn is_zero_f32(v: &f32) -> bool {
    *v == 0.0
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// Vibrato: starts after `delay_ms`, fades in over `ramp_ms`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Vibrato {
    /// 0–12000.
    #[serde(default)]
    pub delay_ms: f32,
    /// 0–12000.
    #[serde(default)]
    pub ramp_ms: f32,
    /// 0.5–12.
    pub rate_hz: f32,
    /// Peak cents, 0–200.
    pub depth_cents: f32,
    /// Rate at the note end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_end_hz: Option<f32>,
}

impl NotePerformance {
    /// Out-of-range or non-finite fields, as messages naming the valid
    /// range. Empty = valid. Commands reject on any; materialize clamps.
    pub fn problems(&self) -> Vec<String> {
        let mut p = Vec::new();
        let bad = |v: f32, lo: f32, hi: f32| !v.is_finite() || v < lo || v > hi;
        if bad(self.shift_ms, -PERF_SHIFT_MS_MAX, PERF_SHIFT_MS_MAX) {
            p.push(format!("shift_ms {} must be −2000–2000", self.shift_ms));
        }
        if let Some(g) = self.gate {
            if bad(g, PERF_GATE_MIN, PERF_GATE_MAX) {
                p.push(format!("gate {g} must be 0.05–16"));
            }
        }
        for (name, pts, lo, hi) in [
            (
                "bend",
                &self.bend,
                -PERF_BEND_CENTS_MAX,
                PERF_BEND_CENTS_MAX,
            ),
            ("expr", &self.expr, 0.0, 1.0),
        ] {
            if pts.len() > PERF_CURVE_MAX_POINTS {
                p.push(format!("{name} has {} points, max 32", pts.len()));
            }
            for (i, [ms, v]) in pts.iter().enumerate() {
                if bad(*ms, 0.0, PERF_CURVE_MS_MAX) || bad(*v, lo, hi) {
                    p.push(format!(
                        "{name}[{i}] [{ms}, {v}] must be [0–12000 ms, {lo}–{hi}]"
                    ));
                }
            }
        }
        if let Some(v) = &self.vibrato {
            if bad(v.delay_ms, 0.0, PERF_CURVE_MS_MAX) || bad(v.ramp_ms, 0.0, PERF_CURVE_MS_MAX) {
                p.push("vibrato delay_ms/ramp_ms must be 0–12000".into());
            }
            if bad(v.rate_hz, 0.5, 12.0) || v.rate_end_hz.is_some_and(|r| bad(r, 0.5, 12.0)) {
                p.push("vibrato rate_hz/rate_end_hz must be 0.5–12".into());
            }
            if bad(v.depth_cents, 0.0, 200.0) {
                p.push(format!(
                    "vibrato depth_cents {} must be 0–200",
                    v.depth_cents
                ));
            }
        }
        p
    }

    /// Clamp every field into range (non-finite → neutral) and sort curve
    /// points by time. Used on untrusted doc data.
    pub fn clamp(&mut self) {
        let c = |v: f32, lo: f32, hi: f32, d: f32| if v.is_finite() { v.clamp(lo, hi) } else { d };
        self.shift_ms = c(self.shift_ms, -PERF_SHIFT_MS_MAX, PERF_SHIFT_MS_MAX, 0.0);
        self.gate = self.gate.map(|g| c(g, PERF_GATE_MIN, PERF_GATE_MAX, 1.0));
        for (pts, lo, hi) in [
            (&mut self.bend, -PERF_BEND_CENTS_MAX, PERF_BEND_CENTS_MAX),
            (&mut self.expr, 0.0, 1.0),
        ] {
            pts.truncate(PERF_CURVE_MAX_POINTS);
            pts.retain(|[ms, v]| ms.is_finite() && v.is_finite());
            for [ms, v] in pts.iter_mut() {
                *ms = ms.clamp(0.0, PERF_CURVE_MS_MAX);
                *v = v.clamp(lo, hi);
            }
            pts.sort_by(|a, b| a[0].total_cmp(&b[0]));
        }
        if let Some(v) = &mut self.vibrato {
            v.delay_ms = c(v.delay_ms, 0.0, PERF_CURVE_MS_MAX, 0.0);
            v.ramp_ms = c(v.ramp_ms, 0.0, PERF_CURVE_MS_MAX, 0.0);
            v.rate_hz = c(v.rate_hz, 0.5, 12.0, 5.5);
            v.rate_end_hz = v.rate_end_hz.map(|r| c(r, 0.5, 12.0, 5.5));
            v.depth_cents = c(v.depth_cents, 0.0, 200.0, 0.0);
        }
    }

    /// True when the note's sound changes inside the note (bend, vibrato
    /// or expression), not just its timing.
    pub fn shapes_sound(&self) -> bool {
        !self.bend.is_empty() || self.vibrato.is_some() || !self.expr.is_empty()
    }
}

/// How a pattern was created. Serde-tagged by `"type"`; the agent
/// origin arrives with its milestone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PatternOrigin {
    /// Written note-by-note by a human or a plain command.
    Manual,
    /// Rolled by `dice` from another pattern.
    Dice {
        /// The source pattern's id.
        parent: String,
        /// The seed used to choose the variation for the source and context.
        seed: u64,
        /// The `strength` arg the roll used, 0–1.
        strength: f64,
        /// The `focus` arg the roll used: `"rhythm"` | `"pitch"` |
        /// `"velocity"` | `"all"`.
        focus: String,
    },
    /// Transcribed from a hummed take by `hum_to_notes`.
    Hum,
    /// Transcribed from a beatboxed take by `beatbox_to_pattern`.
    Beatbox,
}

/// A single note inside a pattern.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Note {
    /// Unique note id inside its pattern (stable across peers).
    pub id: String,
    /// MIDI note number 0–127 (for kits: which pad to hit).
    pub key: u8,
    /// Note start in ticks from the pattern start.
    pub start: u64,
    /// Note length in ticks; always > 0.
    pub len: u64,
    /// Velocity 0..=1.
    pub vel: f64,
    /// Fine pitch offset in semitones.
    pub detune: f32,
}

/// One take of an audio clip: which imported file plays and how far
/// into it playback starts. A clip keeps every take so re-records and
/// alternates stay non-destructive; `Clip::AudioClip::active` picks
/// the one that sounds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Take {
    /// Audio id in [`Project::audio`] (an `import_audio` result).
    pub audio: String,
    /// Seconds into the source file where the clip begins playing
    /// (≥ 0, finite). `split_clip`/`trim_clip` advance it so kept
    /// audio keeps its absolute position.
    #[serde(default)]
    pub src_offset_sec: f64,
}

/// The default fade curve id written by `add_audio_clip` and assumed by
/// materialize when the doc carries none.
pub const DEFAULT_FADE_CURVE: &str = "linear";

/// Every fade curve id `set_clip_fades` accepts — `"linear"` (g = x),
/// `"equal_power"` (g = √x) and `"exponential"` (g = x²). The command
/// error lists these; materialize replaces an unknown id with
/// [`DEFAULT_FADE_CURVE`].
pub const FADE_CURVES: &[&str] = &["linear", "equal_power", "exponential"];

/// Lowest `gain_db` `set_clip_gain` accepts (materialize clamps below).
pub const CLIP_GAIN_MIN_DB: f64 = -60.0;

/// Highest `gain_db` `set_clip_gain` accepts (materialize clamps above).
pub const CLIP_GAIN_MAX_DB: f64 = 24.0;

/// A clip placed on a track's timeline. Serde-tagged by `"type"`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Clip {
    /// Plays a slot's active pattern for `len` ticks. Clips sharing one slot
    /// are linked: they always play the same alternative.
    PatternClip {
        /// Unique clip id (stable across peers).
        id: String,
        /// The slot this clip plays (id in [`Project::slots`]).
        slot: String,
        /// Clip start on the track timeline, in ticks.
        start: u64,
        /// Clip length in ticks; always > 0.
        len: u64,
        /// Ticks into the pattern loop where the clip begins playing,
        /// always < the active pattern's `length_ticks` (materialize
        /// wraps out-of-range values into the loop). `split_clip` and
        /// `trim_clip` adjust it so kept notes stay at their absolute
        /// position; default 0 = the clip starts at the pattern top.
        #[serde(default)]
        offset: u64,
        /// Clip muted (skipped by the scheduler).
        muted: bool,
    },
    /// Plays imported audio files for `len` ticks — audio tracks only
    /// (materialize drops one on an instrument track). Not linked to a
    /// slot: `takes` holds every recorded alternative, `active` picks
    /// the playing one.
    AudioClip {
        /// Unique clip id (stable across peers).
        id: String,
        /// Alternative takes, never empty (materialize drops the clip
        /// when no take references a live [`Project::audio`] id).
        takes: Vec<Take>,
        /// Index into `takes` of the take that plays; always
        /// < `takes.len()` (materialize clamps out-of-range to 0).
        #[serde(default)]
        active: usize,
        /// Clip start on the track timeline, in ticks.
        start: u64,
        /// Clip length in ticks; always > 0.
        len: u64,
        /// Clip gain in dB (0 = unity), [`CLIP_GAIN_MIN_DB`]..=[`CLIP_GAIN_MAX_DB`]
        /// — negative attenuates. Materialize clamps a finite value
        /// outside that range to the nearest bound and a non-finite
        /// one to 0.
        #[serde(default)]
        gain_db: f32,
        /// Fade-in length in ticks from the clip start; 0 = none.
        #[serde(default)]
        fade_in: u64,
        /// Fade-out length in ticks at the clip end; 0 = none.
        #[serde(default)]
        fade_out: u64,
        /// Fade curve id; default [`DEFAULT_FADE_CURVE`].
        #[serde(default = "default_fade_curve")]
        fade_curve: String,
        /// Clip muted (skipped by the engine).
        muted: bool,
    },
}

/// Warp a pattern-relative start `t` (ticks) by a pattern's swing:
/// inside each 8th-note cell of 480 ticks (measured from the pattern
/// start) the map is piecewise-linear — `[0,240]→[0,240+d]` and
/// `[240,480]→[240+d,480]` with `d = swing × 80` ticks — so every 2nd
/// 16th is delayed while even 16ths and the cell end never move (swing
/// 1.0 = triplet feel: a 16th at 240 lands at 320; 0.5 lands at 280).
/// Monotonic with fixed cell ends, so a warped start stays inside its
/// cell and can never cross the clip or pattern end. The document notes
/// are never touched.
pub fn swing_warp(t: u64, d: f64) -> f64 {
    let tp = (t % 480) as f64;
    let warped = if tp <= 240.0 {
        tp * (240.0 + d) / 240.0
    } else {
        240.0 + d + (tp - 240.0) * (240.0 - d) / 240.0
    };
    (t - t % 480) as f64 + warped
}

fn default_fade_curve() -> String {
    DEFAULT_FADE_CURVE.to_string()
}

/// A mixer strip: channel volume/pan, sends into the return buses, and
/// an insert FX chain (docs/architecture.md §3.1, docs/product.md §6.6).
///
/// `mute`/`solo` are authoritative on return buses and the master
/// strip only — on [`Track::strip`] they mirror `Track::mute`/
/// `Track::solo`, which stay the source of truth.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Strip {
    /// Channel volume in dB, [`STRIP_VOLUME_MIN_DB`]..=
    /// [`STRIP_VOLUME_MAX_DB`] (−120 stands in for −inf); default 0
    /// (unity gain).
    pub volume_db: f64,
    /// Stereo pan, [`STRIP_PAN_MIN`]..=[`STRIP_PAN_MAX`]; default 0
    /// (center).
    pub pan: f64,
    /// Send level in dB per return bus, keyed by [`ReturnBus::id`],
    /// each within [`SEND_MIN_DB`]..=[`SEND_MAX_DB`]. A send pointing
    /// at a return that no longer exists is dropped at materialize.
    pub sends: BTreeMap<String, f64>,
    /// Insert chain in signal order, at most [`STRIP_FX_MAX`] entries.
    pub fx: Vec<Effect>,
    /// Strip muted — authoritative on returns/master only.
    pub mute: bool,
    /// Strip soloed — authoritative on returns/master only.
    pub solo: bool,
}

impl Default for Strip {
    /// Unity gain, centered, empty sends and chain, unmuted.
    fn default() -> Self {
        Self {
            volume_db: 0.0,
            pan: 0.0,
            sends: BTreeMap::new(),
            fx: Vec::new(),
            mute: false,
            solo: false,
        }
    }
}

impl Strip {
    /// The master strip a project materializes with when the doc
    /// carries none: the [`Default`] strip plus the stock limiter at
    /// [`MASTER_LIMITER_CEILING_DB`] dBFS (docs/product.md §6.6).
    pub fn default_master() -> Self {
        Self {
            fx: vec![crate::effects::default_effect(
                EffectKind::Limiter,
                MASTER_LIMITER_ID,
            )],
            ..Self::default()
        }
    }
}

/// One parameter declared by a Pandora DSP program.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PandoraParamDesc {
    /// Parameter identifier used in `set_effect_param` and automation lanes.
    pub id: String,
    /// Human display label.
    pub name: String,
    /// Inclusive minimum.
    pub min: f64,
    /// Inclusive maximum.
    pub max: f64,
    /// Default value.
    pub default: f64,
    /// Optional display unit (`"Hz"`, `"ms"`, `"dB"`, …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

/// Persisted DSP state for an [`EffectKind::Pandora`] slot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PandoraEffect {
    /// Display name of the active DSP program.
    pub name: String,
    /// Pandora DSP source code (always a valid, compiling program).
    pub source: String,
    /// Declared parameters extracted at compile time.
    pub params_schema: Vec<PandoraParamDesc>,
    /// Optional library program id this was loaded from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset_id: Option<String>,
}

/// One insert effect in a [`Strip::fx`] chain.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Effect {
    /// Unique effect id (short random string, stable across peers).
    pub id: String,
    /// Which processor the slot runs.
    pub kind: EffectKind,
    /// Param values by id — the product §6.6 names (`"mix"`,
    /// `"ceiling_db"`, …), validated at materialize against the
    /// [`crate::effects::effect_params`] table for `kind`: unknown ids
    /// drop, out-of-range values clamp, missing ids fill from defaults.
    pub params: BTreeMap<String, f64>,
    /// Bypassed: the slot passes audio through untouched.
    pub bypass: bool,
    /// Compressor sidechain source: a `project.tracks[].id`; `None`
    /// when the effect has no sidechain input.
    pub sidechain: Option<String>,
    /// The hosted plugin when `kind` is `plugin`; `None` otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<PluginRef>,
    /// The programmable DSP state when `kind` is `pandora`; `None` otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pandora: Option<PandoraEffect>,
}

/// The effect kinds a strip slot can hold. Serializes snake_case
/// (`"eq"`, `"reverb"`, `"delay"`, `"compressor"`, `"limiter"`, `"pandora"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectKind {
    /// 4-band EQ plus HPF/LPF.
    Eq,
    /// Algorithmic reverb.
    Reverb,
    /// Tempo-synced or free-running delay.
    Delay,
    /// Compressor (optionally sidechained).
    Compressor,
    /// Brickwall limiter.
    Limiter,
    /// Programmable DSP environment (Pandora).
    Pandora,
    /// A hosted VST3 plugin — added with `add_plugin_effect`, so it is
    /// not in [`EffectKind::ALL`].
    Plugin,
}

impl EffectKind {
    /// Every variant — the `values` list `add_effect` accepts and
    /// `list_effect_kinds` describes.
    pub const ALL: &'static [EffectKind] = &[
        EffectKind::Eq,
        EffectKind::Reverb,
        EffectKind::Delay,
        EffectKind::Compressor,
        EffectKind::Limiter,
        EffectKind::Pandora,
    ];

    /// The wire/doc string (`"eq"`, `"reverb"`, …).
    pub fn as_str(&self) -> &'static str {
        match self {
            EffectKind::Eq => "eq",
            EffectKind::Reverb => "reverb",
            EffectKind::Delay => "delay",
            EffectKind::Compressor => "compressor",
            EffectKind::Limiter => "limiter",
            EffectKind::Pandora => "pandora",
            EffectKind::Plugin => "plugin",
        }
    }

    /// Parses a wire string; `None` for anything else — materialize
    /// drops the effect, commands turn it into an `invalid_args`
    /// listing [`EffectKind::ALL`].
    pub fn parse(s: &str) -> Option<EffectKind> {
        EffectKind::ALL
            .iter()
            .chain(&[EffectKind::Plugin])
            .copied()
            .find(|k| k.as_str() == s)
    }

    /// The human display name (`"EQ"`, `"Compressor"`, …) —
    /// `list_effect_kinds`' `"name"` field.
    pub fn display_name(&self) -> &'static str {
        match self {
            EffectKind::Eq => "EQ",
            EffectKind::Reverb => "Reverb",
            EffectKind::Delay => "Delay",
            EffectKind::Compressor => "Compressor",
            EffectKind::Limiter => "Limiter",
            EffectKind::Pandora => "Pandora",
            EffectKind::Plugin => "Plugin",
        }
    }
}

/// A send/return bus: one [`Strip`] every track can feed via
/// `Strip::sends`; the bus's own strip holds the shared FX (a fresh
/// project ships "Reverb" and "Delay" returns, docs/product.md §6.6).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReturnBus {
    /// Unique return-bus id (short random string, stable across
    /// peers) — send levels key on it.
    pub id: String,
    /// Display name, always non-empty.
    pub name: String,
    /// The bus's channel strip; its `mute`/`solo` are authoritative
    /// here (unlike on tracks).
    pub strip: Strip,
}

/// An automation lane: a linear breakpoint curve that drives one
/// automatable parameter of its track over time (docs/product.md §6.7).
/// Written by `add_automation_lane`/`set_automation_points`/
/// `remove_automation_lane`; the engine reads it at playback time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AutomationLane {
    /// Unique lane id (short random string, stable across peers).
    pub id: String,
    /// What the lane drives — at most one lane per target per track.
    pub target: AutomationTarget,
    /// Breakpoints sorted by `ticks` (materialize sorts and dedupes —
    /// `set_automation_points` rejects duplicates instead). The value
    /// interpolates linearly between consecutive points; before the
    /// first and after the last the outermost value holds. Each
    /// `value` is in the target's native units and inside its range
    /// (materialize clamps untrusted data).
    pub points: Vec<AutomationPoint>,
}

/// What an [`AutomationLane`] drives — serde-tagged by `"kind"`
/// (`"volume"`, `"pan"`, `"send"`, `"instrument_param"`,
/// `"effect_param"`). Every target lives on the lane's own track;
/// `send` resolves against `project.returns` by id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AutomationTarget {
    /// The track's strip volume in dB
    /// ([`STRIP_VOLUME_MIN_DB`]..=[`STRIP_VOLUME_MAX_DB`]).
    Volume,
    /// The track's strip pan ([`STRIP_PAN_MIN`]..=[`STRIP_PAN_MAX`]).
    Pan,
    /// The send level into one return bus in dB
    /// ([`SEND_MIN_DB`]..=[`SEND_MAX_DB`]).
    Send {
        /// The return bus the send feeds (a `project.returns[].id`).
        return_id: String,
    },
    /// One numeric param of the track's instrument: a
    /// [`crate::params::SYNTH_PARAMS`] id on a synth, or `"root"`
    /// (0–127) on a melodic sampler. Kits, slicers and audio tracks
    /// have no automatable instrument params.
    InstrumentParam {
        /// The param id — the valid ids depend on the instrument kind
        /// (`list_param_descriptors` reports them).
        param: String,
    },
    /// One param of an effect on the track's strip.
    EffectParam {
        /// The effect id (a `strip.fx[].id` on the same track).
        effect: String,
        /// A param id of that effect's kind (`list_effect_kinds`).
        param: String,
    },
}

/// One breakpoint of an [`AutomationLane`]: the target's value at a
/// tick, linear to the next point.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AutomationPoint {
    /// Position on the track timeline in ticks (PPQ 960, 4/4: 1 bar =
    /// 3840, one 16th step = 240).
    pub ticks: u64,
    /// The target's value at `ticks` — in the target's native units
    /// (dB for volume/send, −1–1 for pan, the param's units otherwise).
    pub value: f64,
}
