//! The `Command`/`Query` wire format.
//!
//! Every user or agent action that mutates project state is a [`Command`];
//! every read is a [`Query`]. Both serialize as adjacently tagged JSON —
//! `{"cmd":"<snake_case_name>","args":{...}}` — which is the fixed wire
//! format the websocket server, MCP tools, and the UI rely on. Every variant
//! is a struct variant (even with no fields) so `"args":{}` always parses.
//!
//! The doc comments on variants are user documentation *and* LLM tool
//! descriptions: state what the command does, units, valid ranges, and give
//! a JSON example. `ui/src/gen/tools.json` is generated from these.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};

use crate::model::{AutomationPoint, AutomationTarget, EnergyPoint, PadMode};

/// `deserialize_with` for `Option<Option<T>>` command fields: plain
/// serde maps a present `null` to `None`, merging it with "field
/// absent". Wrapping the parse in `Some` keeps the three cases apart —
/// absent → `None` (keep current), `null` → `Some(None)` (clear),
/// value → `Some(Some(v))` (set).
fn deserialize_some<'de, T, D>(deserializer: D) -> Result<Option<T>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    T::deserialize(deserializer).map(Some)
}

/// `SetInstrumentParam::value`'s JSON-schema override. The wire field
/// stays `serde_json::Value` — any JSON parses and reaches the
/// command, which rejects wrong types with the helpful param
/// error — but the generated tool schema should only promise what is
/// accepted: a number or a string.
fn instrument_param_value_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({ "type": ["number", "string"] })
}

/// Which continuous parameter a [`Command::PreviewParam`] moves.
///
/// The variants mirror the committed setters they validate against:
/// `set_track_volume`, `set_track_pan`, `set_send`, `set_effect_param`
/// and `set_instrument_param`. Values use the same native units and
/// ranges as those commands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PreviewParamTarget {
    /// A strip fader: a track id, a return-bus id, or `"master"`.
    TrackVolume {
        /// Id of the strip to move.
        track: String,
    },
    /// A strip pan knob: a track id, a return-bus id, or `"master"`.
    TrackPan {
        /// Id of the strip to move.
        track: String,
    },
    /// A track send into a return bus.
    Send {
        /// Id of the sending track.
        track: String,
        /// Id of the return bus the send feeds.
        return_id: String,
    },
    /// One parameter of a built-in or Pandora effect slot.
    EffectParam {
        /// Id of the strip holding the effect: a track, return, or `"master"`.
        track: String,
        /// Id of the effect slot.
        effect: String,
        /// Effect param id.
        param: String,
    },
    /// One numeric parameter of a synth instrument.
    InstrumentParam {
        /// Id of the instrument track.
        track: String,
        /// Synth param id.
        param: String,
    },
}

/// A mutation of project state, dispatched via
/// [`Core::dispatch`](crate::Core::dispatch).
///
/// Wire format: `{"cmd":"<snake_case name>","args":{...}}`. `args` may be
/// `{}` when the command has no parameters. Optional fields default when
/// omitted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "cmd", content = "args", rename_all = "snake_case")]
pub enum Command {
    /// Set the project tempo.
    ///
    /// `bpm`: beats per minute, a finite number, 40–300 inclusive.
    /// Undoable. One command = one history entry = one undo step.
    ///
    /// Example: `{"cmd":"set_tempo","args":{"bpm":90}}`
    SetTempo {
        /// Beats per minute, 40–300 inclusive.
        bpm: f64,
    },

    /// Set the project's musical key.
    ///
    /// `root`: note root — a letter A–G with an optional `#` or `b`
    /// accidental, case-insensitive (`"a"`, `"Db"`, `"F#"` all work;
    /// flats are stored as the enharmonic sharp, `"Db"` → `"C#"`).
    /// `scale`: one of `major`, `minor`, `dorian`, `phrygian`,
    /// `lydian`, `mixolydian`, `locrian`, `harmonic_minor`,
    /// `melodic_minor`, `major_pentatonic`, `minor_pentatonic`,
    /// `blues`, `chromatic` (case-insensitive). Unknown roots/scales
    /// error and list the valid values. The key is a label only — it
    /// does not transpose anything; `scale_notes`/`chord_notes` spell
    /// notes in it. Returns `{"key":{"root","scale"}}`. Undoable.
    ///
    /// Example: `{"cmd":"set_key","args":{"root":"A","scale":"minor"}}`
    SetKey {
        /// Note root: A–G plus optional `#`/`b`, e.g. `"A"`, `"F#"`,
        /// `"Bb"`.
        root: String,
        /// Scale id: `major`, `minor`, `dorian`, `phrygian`, `lydian`,
        /// `mixolydian`, `locrian`, `harmonic_minor`, `melodic_minor`,
        /// `major_pentatonic`, `minor_pentatonic`, `blues`, `chromatic`.
        scale: String,
    },

    /// Rename the project.
    ///
    /// `name`: display name, 1–100 characters after trimming whitespace.
    /// Undoable.
    ///
    /// Example: `{"cmd":"rename_project","args":{"name":"Boom bap idea"}}`
    RenameProject {
        /// New project name, 1–100 characters after trimming.
        name: String,
    },

    /// Undo the last undoable change made by this peer.
    ///
    /// Returns `{"undone":true|false}` — `false` means nothing was left to
    /// undo and is not an error. Undo writes NEW ops; history stays
    /// append-only. Only this peer's changes are undone (multiplayer-safe).
    /// Cannot run while a transaction is open (`begin_tx` … `end_tx`).
    ///
    /// Example: `{"cmd":"undo","args":{}}`
    Undo {},

    /// Redo the last undone change made by this peer.
    ///
    /// Returns `{"redone":true|false}` — `false` means nothing was left to
    /// redo and is not an error. Cannot run while a transaction is open.
    ///
    /// Example: `{"cmd":"redo","args":{}}`
    Redo {},

    /// Begin a transaction: every command until `end_tx` is grouped into ONE
    /// undo step and one logical edit.
    ///
    /// `label`: human-readable name for the group shown in history, e.g.
    /// `"Agent: make a boom bap beat"`. Must be non-empty after trimming.
    /// Nested transactions are not allowed — call `end_tx` before starting
    /// another.
    ///
    /// The transaction belongs to the origin that opened it: while it is
    /// open, doc-writing commands from another origin are refused with
    /// `tx_open` (doc-free commands like `play`, `show` or `select` still
    /// run for anyone), so one turn stays exactly one undo step.
    ///
    /// Example: `{"cmd":"begin_tx","args":{"label":"Agent: make a beat"}}`
    BeginTx {
        /// Label for the grouped undo step, non-empty after trimming.
        label: String,
    },

    /// End the transaction opened by `begin_tx`.
    ///
    /// Only the origin that opened the transaction may close it: a
    /// different `agent:` origin is refused with `tx_open`. A `user:`
    /// origin may force-close ANY open transaction — the escape hatch
    /// for a dead agent that left one open.
    ///
    /// Errors if no transaction is open — call `begin_tx` first.
    ///
    /// Example: `{"cmd":"end_tx","args":{}}`
    EndTx {},

    /// Discard the current project and start the default project:
    /// "Untitled" at 90 BPM, one instrument track "Drums" with the
    /// starter kit's 8 core pads (kick, snare, clap, closed/open hat,
    /// rim, tom, shaker — the 8 step-sequencer rows), one empty
    /// 16-step (1-bar / 3840-tick) pattern and a pattern clip at bar 1
    /// ready to play.
    ///
    /// NOT undoable — the defaults are the new document's ground state.
    /// Clears the saved project path and the undo history. Cannot run
    /// while a transaction is open.
    ///
    /// Example: `{"cmd":"new_project","args":{}}`
    NewProject {},

    /// Save the project to a directory on disk (writes `project.loro`
    /// inside it; creates the directory if missing).
    ///
    /// `path`: project directory. If omitted, the directory of the last
    /// save/open is used; if there is none, the call errors and you must
    /// pass `path`. NOT undoable.
    ///
    /// Example: `{"cmd":"save_project","args":{"path":"/home/me/beats/song1"}}`
    SaveProject {
        /// Project directory. Omit to reuse the last saved/opened directory.
        #[serde(default)]
        path: Option<String>,
    },

    /// Open a project previously saved with `save_project`.
    ///
    /// `path`: project directory containing `project.loro`. Errors name the
    /// exact file path tried. NOT undoable; replaces the current project
    /// entirely. Cannot run while a transaction is open.
    ///
    /// Example: `{"cmd":"open_project","args":{"path":"/home/me/beats/song1"}}`
    OpenProject {
        /// Project directory containing `project.loro`.
        path: String,
    },

    /// List the change history, newest first (powers the history scrubber).
    ///
    /// `limit`: max entries returned, 1–1000, default 50. Each entry is
    /// `{id, origin, message, timestamp, peer}`. `origin` is `"user:<peer>"`,
    /// `"agent:<peer>"`, or null for foreign changes.
    ///
    /// Example: `{"cmd":"list_history","args":{"limit":20}}`
    ListHistory {
        /// Maximum number of entries, 1–1000, default 50.
        #[serde(default)]
        limit: Option<u32>,
    },

    /// Preview a history moment without touching the live project.
    ///
    /// `moment`: an `id` from `list_history` (a change's
    /// `"<counter>@<peer>"` id; an unknown id errors and lists the
    /// newest valid ids — call `list_history` to pick one). While a
    /// preview is active the engine plays the project exactly as it
    /// was at that moment and `get_context` returns that moment's
    /// project snapshot (with `"previewing":"<id>"` at top level) in
    /// place of the live project; the live document is never
    /// modified.
    /// Pass `null` (or omit `moment`) to exit the preview and return
    /// to the live project.
    ///
    /// VIEW command: no document write, NOT undoable, no history
    /// entry, safe inside a `begin_tx`…`end_tx` group. Any later
    /// command that changes the document clears the preview
    /// automatically; transport commands (`play`, `stop`,
    /// `set_playhead`, `set_loop`, `set_metronome`) keep it, so you
    /// can play the moment back. Returns
    /// `{"previewing":"<id>"|null,"message":"<label>"}` — `message` is
    /// the moment's commit label.
    ///
    /// Example: `{"cmd":"preview_moment","args":{"moment":"12@9876543210"}}`
    PreviewMoment {
        /// A history `id` from `list_history`, or `null` to exit the
        /// preview.
        #[serde(default)]
        moment: Option<String>,
    },

    /// Restore the project to a history moment, as new ops.
    ///
    /// `moment`: an `id` from `list_history` (an unknown id errors and
    /// lists the newest valid ids — call `list_history` to pick one).
    /// The project becomes exactly what it was right after that
    /// change: tracks, patterns, clips, tempo, key, sections. History
    /// stays append-only — nothing is deleted or rewritten, so the
    /// moment's entries and everything after them are still there
    /// (undo brings the pre-restore project back). Chat messages
    /// posted after the moment are kept. Returns
    /// `{"restored":"<id>","label":"<label>"}` — `label` is the
    /// moment's commit label. Undoable: ONE undo step, committed as
    /// `Restore: <label>`.
    ///
    /// Example: `{"cmd":"restore_moment","args":{"moment":"12@9876543210"}}`
    RestoreMoment {
        /// A history `id` from `list_history`.
        moment: String,
    },

    /// Create a named branch — a fork of the project you can switch to
    /// and merge back later — WITHOUT switching to it.
    ///
    /// `name`: branch name, 1–64 characters after trimming. Must be
    /// unique (the error lists the existing names) and must not be a
    /// path — no `/`, `\`, control characters, `"."` or `".."`.
    /// `from_moment`: optional `id` from `list_history` — the new
    /// branch starts from that history version instead of the current
    /// state ("branch from here" on the scrubber); an unknown id
    /// errors and lists the newest valid ids, like `preview_moment`.
    /// The initial branch is `main` (id `"main"`).
    ///
    /// Returns `{"branch_id","name"}`. NOT undoable, no history entry
    /// (the branch is a new document fork; the live project is
    /// untouched). Use `switch_branch` to work on it and
    /// `merge_branch` to bring its edits back.
    ///
    /// Example: `{"cmd":"create_branch","args":{"name":"idea-2"}}`
    CreateBranch {
        /// New branch name, 1–64 characters, unique, no path characters.
        name: String,
        /// Optional `list_history` id to fork the branch from.
        #[serde(default)]
        from_moment: Option<String>,
    },

    /// Switch the live project to another branch.
    ///
    /// `branch`: a branch id or name from `list_branches` (id wins when
    /// both match; unknown values error and list the valid ids + names).
    /// The branch you were on keeps all its edits — the docs swap, they
    /// are never copied or replayed. Returns `{"current","name"}`.
    ///
    /// NOT undoable, no history entry. **Switching resets undo/redo**:
    /// a fresh undo stack binds to the new branch, so `undo` after a
    /// switch never reaches into the other branch's edits. Any active
    /// `preview_moment` is cleared. Cannot run while a transaction is
    /// open (`begin_tx`…`end_tx`) — call `end_tx` first. Switching to
    /// the branch you are already on is a no-op.
    ///
    /// Example: `{"cmd":"switch_branch","args":{"branch":"idea-2"}}`
    SwitchBranch {
        /// Branch id or name to switch to.
        branch: String,
    },

    /// List the project's branches and which one is live.
    ///
    /// Returns `{"current","branches":[{id,name,base,heads}]}` —
    /// `current` is the live branch id, `base`/`heads` are
    /// `"<counter>@<peer>"` frontier ids in `list_history` style
    /// (`base` = the fork point, `heads` = the branch's tip). Read
    /// only, no history entry.
    ///
    /// Example: `{"cmd":"list_branches","args":{}}`
    ListBranches {},

    /// Merge one branch's edits into another (the current branch by
    /// default).
    ///
    /// `from` / `into`: branch ids or names from `list_branches`
    /// (unknown values error and list the valid ids + names); `into`
    /// omitted = the current branch. Loro merges automatically: every
    /// entity edited on either side survives. When both sides changed
    /// the same entity differently (the same note moved to two places,
    /// a delete racing an edit), the merge reports a semantic
    /// `"conflicts"` list — `{"id","entity","entity_id","kind",
    /// "fields","ours","theirs","merged"}` — also visible in
    /// `get_context` → `conflicts`; resolve each with
    /// `resolve_conflict`. One `list_history` entry labeled
    /// `Merge <from name> into <into name>` is written on `into`.
    /// Returns `{"merged":true,"from","into","changed_entities","conflicts"}`.
    ///
    /// NOT undoable (the imported branch ops are remote ops — undo is
    /// local-peer-scoped). Cannot run while a transaction is open.
    ///
    /// Example: `{"cmd":"merge_branch","args":{"from":"idea-2"}}`
    MergeBranch {
        /// Branch id or name to merge from.
        from: String,
        /// Branch id or name to merge into; defaults to the current branch.
        #[serde(default)]
        into: Option<String>,
    },

    /// Pick a side for an open merge conflict.
    ///
    /// `conflict_id`: an id from `merge_branch`'s returned
    /// `"conflicts"` or `get_context` → `conflicts` (short strings like
    /// `"cf1"`); an unknown id errors and lists the open ids. `pick`:
    /// `"ours"` — the value the merge-target (`into`) branch had — or
    /// `"theirs"` — the value the merged-in (`from`) branch had;
    /// anything else errors naming the two valid picks. The pick is
    /// written through the normal commit path as ONE undoable history
    /// entry labeled `Resolve conflict: <entity> <entity_id>`, and the
    /// conflict is removed — also when the merged value already equals
    /// the pick (`changed` may then be false).
    ///
    /// Conflicts are runtime state — not saved, not synced — and are
    /// cleared by `switch_branch`, `new_project` and `open_project`.
    /// Returns `{"resolved","pick","entity","entity_id","open_conflicts"}`.
    ///
    /// Example: `{"cmd":"resolve_conflict","args":{"conflict_id":"cf1","pick":"theirs"}}`
    ResolveConflict {
        /// Open conflict id, e.g. `"cf1"` (see `get_context` → `conflicts`).
        conflict_id: String,
        /// `"ours"` (the merge-target branch's value) or `"theirs"`
        /// (the merged-in branch's value).
        pick: String,
    },

    /// Add a track to the project.
    ///
    /// `kind`: `"instrument"` or `"audio"`. `instrument_preset`: which
    /// instrument the track loads — `"starter_kit"` (default; a 12-pad
    /// drum kit on GM keys: kick, 808 kick, snare, clap, rim,
    /// closed/open hat, shaker, tom, two percs, crash), `"synth_basic"`
    /// (a saw-wave subtractive synth), `"808"` (a mono gliding sine
    /// bass synth), `"osmium"` / `"osmium_bass"` / `"osmium_pad"`
    /// (DVN-1 Osmium, a virtual-analog multi-oscillator synth),
    /// `"sampler_melodic"` (one sample pitched across
    /// the keyboard), `"gm_000"` … `"gm_127"` (the 128 General MIDI
    /// melodic programs, 0-based; `list_instruments_and_presets` names
    /// them), or `"gm_percussion_standard"` (the standard GM drum key
    /// map); instrument tracks only — passing it for an audio
    /// track errors. `"slicer"` is NOT accepted here — it needs an
    /// imported audio file; add a plain instrument track, then
    /// `set_instrument` with `{"preset":"slicer","audio":"<audio_id>"}`.
    /// `name`: display name, 1–100 characters; defaults
    /// per preset to `"Drums"`, `"Synth"`, `"808"`, `"Osmium"`,
    /// `"Osmium Bass"`, `"Osmium Pad"`, `"Sampler"`, or
    /// `"Audio"` for an audio track (then `" 2"`, …). `index`:
    /// insertion position in the track list, 0 = first; defaults to
    /// appending at the end and is clamped to the end if larger.
    /// Returns `{"track_id":"<id>"}`. Undoable.
    ///
    /// Example: `{"cmd":"add_track","args":{"kind":"instrument","instrument_preset":"synth_basic"}}`
    AddTrack {
        /// Track kind: `"instrument"` or `"audio"`.
        kind: String,
        /// Instrument preset id: `"starter_kit"` (default),
        /// `"synth_basic"`, `"808"`, `"osmium"`, `"osmium_bass"`,
        /// `"osmium_pad"`, `"sampler_melodic"`, a General MIDI melodic
        /// program `"gm_000"` … `"gm_127"`, or
        /// `"gm_percussion_standard"`. Instrument tracks only — omit
        /// for `"audio"`.
        #[serde(default)]
        instrument_preset: Option<String>,
        /// Display name, 1–100 characters after trimming. Defaults to
        /// the preset's name (`"Drums"`, `"Synth"`, `"808"`,
        /// `"Osmium"`, `"Osmium Bass"`, `"Osmium Pad"`, `"Sampler"`)
        /// or `"Audio"` for an audio track, then `" 2"`,
        /// `" 3"`, … when taken.
        #[serde(default)]
        name: Option<String>,
        /// Insertion index into the track list. Default: end.
        /// Values beyond the track count are clamped to the end.
        #[serde(default)]
        index: Option<u32>,
    },

    /// Remove a track and everything only it owns.
    ///
    /// `track`: id of an existing track (a `project.tracks[].id` from
    /// `get_context`; an unknown id errors and lists the valid ones).
    /// Removing a track also removes its clips, its slots, and the
    /// patterns only those slots hold — no dangling slot or pattern is
    /// left behind. Other tracks' data is never touched: a pattern a
    /// surviving slot also references stays. Returns
    /// `{"removed":true}`. Undoable — the whole removal is one undo
    /// step and restores track, clips, slots and patterns.
    ///
    /// Example: `{"cmd":"remove_track","args":{"track":"t3f9k1"}}`
    RemoveTrack {
        /// Id of the track to remove.
        track: String,
    },

    /// Rename a track.
    ///
    /// `track`: id of an existing track (a `project.tracks[].id` from
    /// `get_context`; an unknown id errors and lists the valid ones).
    /// `name`: new display name, 1–100 characters after trimming
    /// whitespace. Setting the current name is a no-op:
    /// `changed:false`, no undo step. Returns
    /// `{"track_id":"<id>","name":"<name>"}`. Undoable.
    ///
    /// Example: `{"cmd":"rename_track","args":{"track":"t3f9k1","name":"Bass"}}`
    RenameTrack {
        /// Id of an existing track.
        track: String,
        /// New display name, 1–100 characters after trimming.
        name: String,
    },

    /// Set a track's palette color.
    ///
    /// `track`: id of an existing track (a `project.tracks[].id` from
    /// `get_context`; an unknown id errors and lists the valid ones).
    /// `color`: palette color index, 0–11 (an out-of-range value errors
    /// and states the range). Setting the current color is a no-op:
    /// `changed:false`, no undo step. Returns
    /// `{"track_id":"<id>","color":<index>}`. Undoable.
    ///
    /// Example: `{"cmd":"set_track_color","args":{"track":"t3f9k1","color":3}}`
    SetTrackColor {
        /// Id of an existing track.
        track: String,
        /// Palette color index, 0–11.
        color: u64,
    },

    /// Set a track's musical role (used by arrange helpers and taste).
    ///
    /// `track`: id of an existing track (a `project.tracks[].id` from
    /// `get_context`; an unknown id errors and lists the valid ones).
    /// `role`: one of `drums`, `bass`, `chords`, `lead`, `fx`, `vocal`,
    /// `other` (an unknown role errors and lists them). Setting the
    /// current role is a no-op: `changed:false`, no undo step. Returns
    /// `{"track_id":"<id>","role":"<role>"}`. Undoable.
    ///
    /// Example: `{"cmd":"set_track_role","args":{"track":"t3f9k1","role":"bass"}}`
    SetTrackRole {
        /// Id of an existing track.
        track: String,
        /// Track role: `drums`, `bass`, `chords`, `lead`, `fx`,
        /// `vocal` or `other`.
        role: String,
    },

    /// Move a track to a new position in the track list.
    ///
    /// `track`: id of an existing track (a `project.tracks[].id` from
    /// `get_context`; an unknown id errors and lists the valid ones).
    /// `index`: target index, 0 = first; values past the end clamp to
    /// the last position. Moving to the position the track already
    /// occupies is a no-op: `changed:false`, no undo step. Returns
    /// `{"track_id":"<id>","index":<index>}` — the effective index.
    /// Undoable.
    ///
    /// Example: `{"cmd":"move_track","args":{"track":"t3f9k1","index":0}}`
    MoveTrack {
        /// Id of an existing track.
        track: String,
        /// Target index, 0 = first; clamped to the last position.
        index: u64,
    },

    /// Mute or unmute a track.
    ///
    /// `track`: id of an existing track (a `project.tracks[].id` from
    /// `get_context`; an unknown id errors and lists the valid ones).
    /// `mute`: `true` silences the track at playback and render —
    /// the engine never schedules its notes. Setting the current
    /// value is a no-op: `changed:false`, no undo step. Returns
    /// `{"track_id":"<id>","mute":<bool>}`. Undoable.
    ///
    /// Example: `{"cmd":"set_track_mute","args":{"track":"t3f9k1","mute":true}}`
    SetTrackMute {
        /// Id of an existing track.
        track: String,
        /// `true` mutes the track, `false` unmutes it.
        mute: bool,
    },

    /// Solo or unsolo a track.
    ///
    /// `track`: id of an existing track (a `project.tracks[].id` from
    /// `get_context`; an unknown id errors and lists the valid ones).
    /// `solo`: `true` solos the track — while at least one track is
    /// soloed, every non-solo track is silent at playback and render.
    /// Setting the current value is a no-op: `changed:false`, no undo
    /// step. Returns `{"track_id":"<id>","solo":<bool>}`. Undoable.
    ///
    /// Example: `{"cmd":"set_track_solo","args":{"track":"t3f9k1","solo":true}}`
    SetTrackSolo {
        /// Id of an existing track.
        track: String,
        /// `true` solos the track, `false` unsolos it.
        solo: bool,
    },

    /// Arm or disarm an audio track for recording.
    ///
    /// `track`: id of an existing AUDIO track (a `project.tracks[].id`
    /// whose kind is `"audio"` — an instrument track errors and lists
    /// the audio track ids; an unknown id errors and lists every
    /// track). `arm`: `true` record-arms the track — the next
    /// `start_recording` captures onto every armed track. Setting the
    /// current value is a no-op: `changed:false`, no undo step.
    /// Returns `{"track_id":"<id>","arm":<bool>}`. Undoable.
    ///
    /// Example: `{"cmd":"set_track_arm","args":{"track":"t3f9k1","arm":true}}`
    SetTrackArm {
        /// Id of an existing audio track.
        track: String,
        /// `true` record-arms the track, `false` disarms it.
        arm: bool,
    },

    /// Turn input monitoring on or off on an audio track.
    ///
    /// `track`: id of an existing AUDIO track (see `set_track_arm` —
    /// an instrument track errors and lists the audio track ids; an
    /// unknown id errors and lists every track). `monitor`: `true`
    /// passes the armed input through the track so the performer hears
    /// it while recording. Setting the current value is a no-op:
    /// `changed:false`, no undo step. Returns
    /// `{"track_id":"<id>","monitor":<bool>}`. Undoable.
    ///
    /// Example: `{"cmd":"set_track_monitor","args":{"track":"t3f9k1","monitor":true}}`
    SetTrackMonitor {
        /// Id of an existing audio track.
        track: String,
        /// `true` monitors the input, `false` stops monitoring.
        monitor: bool,
    },

    /// Create a pattern on a track, plus the slot that owns it.
    ///
    /// `track`: id of an existing track (see `get_context` →
    /// `project.tracks[].id`; an unknown id errors and lists the valid
    /// ones). `name`: display name, 1–100 characters; defaults to
    /// `"Pattern 1"`, `"Pattern 2"`, … `length_ticks`: pattern length in
    /// ticks (PPQ 960, 4/4: 1 bar = 3840, one 16th step = 240). Must be a
    /// multiple of 240 within 240–245760 (64 bars); default 3840 (1 bar).
    /// Creates the pattern (empty, swing 0, origin `manual`) and a slot on
    /// the track holding it as the only alternative.
    /// Returns `{"pattern_id":"<id>","slot_id":"<id>"}`. Undoable.
    ///
    /// Example: `{"cmd":"create_pattern","args":{"track":"t3f9k1","length_ticks":7680}}`
    CreatePattern {
        /// Id of the track that owns the new slot.
        track: String,
        /// Display name, 1–100 characters after trimming. Defaults to
        /// `"Pattern N"` for the smallest free N.
        #[serde(default)]
        name: Option<String>,
        /// Pattern length in ticks: multiple of 240 within 240–245760.
        /// Default 3840 (one bar).
        #[serde(default)]
        length_ticks: Option<u64>,
    },

    /// Append notes to a pattern.
    ///
    /// `pattern`: id of an existing pattern (a key of
    /// `get_context` → `project.patterns`, or `create_pattern` →
    /// `pattern_id`; an unknown id errors and lists the valid ones).
    /// `notes`: note objects appended in order — `key` is a MIDI note
    /// 0–127 (starter kit GM keys 35–70), `start` the offset in ticks from
    /// the pattern start with 0 ≤ start < the pattern's `length_ticks`,
    /// `len` ≥ 1 ticks (PPQ 960, 4/4: 1 bar = 3840, one 16th step = 240),
    /// `vel` 0–1 default 0.8, `detune` semitones default 0. The whole call
    /// is validated first: one bad note rejects everything and the error
    /// names `notes[<index>]` plus the valid range. Returns
    /// `{"note_ids":[...]}` in input order. Undoable.
    ///
    /// Example: `{"cmd":"add_notes","args":{"pattern":"p3f9k1","notes":[{"key":36,"start":0,"len":240},{"key":36,"start":960,"len":240,"vel":0.9}]}}`
    AddNotes {
        /// Id of an existing pattern.
        pattern: String,
        /// Notes to append, in order. At least one required.
        notes: Vec<NewNote>,
    },

    /// Remove notes from a pattern.
    ///
    /// `pattern`: id of an existing pattern. `note_ids`: ids of notes in
    /// that pattern (from `add_notes` → `note_ids` or `get_pattern` →
    /// `notes[].id`); every id must exist or the whole call errors and
    /// lists valid ids. Returns `{"removed":<count>}`. Undoable.
    ///
    /// Example: `{"cmd":"remove_notes","args":{"pattern":"p3f9k1","note_ids":["t1-3","t1-4"]}}`
    RemoveNotes {
        /// Id of an existing pattern.
        pattern: String,
        /// Ids of the notes to delete. At least one required.
        note_ids: Vec<String>,
    },

    /// Change fields of existing notes in a pattern.
    ///
    /// `pattern`: id of an existing pattern. `updates`: objects
    /// `{id, key?, start?, len?, vel?, detune?}` — the `id` of an existing
    /// note plus only the fields to change. Unknown ids or out-of-range
    /// values reject the whole call; the error names `updates[<index>]`
    /// and the valid range (same rules as `add_notes`: key 0–127, start
    /// < the pattern's `length_ticks`, len ≥ 1, vel 0–1, detune finite).
    /// Returns `{"updated":<count>}`. Undoable.
    ///
    /// Example: `{"cmd":"update_notes","args":{"pattern":"p3f9k1","updates":[{"id":"t1-3","vel":0.5},{"id":"t1-4","start":480}]}}`
    UpdateNotes {
        /// Id of an existing pattern.
        pattern: String,
        /// Per-note updates. At least one required.
        updates: Vec<NoteUpdate>,
    },

    /// Play notes like a musician: per-note gestures over the unchanged
    /// written notes. `notes`: `[{id, gestures|null}]` (null clears).
    /// `on`: false = flat (A/B). GM/SoundFont, Synth/Osmium and Resynth
    /// follow all gestures. Samplers follow timing only. VST3 uses note
    /// expression or single-note MIDI controls if supported.
    /// `hear` reads shifts as early/late. Undoable. `phrase`: many notes at once.
    ///
    /// `phrase`: gestures for many notes at once — `scoop`, `fall`,
    /// `shift`, `vibrato`, `gate`, `slur` (legato: one attack for a one-note
    /// line with rests ≤ a 16th; chords and kits keep theirs) — on `all`, `phrase_starts` or
    /// `phrase_ends`. They merge into each note's gestures (a scoop keeps
    /// a fall and vice versa; on very short notes the later one wins); the
    /// reply lists the ids each one touched.
    /// E.g. `"phrase":{"gestures":[{"type":"scoop"},{"type":"fall"},{"type":"shift","ms":18}]}`.
    ///
    /// Example: `{"cmd":"set_performance","args":{"pattern":"p3f9k1","notes":[{"id":"t1-3","gestures":{"bend":[[0,-80],[90,0]]}}]}}`
    SetPerformance {
        /// Id of an existing pattern.
        pattern: String,
        /// Notes to set or clear.
        #[serde(default)]
        notes: Vec<NoteGestures>,
        /// Omitted = unchanged.
        #[serde(default)]
        on: Option<bool>,
        /// `{note_ids?,range?,gap?,gestures:[{type:scoop|fall,cents?,ms?}|{type:shift,ms}
        /// |{type:vibrato,rate_hz?,depth_cents?,delay_ms?}|{type:gate,value}|{type:slur,on?}],
        /// style?:singer|balkan_clarinet|jazz_horn|strings|guitar}`, each with
        /// `target`?: all|phrase_starts|phrase_ends.
        #[serde(default)]
        #[schemars(with = "Option<serde_json::Value>")]
        phrase: Option<PhraseGestures>,
    },

    /// Set a pattern's swing amount.
    ///
    /// `pattern`: id of an existing pattern (a key of
    /// `get_context` → `project.patterns`; an unknown id errors and lists
    /// the valid ones). `amount`: swing 0–1 inclusive — 0 is straight,
    /// 1 is maximum swing. Swing delays every 2nd 16th step at playback;
    /// it is not baked into the notes. Returns `{"swing":<amount>}`.
    /// Undoable.
    ///
    /// Example: `{"cmd":"set_swing","args":{"pattern":"p3f9k1","amount":0.5}}`
    SetSwing {
        /// Id of an existing pattern.
        pattern: String,
        /// Swing amount: a finite number, 0–1 inclusive.
        amount: f64,
    },

    /// Set a pattern's loop length.
    ///
    /// `pattern`: id of an existing pattern (an unknown id errors and
    /// lists the valid ones). `length_ticks`: new length in ticks — must
    /// be a multiple of 240 within 240–245760 (PPQ 960, 4/4: 1 bar =
    /// 3840, one 16th step = 240). Non-destructive: notes starting at or
    /// past the new length stay in the document, silent, and play again
    /// when the pattern grows back. Row lengths above the new step count
    /// read as the step count until then.
    ///
    /// `resize_clips`: when true, every clip that plays this pattern
    /// (its slot's ACTIVE alternative) and whose len equals the OLD
    /// pattern length gets the new length, in the same undo step;
    /// default false. Clips on a slot where this pattern is an inactive
    /// alternative are never touched or listed. Returns
    /// `{"length_ticks":<ticks>,"resized_clips":[<clip ids>],
    /// "shorter_clips":[<clip ids>]}` — `shorter_clips` lists linked
    /// clips still shorter than the new length (their tail stays
    /// silent); when non-empty a `"hint"` explains the fix (trim_clip
    /// or this command again with resize_clips:true). Undoable.
    ///
    /// Example: `{"cmd":"set_pattern_length","args":{"pattern":"p3f9k1","length_ticks":7680,"resize_clips":true}}`
    SetPatternLength {
        /// Id of an existing pattern.
        pattern: String,
        /// New pattern length in ticks: a multiple of 240 within
        /// 240–245760 (one bar is 3840).
        length_ticks: u64,
        /// When true, every clip that plays this pattern and whose len
        /// equals the OLD pattern length gets the new length, in the
        /// same undo step. Default false.
        #[serde(default)]
        resize_clips: Option<bool>,
    },

    /// Set the step count of one step-sequencer row (polymeter), or reset
    /// it to the pattern length.
    ///
    /// `pattern`: id of an existing pattern (an unknown id errors and
    /// lists the valid ones). `key`: the row's MIDI note, 0–127.
    /// `steps`: the row's step count, 1 to the pattern's step count
    /// (`length_ticks` / 240), or `null` (or omitted) to reset the row to
    /// the pattern length. Only affects what later `toggle_step` calls
    /// write: a row of length L toggles every position ≡ step (mod L)
    /// across the pattern. Existing notes are never rewritten — notes
    /// are the single source of truth. Returns
    /// `{"key":<key>,"row_length":<effective steps>}`. Undoable.
    ///
    /// Example: `{"cmd":"set_row_length","args":{"pattern":"p3f9k1","key":36,"steps":12}}`
    SetRowLength {
        /// Id of an existing pattern.
        pattern: String,
        /// The row's MIDI note number, 0–127.
        key: u64,
        /// Row step count, 1 to the pattern's step count; `null` resets
        /// the row to the pattern length.
        #[serde(default)]
        steps: Option<u64>,
    },

    /// Toggle one step-sequencer cell on a pattern row.
    ///
    /// `pattern`: id of an existing pattern (an unknown id errors and
    /// lists the valid ones). `key`: the row's MIDI note, 0–127. `step`:
    /// cell index, 0 to the row length − 1 (row length is set by
    /// `set_row_length` and defaults to the pattern's step count).
    /// Polymeter: the cell covers every position p in the pattern with
    /// p ≡ `step` (mod row length), so toggling writes or removes a note
    /// at each of those positions. If a note for `key` already starts at
    /// `step`×240 ticks, every `key` note starting at one of those
    /// positions is removed; otherwise a note (`len` 240) is added at
    /// each position that lacks one — `vel` 0–1 default 0.8, `detune`
    /// semitones default 0. Returns `{"on":<bool>,"note_ids":[...]}`:
    /// `on` is the cell's new state, `note_ids` the added or removed note
    /// ids. Undoable — the whole toggle is one undo step.
    ///
    /// Example: `{"cmd":"toggle_step","args":{"pattern":"p3f9k1","key":36,"step":0}}`
    ToggleStep {
        /// Id of an existing pattern.
        pattern: String,
        /// The row's MIDI note number, 0–127.
        key: u64,
        /// Cell index, 0 to the row length − 1.
        step: u64,
        /// Velocity 0–1 for notes this toggle adds; default 0.8.
        #[serde(default)]
        vel: Option<f64>,
        /// Pitch offset in semitones for notes this toggle adds; default 0.
        #[serde(default)]
        detune: Option<f32>,
    },

    /// Place a pattern clip on a track's timeline.
    ///
    /// `track`: id of an existing track. Pass exactly one of `slot` or
    /// `pattern`: `slot` is the id of a slot belonging to that track;
    /// `pattern` is a pattern id — the slot holding it is used instead.
    /// When the resolved slot belongs to a different track the call
    /// errors and lists this track's slots. `start`: clip start on the
    /// track timeline in ticks (≥ 0). `len`: clip length in ticks (> 0);
    /// defaults to the pattern's `length_ticks`. Linked clips share the
    /// slot, so they always play its active alternative. Returns
    /// `{"clip_id":"<id>"}`. Undoable.
    ///
    /// Example: `{"cmd":"add_pattern_clip","args":{"track":"t3f9k1","pattern":"p8c2d0","start":0}}`
    AddPatternClip {
        /// Id of the track the clip goes on.
        track: String,
        /// Id of a slot on that track. Mutually exclusive with `pattern`.
        #[serde(default)]
        slot: Option<String>,
        /// Id of a pattern; its slot is used. Mutually exclusive with
        /// `slot`.
        #[serde(default)]
        pattern: Option<String>,
        /// Clip start on the track timeline, in ticks (≥ 0).
        start: u64,
        /// Clip length in ticks (> 0). Default: the pattern's
        /// `length_ticks`.
        #[serde(default)]
        len: Option<u64>,
    },

    /// Place an audio clip on an audio track's timeline.
    ///
    /// `track`: id of an existing AUDIO track (an instrument track
    /// errors and lists the audio track ids; with none, add one with
    /// `add_track` `kind:"audio"` first). `audio`: id of an imported
    /// file — a key of `get_context` → `project.audio`, or
    /// `import_audio` → `audio_id` (an unknown id errors and lists the
    /// audio ids). `start`: clip start on the track timeline in ticks
    /// (≥ 0). `len`: clip length in ticks (> 0); default the file's
    /// length at the current tempo — a 2 s file at 120 BPM is one bar
    /// (3840 ticks, PPQ 960, 4/4). The clip gets one take
    /// `{audio, src_offset_sec: 0}` (active 0), gain 0 dB and no fades.
    /// Audio clips are not linked to slots — `make_slot_unique` does
    /// not apply. Move, trim, split, duplicate, delete and mute all
    /// work on them. Playback arrives in a later milestone: the engine
    /// skips audio clips for now. Returns `{"clip_id":"<id>"}`.
    /// Undoable.
    ///
    /// Example: `{"cmd":"add_audio_clip","args":{"track":"t3f9k1","audio":"a8c2d0","start":3840}}`
    AddAudioClip {
        /// Id of the audio track the clip goes on.
        track: String,
        /// Id of an imported audio file (a key of `project.audio`).
        audio: String,
        /// Clip start on the track timeline, in ticks (≥ 0).
        start: u64,
        /// Clip length in ticks (> 0). Default: the file's length in
        /// ticks at the current tempo.
        #[serde(default)]
        len: Option<u64>,
    },

    /// Move clips in time or to another track.
    ///
    /// `clips`: ids of existing clips — clip ids are unique across
    /// tracks (`get_track` → `track.clips[].id`); unknown ids error
    /// and list the valid clip ids grouped by track. `delta`: signed
    /// distance in ticks — positive moves later, negative earlier
    /// (PPQ 960, 4/4: 1 bar = 3840, one step = 240). Every clip shifts
    /// by the same delta. If any clip would land before tick 0 or past
    /// the maximum tick the whole call errors and names the allowed
    /// delta bounds. `delta` 0 is a no-op: `changed:false`, no undo
    /// step. `track`: optional destination track — every clip moves
    /// there (pattern clips need an instrument track, audio clips an
    /// audio track); a pattern clip keeps its slot when all clips of
    /// that slot move along, else it gets its own copy of the patterns.
    /// Returns `{"moved":<count>}`. Undoable — one call is one undo step.
    ///
    /// Example: `{"cmd":"move_clips","args":{"clips":["c3f9k1"],"delta":3840}}`
    MoveClips {
        /// Ids of the clips to move; at least one required.
        clips: Vec<String>,
        /// Ticks added to each start.
        delta: i64,
        #[serde(default)]
        track: Option<String>,
    },

    /// Trim a clip's edges (non-destructive).
    ///
    /// `clip`: id of an existing clip. `start`: new timeline start in
    /// ticks — moving it right drops the head and advances the clip's
    /// pattern offset (or, for an audio clip, every take's
    /// `src_offset_sec`), so the remaining content keeps its absolute
    /// timing; moving it left extends the clip, revealing earlier
    /// passes of the pattern loop (an audio clip's take offset clamps
    /// at 0 — nothing exists before the file's start). `len`: new
    /// length in ticks (≥ 1) — the right edge, freely extendable for
    /// pattern clips since the pattern loops. With only `start`, the
    /// clip end is kept (start must stay before it); with only `len`,
    /// the start is kept. One of the two is required. An audio clip's
    /// fades are clamped so `fade_in + fade_out` fits the new length.
    /// Returns `{"clip_id":"<id>","start":<ticks>,"len":<ticks>}`.
    /// Undoable.
    ///
    /// Example: `{"cmd":"trim_clip","args":{"clip":"c3f9k1","start":480,"len":3360}}`
    TrimClip {
        /// Id of the clip to trim.
        clip: String,
        /// New timeline start in ticks (≥ 0). The end is kept when
        /// `len` is omitted.
        #[serde(default)]
        start: Option<u64>,
        /// New clip length in ticks (≥ 1). The start is kept when
        /// `start` is omitted.
        #[serde(default)]
        len: Option<u64>,
    },

    /// Split a clip in two at a timeline tick.
    ///
    /// `clip`: id of an existing clip. `at`: absolute timeline tick,
    /// strictly inside the clip — the error reports the valid open
    /// range `(clip start, clip end)`. The head keeps the clip's id
    /// and start; the tail becomes a new linked clip on the same slot
    /// (same muted state) whose pattern offset keeps every note at its
    /// absolute position — rendering before and after the split is
    /// identical. On an audio clip every take's `src_offset_sec`
    /// advances by the head's length in seconds, and fades follow the
    /// edges: the head keeps `fade_in` (its `fade_out` becomes 0), the
    /// tail keeps `fade_out` (its `fade_in` becomes 0), each clamped
    /// to its own length. Returns
    /// `{"clip_ids":["<head_id>","<tail_id>"]}`.
    /// Undoable — the whole split is one undo step.
    ///
    /// Example: `{"cmd":"split_clip","args":{"clip":"c3f9k1","at":3840}}`
    SplitClip {
        /// Id of the clip to split.
        clip: String,
        /// Absolute timeline tick to split at, strictly inside the
        /// clip.
        at: u64,
    },

    /// Duplicate clips, here or on another track.
    ///
    /// `clips`: ids of existing clips (clip ids are unique across
    /// tracks; unknown ids error and list the valid clip ids grouped
    /// by track). Copies stay LINKED: they share the original's slot,
    /// so editing its pattern changes every linked clip — use
    /// `make_slot_unique` to fork one. `delta`: ticks added to each
    /// original's start (≥ 0); omitted, the copies land right after
    /// the selection — `max(clip end) − min(clip start)` over the
    /// given clips; negative moves copies earlier (none before tick 0).
    /// `track`: optional destination track (same kind rules as
    /// `move_clips`); pattern copies on another track get their own
    /// copy of the patterns, not linked. Copies keep the length,
    /// pattern offset and muted state. Returns `{"clip_ids":[...]}` —
    /// the new ids in input order. Undoable.
    ///
    /// Example: `{"cmd":"duplicate_clips","args":{"clips":["c3f9k1"],"delta":7680}}`
    DuplicateClips {
        /// Ids of the clips to copy; at least one required.
        clips: Vec<String>,
        /// Ticks added to each copy's start. Default: right after
        /// the selection.
        #[serde(default)]
        delta: Option<i64>,
        #[serde(default)]
        track: Option<String>,
    },

    /// Copy every clip that overlaps `[start, end)` to `to` (ticks,
    /// PPQ 960, 4/4: 1 bar = 3840, 1 beat = 960, 1 step = 240).
    ///
    /// `start`, `end`: source range `[start, end)` in ticks (`end > start`).
    /// `to`: destination start tick for the copied range — each copied
    /// clip keeps its offset from `start`, so content at `start + d`
    /// lands at `to + d`. A clip that crosses `start` or `end` is copied
    /// trimmed to the range while keeping its content at the same
    /// relative position (pattern offsets wrap into the pattern loop;
    /// audio take `src_offset_sec` advances by the trimmed head at the
    /// current tempo, and cut edges clear their fade). Pattern copies
    /// stay linked to the same slot, like `duplicate_clips`; audio clips
    /// keep their takes, gain and kept fades.
    /// `tracks`: optional list of track ids to include; omitted or
    /// `null` copies across all tracks (unknown track ids error and list
    /// the valid ones).
    /// Clips already at the target are left alone — copies are added on
    /// top. An empty range (no overlapping clips) copies nothing:
    /// `changed:false`, no undo step. Returns `{"clip_ids":[...]}`.
    /// Undoable — one call is one undo step.
    ///
    /// Example: `{"cmd":"duplicate_range","args":{"start":15360,"end":46080,"to":92160}}`
    DuplicateRange {
        /// Source range start in ticks (inclusive).
        start: u64,
        /// Source range end in ticks (exclusive; must be > `start`).
        end: u64,
        /// Destination start tick for the copied range.
        to: u64,
        /// Optional track ids to copy from; omitted or `null` = all tracks.
        #[serde(default)]
        tracks: Option<Vec<String>>,
    },

    /// Delete clips from their tracks.
    ///
    /// `clips`: ids of existing clips (clip ids are unique across
    /// tracks; unknown ids error and list the valid clip ids grouped
    /// by track). Only the clips go — the slots and patterns they
    /// referenced stay on the track. Returns `{"removed":<count>}`.
    /// Undoable — one call is one undo step.
    ///
    /// Example: `{"cmd":"delete_clips","args":{"clips":["c3f9k1","c9zz00"]}}`
    DeleteClips {
        /// Ids of the clips to delete; at least one required.
        clips: Vec<String>,
    },

    /// Mute or unmute clips.
    ///
    /// `clips`: ids of existing clips (clip ids are unique across
    /// tracks; unknown ids error and list the valid clip ids grouped
    /// by track). `muted`: `true` silences the clips at playback and
    /// render — the engine never schedules their notes; `false`
    /// restores them. When every listed clip already has that state
    /// the call is a no-op: `changed:false`, no undo step. Returns
    /// `{"updated":<count>,"muted":<bool>}`. Undoable.
    ///
    /// Example: `{"cmd":"set_clip_muted","args":{"clips":["c3f9k1"],"muted":true}}`
    SetClipMuted {
        /// Ids of the clips to mute or unmute; at least one required.
        clips: Vec<String>,
        /// `true` mutes the clips, `false` unmutes them.
        muted: bool,
    },

    /// Set an audio clip's gain in dB.
    ///
    /// `clip`: id of an existing AUDIO clip (a `"type":"audio_clip"`
    /// entry of `get_track` → `track.clips[]` — a pattern clip id
    /// errors saying so; an unknown id errors and lists the valid
    /// audio clip ids). `gain_db`: −60..=+24 dB, finite — 0 is unity,
    /// negative attenuates (−6 ≈ half amplitude, −60 ≈ silence),
    /// positive boosts. Out of range or non-finite errors naming the
    /// valid range. Setting the current value is a no-op:
    /// `changed:false`, no undo step. Returns
    /// `{"clip_id":"<id>","gain_db":<db>}`. Undoable.
    ///
    /// Example: `{"cmd":"set_clip_gain","args":{"clip":"c3f9k1","gain_db":-6.0}}`
    SetClipGain {
        /// Id of the audio clip.
        clip: String,
        /// New clip gain in dB, −60..=+24.
        gain_db: f64,
    },

    /// Set an audio clip's fades.
    ///
    /// `clip`: id of an existing AUDIO clip (a `"type":"audio_clip"`
    /// entry of `get_track` → `track.clips[]` — a pattern clip id
    /// errors saying so; an unknown id errors and lists the valid
    /// audio clip ids). `fade_in`: fade-in length in ticks from the
    /// clip start (PPQ 960; 0 = none). `fade_out`: fade-out length in
    /// ticks ending at the clip end (0 = none — the engine still
    /// applies its own short anti-click fade). `curve`: the shape both
    /// fades follow — one of `"linear"`, `"equal_power"`,
    /// `"exponential"`; an unknown id errors and lists them.
    /// `fade_in + fade_out` must be ≤ the clip's `len` (the error
    /// names that maximum). Omitted fields keep their current values;
    /// all three omitted errors with an example. Setting the current
    /// values is a no-op: `changed:false`, no undo step. Returns
    /// `{"clip_id":"<id>","fade_in":<ticks>,"fade_out":<ticks>,"curve":"<id>"}`.
    /// Undoable.
    ///
    /// Example: `{"cmd":"set_clip_fades","args":{"clip":"c3f9k1","fade_in":48,"fade_out":96,"curve":"equal_power"}}`
    SetClipFades {
        /// Id of the audio clip.
        clip: String,
        /// Fade-in length in ticks from the clip start (0 = none).
        #[serde(default)]
        fade_in: Option<u64>,
        /// Fade-out length in ticks ending at the clip end (0 = none).
        #[serde(default)]
        fade_out: Option<u64>,
        /// Fade curve id: `"linear"`, `"equal_power"` or
        /// `"exponential"`.
        #[serde(default)]
        curve: Option<String>,
    },

    /// Normalize audio clips to a peak level (non-destructive).
    ///
    /// `ids`: ids of existing AUDIO clips (`"type":"audio_clip"`
    /// entries of `get_track` → `track.clips[]` — an unknown id errors
    /// and lists the valid audio clip ids; a pattern clip id errors
    /// saying it needs an audio clip). For each clip the command
    /// decodes its active take's file, measures the peak of the region
    /// the clip actually plays (`src_offset_sec` plus the clip's
    /// length in seconds at the current tempo, PPQ 960), and sets
    /// `gain_db` so that peak lands on `target_db`. `target_db`:
    /// −60..=0 dBFS, default −1.0 — the usual just-below-full-scale
    /// headroom. Only `gain_db` changes — the audio file and every
    /// other clip field are untouched. Errors: a clip whose played
    /// region is silent is named in the error; a clip whose audio
    /// blob has not synced yet errors `audio_not_synced` (retry when
    /// sync finishes). Returns
    /// `{"normalized":[{"clip":"<id>","gain_db":<dB>}]}` in `ids`
    /// order. Undoable — all clips land in ONE undo step.
    ///
    /// Example: `{"cmd":"normalize_clips","args":{"ids":["c3f9k1","c9zz00"],"target_db":-1.0}}`
    NormalizeClips {
        /// Ids of the audio clips to normalize; at least one required.
        ids: Vec<String>,
        /// Target peak in dBFS, −60..=0 (default −1.0).
        #[serde(default)]
        target_db: Option<f64>,
    },

    /// Cut the silent parts out of audio clips (non-destructive).
    ///
    /// `ids`: ids of existing AUDIO clips (same resolution and errors
    /// as `normalize_clips`). For each clip, silence detection runs
    /// over the region it plays (the active take's file, from
    /// `src_offset_sec` for the clip's length in seconds at the
    /// current tempo): windows under `threshold_db` dBFS (default
    /// −50, −120..=0) lasting at least `min_silence_ms` (default 200,
    /// ≥ 1) count as silence. The clip is replaced by one clip per
    /// NON-silent span, each widened by `pad_ms` (default 10, ≥ 0)
    /// and clamped to the played region — overlapping widened spans
    /// merge. Every new clip keeps the source's track, takes, gain and
    /// muted state; each take's `src_offset_sec` advances so the audio
    /// keeps its absolute position (nothing is moved in time). Each
    /// new clip gets a `fade_ms` fade-in and fade-out (default 5 —
    /// minimum 5 ms, rounded UP to whole ticks so it never lands below
    /// 5 ms at any tempo, then clamped so `fade_in + fade_out ≤ len`).
    /// A clip with nothing silent stays untouched; a clip that is ALL
    /// silent errors — it is never deleted. The source audio file is
    /// never modified. Returns
    /// `{"stripped":[{"clip":"<source id>","clip_ids":[<new ids>]}]}`
    /// for the clips that were split. Undoable — every source clip is
    /// processed in ONE undo step.
    ///
    /// Example: `{"cmd":"strip_silence","args":{"ids":["c3f9k1"],"threshold_db":-50,"min_silence_ms":200,"pad_ms":10,"fade_ms":5}}`
    StripSilence {
        /// Ids of the audio clips to strip; at least one required.
        ids: Vec<String>,
        /// Silence threshold in dBFS, −120..=0 (default −50).
        #[serde(default)]
        threshold_db: Option<f64>,
        /// Minimum silence length in ms, ≥ 1 (default 200).
        #[serde(default)]
        min_silence_ms: Option<f64>,
        /// Padding kept around each non-silent span in ms, ≥ 0
        /// (default 10).
        #[serde(default)]
        pad_ms: Option<f64>,
        /// Fade-in/out length on each new clip in ms, ≥ 5 (default 5).
        #[serde(default)]
        fade_ms: Option<f64>,
    },

    /// Delete the timeline content inside a tick range (no ripple).
    ///
    /// `start`/`end`: the range on the timeline in ticks — `end` must
    /// be > `start` (PPQ 960, 4/4: 1 bar = 3840, one step = 240).
    /// `tracks`: ids of the tracks to edit — omitted, EVERY track is
    /// edited; an unknown id errors and lists the valid track ids.
    /// Clips fully inside the range are deleted; clips crossing an
    /// edge are trimmed to it; a clip spanning the whole range is
    /// split into two pieces. Works on pattern and audio clips alike:
    /// for audio clips the kept takes' `src_offset_sec` advance so the
    /// audio keeps its absolute position, and a cut edge gets no fade
    /// while a kept outer edge keeps its own (clamped to the new
    /// length). Later clips do NOT move — the range stays empty; move
    /// them with `move_clips` to close the gap. Returns
    /// `{"deleted":[<ids>],"trimmed":[<ids>],"created":[<new ids>]}`
    /// — all empty with `changed:false` when the range was already
    /// clear. Undoable — the whole range is ONE undo step.
    ///
    /// Example: `{"cmd":"delete_range","args":{"start":3840,"end":7680,"tracks":["t3f9k1"]}}`
    DeleteRange {
        /// Range start in ticks (≥ 0).
        start: u64,
        /// Range end in ticks (> `start`).
        end: u64,
        /// Ids of the tracks to edit. Default: every track.
        #[serde(default)]
        tracks: Option<Vec<String>>,
    },

    /// Give one clip its own stack of alternatives (break the link).
    ///
    /// `clip`: id of an existing clip. Linked clips share a slot, so
    /// editing its pattern changes all of them — this command forks
    /// the slot: a new slot on the same track whose variants are fresh
    /// copies of the old slot's patterns (same active and keeper
    /// index), and only this clip is repointed to it. Editing the new
    /// patterns then changes this clip alone; every other clip keeps
    /// playing the old slot. Returns
    /// `{"slot_id":"<id>","pattern_ids":[...]}` — the new slot and its
    /// pattern copies in variant order. Undoable — slot, patterns and
    /// the repoint land in one undo step.
    ///
    /// Example: `{"cmd":"make_slot_unique","args":{"clip":"c3f9k1"}}`
    MakeSlotUnique {
        /// Id of the clip to unlink.
        clip: String,
    },

    /// Add an alternative to a slot's stack.
    ///
    /// `slot`: id of an existing slot (a key of `get_context` →
    /// `project.slots`; an unknown id errors and lists the valid ones).
    /// `from`: how the alternative is made — `"copy_active"` (default):
    /// a fresh copy of the active pattern (new pattern id, new note ids
    /// — always a copy, never a shared reference); `"empty"`: a blank
    /// pattern with the active one's length and row setup, no notes;
    /// `"pattern"`: a fresh copy of `pattern_id` (required for this
    /// mode; any pattern in the project, not just this stack's).
    /// Passing `pattern_id` with any other `from` errors. The new
    /// pattern is appended to the stack and made active — linked clips
    /// share a slot, so every clip on it starts playing the new
    /// alternative. Returns `{"pattern_id":"<id>","index":<n>}` —
    /// `index` is the new variant's 0-based position. Undoable —
    /// pattern + slot update are one undo step.
    ///
    /// Example: `{"cmd":"add_alternative","args":{"slot":"sl3f9k1","from":"copy_active"}}`
    AddAlternative {
        /// Id of the slot to grow.
        slot: String,
        /// `"copy_active"` (default) | `"empty"` | `"pattern"`.
        #[serde(default)]
        from: Option<String>,
        /// Source pattern id — required when `from` is `"pattern"`,
        /// rejected otherwise.
        #[serde(default)]
        pattern_id: Option<String>,
    },

    /// Switch which alternative a slot's clips play.
    ///
    /// Pass exactly one of `slot` / `clip` — both or neither errors.
    /// `clip` resolves a pattern clip to its slot; an audio clip errors
    /// — audio clip alternatives are takes: use `set_active_take`.
    /// Linked clips share a slot, so a flip changes
    /// what EVERY clip on that slot plays, not just the one addressed.
    /// `index`: the variant to activate, 0 to `variants - 1` (an
    /// out-of-range index errors and states the valid range — read the
    /// stack with `get_slot`). `quantize`: when the switch lands while
    /// playing — `"now"`, `"beat"` or `"bar"` (default `"bar"`): the
    /// document records the new active index right away and the engine
    /// applies it at the next boundary, always in time. Returns
    /// `{"slot_id","index","quantize"}`. Undoable.
    ///
    /// Example: `{"cmd":"set_active_alternative","args":{"clip":"c3f9k1","index":1,"quantize":"bar"}}`
    SetActiveAlternative {
        /// Id of the slot to flip. Mutually exclusive with `clip`.
        #[serde(default)]
        slot: Option<String>,
        /// Id of a pattern clip whose slot to flip. Mutually exclusive
        /// with `slot`.
        #[serde(default)]
        clip: Option<String>,
        /// Variant index to activate, 0 to `variants - 1`.
        index: i64,
        /// `"now"` | `"beat"` | `"bar"` (default) — when the switch
        /// lands while playing.
        #[serde(default)]
        quantize: Option<String>,
    },

    /// Roll a seeded musical variation of a slot's active pattern.
    ///
    /// Pass the slot id and, optionally, a pattern clip that uses it.
    /// With a clip and default focus, pitched patterns get a short answer
    /// fitted to nearby sounding notes, and drum kits get an accent or
    /// fill that keeps the original groove. Slot-only and focused rolls
    /// use the mutator pipeline, with taste steering swing and velocity.
    /// The active pattern needs notes. The roll appends one active
    /// alternative for all linked clips, in one undo step.
    /// With `move` (recommended), the roll makes a named change you can
    /// clearly hear (a fill, a busier or sparser groove, an answer
    /// phrase, an arpeggio, ...) and the new alternative is named after
    /// it; strength sets how far it goes (0.5 is a good default).
    /// Returns `{"pattern_id","index","seed","changed_notes","taste_used","move"}`
    /// (`move` is null for classic rolls).
    ///
    /// Example: `{"cmd":"dice","args":{"slot":"sl3f9k1","move":"fill","strength":0.5}}`
    Dice {
        /// Id of the slot to vary.
        slot: String,
        /// Id of a pattern clip using this slot, for arrangement context.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clip: Option<String>,
        /// Variation intensity, 0–1.
        strength: f64,
        /// Reproducibility seed; omitted → derived, returned in the
        /// result either way.
        #[serde(default)]
        seed: Option<u64>,
        /// `"rhythm"` | `"pitch"` | `"velocity"` | `"all"`
        /// (default `"all"`).
        #[serde(default)]
        focus: Option<String>,
        /// `false` ignores the active taste profile (default `true`).
        /// Clip-context rolls use its velocity mean on the new notes.
        #[serde(default)]
        use_taste: Option<bool>,
        /// A named, clearly audible change. Drum kits: `"fill"`,
        /// `"busier"`, `"sparser"`, `"groove"`, `"halftime"`,
        /// `"remix"`. Pitched instruments: `"answer"`, `"busier"`,
        /// `"sparser"`, `"groove"`, `"octave"`, `"rhythm"`, `"arp"`,
        /// `"remix"`. `"surprise"` picks one by seed. Omit for the
        /// classic subtle mutation (`focus` applies only then).
        #[serde(default, rename = "move", skip_serializing_if = "Option::is_none")]
        variation: Option<String>,
    },

    /// Mark a slot's keeper — the alternative `clean_stack` preserves.
    ///
    /// `slot`: id of an existing slot. `index`: the variant to mark,
    /// 0 to `variants - 1` (an out-of-range index errors and states the
    /// valid range); `null` clears the keeper. Returns
    /// `{"slot_id","keeper"}` — `keeper` is the marked index or null.
    /// Also teaches the active taste profile (get_taste). Undoable.
    ///
    /// Example: `{"cmd":"set_keeper","args":{"slot":"sl3f9k1","index":2}}`
    SetKeeper {
        /// Id of the slot.
        slot: String,
        /// Variant index to mark, or `null` to clear the keeper.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_some"
        )]
        index: Option<Option<i64>>,
    },

    /// Collapse a slot's stack to its keeper only.
    ///
    /// `slot`: id of an existing slot. Keeps only the variant marked by
    /// `set_keeper`: `variants` becomes `[keeper]`, `active` and
    /// `keeper` become 0. With no keeper set the call errors and tells
    /// you to call `set_keeper` first, listing the valid indices. The
    /// removed patterns are deleted from the project — history still
    /// has them, so undo restores the whole stack. Returns
    /// `{"removed_pattern_ids":[...]}`. Also teaches the active taste
    /// profile (get_taste). Undoable.
    ///
    /// Example: `{"cmd":"clean_stack","args":{"slot":"sl3f9k1"}}`
    CleanStack {
        /// Id of the slot to clean.
        slot: String,
    },

    /// Remove one alternative from a slot's stack.
    ///
    /// `slot`: id of an existing slot. `index`: the variant to remove,
    /// 0 to `variants - 1`. Refused when it is the last one — a slot
    /// needs at least one alternative; delete the clips instead
    /// (`delete_clips`). `active` stays on the same pattern when it
    /// survives, else clamps to the shrunken stack; `keeper` shifts
    /// down, or clears when the keeper itself was removed. The removed
    /// pattern is deleted from the project — history still has it.
    /// Linked clips share the slot, so every clip follows the fix-up at
    /// once. Returns `{"slot_id","active","keeper","removed_pattern_id"}`.
    /// Undoable.
    ///
    /// Example: `{"cmd":"remove_alternative","args":{"slot":"sl3f9k1","index":1}}`
    RemoveAlternative {
        /// Id of the slot.
        slot: String,
        /// Variant index to remove, 0 to `variants - 1`.
        index: i64,
    },

    /// Pick which take of an audio clip sounds.
    ///
    /// `clip`: id of an existing AUDIO clip (a clip from `get_context`
    /// → `project.tracks[].clips[]` on an audio track; a pattern clip
    /// or unknown id errors and lists the audio clip ids by track).
    /// `take`: the take to activate, 0 to `takes - 1` — an
    /// out-of-range index errors and states the valid range and the
    /// clip's take count (the take stack grows by one each time a
    /// recording lands over the clip's range). Setting the active take
    /// again is a no-op: `changed:false`, no undo step. Returns
    /// `{"clip_id":"<id>","take":<index>}`. Undoable.
    ///
    /// Example: `{"cmd":"set_active_take","args":{"clip":"c3f9k1","take":1}}`
    SetActiveTake {
        /// Id of an existing audio clip.
        clip: String,
        /// Take index to activate, 0 to `takes - 1`.
        take: u32,
    },

    /// Add a named section to the ruler (Intro, Verse, Hook…).
    ///
    /// `name`: display name, 1–100 characters after trimming
    /// whitespace. `start`/`end`: the section's range on the timeline
    /// in ticks, 0 ≤ start < end (PPQ 960, 4/4: 1 bar = 3840, one 16th
    /// step = 240). Sections may overlap — they are labels on the
    /// ruler, not regions that own clips. To loop a section pass its
    /// `start`/`end` to `set_loop`. Returns `{"section_id":"<id>"}`.
    /// Undoable.
    ///
    /// Example: `{"cmd":"add_section","args":{"name":"Verse","start":7680,"end":23040}}`
    AddSection {
        /// Display name, 1–100 characters after trimming.
        name: String,
        /// First tick of the section (inclusive), ≥ 0.
        start: u64,
        /// Tick after the last section tick (exclusive), > `start`.
        end: u64,
    },

    /// Change a section's name and/or range.
    ///
    /// `section`: id of an existing section (`get_context` →
    /// `project.sections[].id`; an unknown id errors and lists the
    /// valid ids with their names). Pass at least one of `name`,
    /// `start`, `end` — a call with none errors and lists the field
    /// names. `name`: 1–100 characters after trimming. `start`/`end`:
    /// ticks (PPQ 960, 4/4: 1 bar = 3840); the rule applies to the
    /// result — the effective end must stay > the effective start, so
    /// moving only `start` past the current end errors and reports the
    /// valid range. Fields not passed keep their current value. A call
    /// that changes nothing is a no-op: `changed:false`, no undo step.
    /// Returns `{"section_id":"<id>"}`. Undoable.
    ///
    /// Example: `{"cmd":"update_section","args":{"section":"s3f9k1","name":"Hook","end":30720}}`
    UpdateSection {
        /// Id of an existing section.
        section: String,
        /// New display name, 1–100 characters after trimming.
        #[serde(default)]
        name: Option<String>,
        /// New first tick (inclusive), ≥ 0; must stay < the effective
        /// `end`.
        #[serde(default)]
        start: Option<u64>,
        /// New end tick (exclusive); must stay > the effective `start`.
        #[serde(default)]
        end: Option<u64>,
    },

    /// Remove a section from the ruler.
    ///
    /// `section`: id of an existing section (`get_context` →
    /// `project.sections[].id`; an unknown id errors and lists the
    /// valid ids with their names). Only the section goes — clips, the
    /// loop region and every track are untouched. Returns
    /// `{"removed":true}`. Undoable.
    ///
    /// Example: `{"cmd":"remove_section","args":{"section":"s3f9k1"}}`
    RemoveSection {
        /// Id of the section to remove.
        section: String,
    },

    /// Replace the project's energy curve (the lane under the ruler
    /// that says how much is playing over the song).
    ///
    /// `points`: the curve's breakpoints — each `{"tick":<u64>,
    /// "value":<0..1>}`. `tick` is a position on the song timeline in
    /// ticks (PPQ 960, 4/4: 1 bar = 3840, one 16th step = 240).
    /// `value` is energy 0–1: 0 = sparse (little playing), 1 = full
    /// (everything playing). The curve is piecewise-linear between
    /// points and holds the first/last value flat outside their range.
    /// Pass the points in any order — they are stored sorted by tick —
    /// but each tick may appear once, each value must be a finite
    /// 0–1, and the curve is capped at 512 points (an out-of-range
    /// value errors naming its index and value, a duplicate names the
    /// tick). This call REPLACES the whole curve: an empty `points`
    /// list clears it. `fill_from_curve` reads the mean energy of each
    /// section to decide how many tracks play there. Returns
    /// `{"points":<count>}`. Undoable — one history step.
    ///
    /// Example: `{"cmd":"set_energy_points","args":{"points":[{"tick":0,"value":0.2},{"tick":15360,"value":0.9},{"tick":30720,"value":0.4}]}}`
    SetEnergyPoints {
        /// The curve's breakpoints; an empty list clears the curve.
        points: Vec<EnergyPoint>,
    },

    /// Arrange the song into a NEW branch: each section's number of
    /// playing tracks follows the energy curve drawn with
    /// `set_energy_points` (docs/product.md §6.14).
    ///
    /// For every section (`get_context` → `project.sections`) the mean
    /// energy over its range picks how many tracks are "active" there
    /// — `round(mean × track_count)`, at least 1 — walking a role
    /// ladder: drums → bass → chords → lead → fx → vocal → other (set
    /// roles with `set_track_role`). High-energy sections get more
    /// roles playing, low ones fewer — the count never drops when the
    /// mean rises. Clips of a track inactive in a section are muted
    /// there (a clip spanning a section edge is first split there —
    /// identical playback — so each piece is judged by its own
    /// section); a section where an active track has no clip starting
    /// gets that track's first clip tiled across it (same slot/takes,
    /// last copy trimmed to the section end). `seed` (default 0) only
    /// rotates the order BETWEEN tracks of the same role — same seed +
    /// same project = same arrangement.
    ///
    /// The result always lands in a NEW branch — the live project is
    /// never touched. `name`: optional branch name, unique, 1–64
    /// characters, no path characters (default "fill-1", "fill-2", …
    /// the first free one; a taken name errors and lists the existing
    /// names). Returns
    /// `{"branch_id","name","sections":[{"section","name","mean_energy","active_tracks","active_roles"}]}`
    /// — `switch_branch` to it to hear the arrangement; nothing sounds
    /// different until you do. Errors when there is nothing to shape:
    /// no sections → call `add_section` first; no energy curve →
    /// `set_energy_points` first; no track with clips →
    /// `add_pattern_clip`/`add_audio_clip` first. NOT undoable, no
    /// history entry on the live branch.
    ///
    /// Example: `{"cmd":"fill_from_curve","args":{"seed":7,"name":"big-hook"}}`
    FillFromCurve {
        /// Seeded rotation between same-role tracks; default 0.
        #[serde(default)]
        seed: Option<u64>,
        /// Optional new-branch name; default "fill-1", "fill-2", …
        /// the first free one.
        #[serde(default)]
        name: Option<String>,
    },

    /// Add a pad to a kit-sampler track.
    ///
    /// `track`: id of a track whose instrument is a kit sampler (a
    /// `project.tracks[].id` from `get_context`; an unknown id errors and
    /// lists the kit track ids). `key`: MIDI note 0–127 that triggers the
    /// pad; it must be free on that kit — if it is taken the error lists
    /// the used keys (change that pad with `update_pad` instead).
    /// `sample`: what the pad plays. Accepted values are `"kit:<name>"`
    /// where `<name>` is a starter-kit sample — valid refs:
    /// `"kit:kick"`, `"kit:kick_808"`, `"kit:snare"`, `"kit:clap"`,
    /// `"kit:rim"`, `"kit:hat_closed"`, `"kit:hat_open"`, `"kit:shaker"`,
    /// `"kit:tom"`, `"kit:perc_1"`, `"kit:perc_2"`, `"kit:crash"` — or
    /// an imported audio id (a key of `get_context` → `project.audio`,
    /// returned by `import_audio`; import a library file first, e.g. a
    /// `list_library_dir` or `search_samples` path). An unknown ref
    /// errors and lists the valid ones. Folder paths are never stored
    /// in the doc — peers must never receive local paths.
    ///
    /// Optional fields default like a fresh pad: `gain_db` −60–12 dB
    /// (0), `pan` −1–1 (0 = center), `pitch` −24–24 semitones (0),
    /// `start`/`end` 0–1 fractions of the sample with `start < end`
    /// (0, 1 = the whole sample), `attack_ms`/`decay_ms` 0–5000 (0),
    /// `sustain` 0–1 (1), `release_ms` 0–10000 (5), `choke` group 0–16
    /// (0 = none; pads in the same group cut each other), `mode`
    /// `"one_shot"` (play to the end) or `"gated"` (stop at note-off;
    /// default `"one_shot"`). Returns `{"pad_id":"<id>"}`. Undoable.
    ///
    /// Example: `{"cmd":"add_pad","args":{"track":"t3f9k1","key":50,"sample":"kit:rim","choke":2}}`
    AddPad {
        /// Kit-sampler track id.
        track: String,
        /// Free MIDI note 0–127.
        key: u64,
        /// `"kit:<name>"` or imported audio id.
        sample: String,
        /// Gain dB, −60–12 (0).
        #[serde(default)]
        gain_db: Option<f64>,
        /// Pan, −1–1 (0).
        #[serde(default)]
        pan: Option<f64>,
        /// Pitch semitones, −24–24 (0).
        #[serde(default)]
        pitch: Option<f64>,
        /// Start 0–1 (< `end`, 0).
        #[serde(default)]
        start: Option<f64>,
        /// End 0–1 (> `start`, 1).
        #[serde(default)]
        end: Option<f64>,
        /// Attack ms, 0–5000 (0).
        #[serde(default)]
        attack_ms: Option<f64>,
        /// Decay ms, 0–5000 (0).
        #[serde(default)]
        decay_ms: Option<f64>,
        /// Sustain 0–1 (1).
        #[serde(default)]
        sustain: Option<f64>,
        /// Release ms, 0–10000 (5).
        #[serde(default)]
        release_ms: Option<f64>,
        /// Choke group 0–16 (0 = none).
        #[serde(default)]
        choke: Option<u64>,
        /// `"one_shot"` or `"gated"`.
        #[serde(default)]
        mode: Option<PadMode>,
        /// Mute pad (false).
        #[serde(default)]
        mute: Option<bool>,
        /// Solo pad (false).
        #[serde(default)]
        solo: Option<bool>,
    },

    /// Change fields of an existing pad on a kit-sampler track.
    ///
    /// `track`: id of a kit-sampler track. `pad`: id of a pad on that kit
    /// (`get_track` → `track.kind.instrument.mode.pads[].id`; an unknown
    /// id errors and lists the kit's pads with their keys and samples).
    /// Pass at least one of `key`, `sample`, `gain_db`, `pan`, `pitch`,
    /// `start`, `end`, `attack_ms`, `decay_ms`, `sustain`, `release_ms`,
    /// `choke`, `mode`, `mute`, `solo` — a call with none errors and lists
    /// the field names. Ranges and defaults are the same as `add_pad`. Moving
    /// `key` onto a key another pad already uses errors and lists the
    /// used keys; `sample` takes the same refs as `add_pad` (a
    /// `"kit:<name>"` or an imported audio id) and an unknown one
    /// errors and lists the valid refs. `start`/`end` are checked as a pair against
    /// the pad's other value: the effective start must stay < the
    /// effective end. Fields not passed keep their current value.
    /// Returns `{"pad_id":"<id>"}`. Undoable.
    ///
    /// Example: `{"cmd":"update_pad","args":{"track":"t3f9k1","pad":"p8c2d0","pitch":-2,"choke":1}}`
    UpdatePad {
        /// Kit-sampler track id.
        track: String,
        /// Pad id.
        pad: String,
        /// Free MIDI note 0–127.
        #[serde(default)]
        key: Option<u64>,
        /// `"kit:<name>"` or imported audio id.
        #[serde(default)]
        sample: Option<String>,
        /// Gain dB, −60–12.
        #[serde(default)]
        gain_db: Option<f64>,
        /// Pan, −1–1.
        #[serde(default)]
        pan: Option<f64>,
        /// Pitch semitones, −24–24.
        #[serde(default)]
        pitch: Option<f64>,
        /// Start 0–1 (< effective `end`).
        #[serde(default)]
        start: Option<f64>,
        /// End 0–1 (> effective `start`).
        #[serde(default)]
        end: Option<f64>,
        /// Attack ms, 0–5000.
        #[serde(default)]
        attack_ms: Option<f64>,
        /// Decay ms, 0–5000.
        #[serde(default)]
        decay_ms: Option<f64>,
        /// Sustain 0–1.
        #[serde(default)]
        sustain: Option<f64>,
        /// Release ms, 0–10000.
        #[serde(default)]
        release_ms: Option<f64>,
        /// Choke group 0–16 (0 = none).
        #[serde(default)]
        choke: Option<u64>,
        /// `"one_shot"` or `"gated"`.
        #[serde(default)]
        mode: Option<PadMode>,
        /// Mute pad.
        #[serde(default)]
        mute: Option<bool>,
        /// Solo pad.
        #[serde(default)]
        solo: Option<bool>,
    },

    /// Remove a pad from a kit-sampler track.
    ///
    /// `track`: id of a kit-sampler track. `pad`: id of a pad on that kit;
    /// an unknown id errors and lists the kit's pads with their keys and
    /// samples. Notes that hit the removed pad's key stay in their
    /// patterns but no longer sound. Returns `{"removed":true}`.
    /// Undoable.
    ///
    /// Example: `{"cmd":"remove_pad","args":{"track":"t3f9k1","pad":"p8c2d0"}}`
    RemovePad {
        /// Id of the kit-sampler track that owns the pad.
        track: String,
        /// Id of the pad to remove.
        pad: String,
    },

    /// Replace a track's instrument with an instrument preset.
    ///
    /// `track`: id of an existing track (a `project.tracks[].id` from
    /// `get_context`; an unknown id errors and lists the valid ones).
    /// `preset`: a preset id from `list_instruments_and_presets` —
    /// `"starter_kit"` (a 12-pad drum kit on GM keys), `"synth_basic"`
    /// (a saw-wave subtractive synth), `"808"` (a mono gliding sine
    /// bass synth), `"osmium"` / `"osmium_bass"` / `"osmium_pad"`
    /// (DVN-1 Osmium virtual-analog synths), `"sampler_melodic"` (one
    /// sample pitched across the keyboard), or `"slicer"` (an imported
    /// audio file chopped at
    /// slice markers; slice i plays at key root + i); an unknown id
    /// errors and lists the valid presets. `audio`: required for
    /// `"slicer"` — an audio id from `import_audio` or
    /// `get_context` → `project.audio` (a missing or unknown id
    /// errors listing the valid ids); it does not apply to other
    /// presets — passing it errors. A new slicer starts with markers
    /// `[0.0]` — one slice playing the whole file at root key 36 —
    /// edit them with `set_slice_markers`. The track keeps its name,
    /// role, patterns, slots and clips — only the instrument is
    /// swapped (a kit swap rebuilds the pads with fresh pad ids).
    /// Returns `{"track_id":"<id>","instrument":{...}}` — the new
    /// materialized instrument. Undoable, one undo step.
    ///
    /// Example: `{"cmd":"set_instrument","args":{"track":"t3f9k1","preset":"slicer","audio":"a4f2c1"}}`
    SetInstrument {
        /// Id of an existing track.
        track: String,
        /// Instrument preset id from `list_instruments_and_presets`:
        /// `"starter_kit"`, `"synth_basic"`, `"808"`, `"osmium"`,
        /// `"osmium_bass"`, `"osmium_pad"`, `"sampler_melodic"`, a
        /// General MIDI melodic program `"gm_000"` … `"gm_127"`,
        /// `"gm_percussion_standard"`, or `"slicer"`.
        preset: String,
        /// Audio id the `"slicer"` preset chops — an
        /// `import_audio`/`get_context` → `project.audio` id. Required
        /// for `"slicer"`; omit for other presets.
        #[serde(default)]
        audio: Option<String>,
    },

    /// Play a SoundFont (.sf2) sound on a track.
    ///
    /// `track`: id of an existing instrument track. `path`: a `.sf2`
    /// file on this machine — a `"soundfont"` entry from
    /// `list_library_dir`, or any `.sf2` path the user gives. The file
    /// is copied into the project (the original is never changed), so the
    /// song keeps working on other machines. Omit `path` to switch the
    /// preset of a track that already plays a SoundFont. `bank` (0–128,
    /// 128 = drum kits) and `preset` (0–127) pick the sound; see
    /// `list_soundfont_presets`. With a new `path` and no bank/preset,
    /// the font's first preset loads (bank 0 preset 0 when it has one);
    /// `preset` alone means bank 0. A preset the font lacks errors and
    /// lists the valid ones. SF3 (compressed) fonts are not supported.
    /// Returns `{"track_id","instrument":{...}}`. Undoable, one step.
    ///
    /// Example: `{"cmd":"set_soundfont","args":{"track":"t3f9k1","path":"/home/ada/piano.sf2"}}`
    SetSoundfont {
        /// Track id.
        track: String,
        /// .sf2 path; omit to keep the font.
        #[serde(default)]
        path: Option<String>,
        /// Bank 0–128 (128 = drums).
        #[serde(default)]
        bank: Option<u16>,
        /// Preset 0–127.
        #[serde(default)]
        preset: Option<u8>,
    },

    /// Change one parameter of a track's synth or melodic-sampler
    /// instrument.
    ///
    /// `track`: id of an existing track (a `project.tracks[].id` from
    /// `get_context`; an unknown id errors and lists the valid ones).
    /// `param`: on a synth track, one of the 18 synth param ids —
    /// `wave`, `gain_db`, `cutoff_hz`, `resonance`, `filter_env_oct`,
    /// `amp_attack_ms`, `amp_decay_ms`, `amp_sustain`,
    /// `amp_release_ms`, `filt_attack_ms`, `filt_decay_ms`,
    /// `filt_sustain`, `filt_release_ms`, `pitch_env_semis`,
    /// `pitch_env_decay_ms`, `drive`, `mono`, `glide_ms` (an unknown id
    /// errors and lists them with their ranges); on a melodic-sampler
    /// track, `root` (the MIDI note 0–127 the sample plays unpitched
    /// at) or `sample` (a `"kit:<name>"` ref — the same refs `add_pad`
    /// accepts; an unknown ref errors and lists them). On a kit track
    /// this errors — kit params are per pad: use `update_pad` on a
    /// pad. `value`: a number inside the descriptor's `min`–`max` for
    /// synth params and `root` (`int` params must be whole numbers;
    /// out-of-range values error naming min/max — never silently
    /// clamped), or a `"kit:<name>"` string for `sample`.
    /// `list_param_descriptors` describes every valid param for a
    /// track. Setting the current value is a no-op: `changed:false`,
    /// no undo step. Returns
    /// `{"track_id":"<id>","param":"<id>","value":<new value>}`.
    /// Undoable.
    ///
    /// Example: `{"cmd":"set_instrument_param","args":{"track":"t3f9k1","param":"cutoff_hz","value":1200}}`
    SetInstrumentParam {
        /// Id of an existing track.
        track: String,
        /// Param id — a `list_param_descriptors` name for the track's
        /// instrument.
        param: String,
        /// New value: a number inside the param's range (whole for
        /// `int` params), or a `"kit:<name>"` string for a melodic
        /// sampler's `sample`.
        #[schemars(schema_with = "instrument_param_value_schema")]
        value: serde_json::Value,
    },

    /// Replace a slicer track's slice markers.
    ///
    /// `track`: id of a slicer-instrument track (a `get_track` →
    /// `kind.instrument.type == "slicer"` track — make one with
    /// `set_instrument` preset `"slicer"`; another instrument kind
    /// errors naming it). `markers_sec`: the slice START times in
    /// seconds — send them sorted ascending with no duplicates
    /// (unsorted or duplicated input errors; it is never re-sorted
    /// for you). Every marker must be a finite number ≥ 0 and below
    /// the audio file's duration. Slice i spans
    /// `[markers_sec[i], markers_sec[i+1])` and the last slice runs
    /// to the audio end, so N markers give N slices; slice i plays
    /// at MIDI key `root_key + i` (36 + i on a fresh slicer), so the
    /// count is capped at `128 - root_key` — 92 at the default root
    /// — and the error names the max. An empty list errors: a
    /// slicer needs at least one slice. Setting the same markers is
    /// a no-op: `changed:false`, no undo step. Returns
    /// `{"track_id":"<id>","markers_sec":[...],"slices":<N>}`.
    /// Undoable, one undo step.
    ///
    /// Example: `{"cmd":"set_slice_markers","args":{"track":"t3f9k1","markers_sec":[0.0,0.512,1.024]}}`
    SetSliceMarkers {
        /// Id of a slicer track.
        track: String,
        /// Slice start times in seconds, sorted ascending, no
        /// duplicates — 1 to 92 values on a default-root slicer.
        markers_sec: Vec<f64>,
    },

    /// Set a slicer track's slice markers automatically.
    ///
    /// `track`: id of a slicer-instrument track (same target as
    /// `set_slice_markers`: a `get_track` → `kind.instrument.type ==
    /// "slicer"` track — another instrument kind errors naming it and
    /// listing the slicer tracks). `method`: where the markers come
    /// from —
    ///
    /// - `"transients"`: onset detection over the sliced file's mono
    ///   mixdown — one marker per detected hit, each sitting on a
    ///   real transient (nothing is forced at 0: audio before the
    ///   first onset simply belongs to no slice's start). Args:
    ///   `sensitivity` 0.0–1.0, default 0.5 — higher catches fainter
    ///   hits; `count` does not apply — sending it errors, drop it.
    ///   On a separated stem (`split_stems`), use sensitivity ≈
    ///   0.1–0.2: faint bleed from the other stems slices as false
    ///   hits at 0.5.
    ///   No detectable transients errors saying to raise sensitivity
    ///   or use `"grid"`. More onsets than the marker cap keeps the
    ///   first `cap` and reports `"truncated":true`. Needs the audio
    ///   blob on this machine (`audio_not_synced` while it fetches).
    /// - `"grid"`: `count` evenly spaced markers —
    ///   `i × duration / count` for i in 0..count, so slice 0 always
    ///   starts at 0. `count` is required: 1 to the track's marker
    ///   cap (`128 - root_key`, 92 on a default-root slicer — the
    ///   error names the max). `sensitivity` does not apply —
    ///   sending it errors, drop it.
    ///
    /// Writes through the same path as `set_slice_markers`: one
    /// commit, one undo step, `changed:false` when the computed
    /// markers equal the current ones. Returns
    /// `{"track_id":"<id>","markers_sec":[...],"slices":<N>,"method":"<method>"}`
    /// plus `"truncated":true|false` for `"transients"`. Undoable.
    /// Grid call: `{"cmd":"auto_slice","args":{"track":"t3f9k1","method":"grid","count":16}}`.
    ///
    /// Example: `{"cmd":"auto_slice","args":{"track":"t3f9k1","method":"transients"}}`
    AutoSlice {
        /// Id of a slicer track.
        track: String,
        /// `"transients"` (onset detection) or `"grid"` (evenly
        /// spaced markers).
        method: AutoSliceMethod,
        /// `"transients"` only: onset sensitivity 0.0–1.0, default
        /// 0.5. Omit for `"grid"`.
        #[serde(default)]
        sensitivity: Option<f64>,
        /// `"grid"` only, required: how many equal slices — 1 to the
        /// track's marker cap (`128 - root_key`). Omit for
        /// `"transients"`.
        #[serde(default)]
        count: Option<u32>,
    },

    /// Convert a slicer track into a kit sampler — one pad per slice.
    ///
    /// `track`: id of a slicer-instrument track (a `get_track` →
    /// `kind.instrument.type == "slicer"` track — another instrument
    /// kind errors naming it and listing the slicer tracks). Slice i
    /// becomes a one-shot pad on MIDI key `root_key + i` whose
    /// `sample` is the slicer's audio id and whose `start`/`end`
    /// fractions span `[markers_sec[i], markers_sec[i+1])` of the
    /// file (the last pad runs to the end); `attack_ms`/`release_ms`
    /// carry the slicer's ~2 ms edge fade, so the kit renders
    /// identically to the slicer — every key that triggered a slice
    /// still sounds. The track keeps its name, role, patterns,
    /// slots and clips; the slicer instrument is replaced, not
    /// copied — undo restores it. Returns
    /// `{"track_id":"<id>","pads":[{"id":"<pad_id>","key":<midi>}...],"instrument":{...}}`
    /// — the new materialized instrument. Undoable, one undo step.
    ///
    /// Example: `{"cmd":"slicer_to_kit","args":{"track":"t3f9k1"}}`
    SlicerToKit {
        /// Id of a slicer track.
        track: String,
    },

    /// Set a mixer strip's channel volume.
    ///
    /// `track`: which strip — a track id (a `project.tracks[].id` from
    /// `get_context`), a return-bus id (a `project.returns[].id`), or
    /// the literal `"master"` for the master strip; an unknown value
    /// errors and lists the track ids, the return ids and `"master"`.
    /// `volume_db`: volume in decibels, −120–+6 (−120 stands in for
    /// −inf, 0 = unity gain); an out-of-range or non-finite value
    /// errors and states the range. Setting the current value is a
    /// no-op: `changed:false`, no undo step. Returns
    /// `{"track":"<arg>","volume_db":<db>}`. Undoable.
    ///
    /// Example: `{"cmd":"set_track_volume","args":{"track":"t3f9k1","volume_db":-6}}`
    SetTrackVolume {
        /// A track id, a return-bus id, or `"master"`.
        track: String,
        /// Volume in dB, −120–+6.
        volume_db: f64,
    },

    /// Set a mixer strip's stereo pan.
    ///
    /// `track`: which strip — same addressing as `set_track_volume`:
    /// a track id, a return-bus id, or the literal `"master"`; an
    /// unknown value errors and lists the valid targets. `pan`:
    /// stereo position −1–1 (−1 hard left, 0 center, 1 hard right);
    /// an out-of-range or non-finite value errors and states the
    /// range. Setting the current value is a no-op: `changed:false`,
    /// no undo step. Returns `{"track":"<arg>","pan":<pan>}`. Undoable.
    ///
    /// Example: `{"cmd":"set_track_pan","args":{"track":"t3f9k1","pan":-0.25}}`
    SetTrackPan {
        /// A track id, a return-bus id, or `"master"`.
        track: String,
        /// Stereo pan, −1–1 (0 = center).
        pan: f64,
    },

    /// Route a track into a return bus (send/return FX) or remove a
    /// send.
    ///
    /// `track`: id of an existing track — only tracks send, so a
    /// return-bus id or `"master"` errors and lists the track ids, as
    /// does an unknown id. `return_id`: id of an existing return bus
    /// (a `project.returns[].id` — an unknown id errors and lists
    /// them). `level_db`: send level in dB, −120–+6, or `null` to
    /// remove the send (an out-of-range or non-finite level errors and
    /// states the range). Setting the level a send already has, or
    /// removing one that does not exist, is a no-op: `changed:false`,
    /// no undo step. Returns
    /// `{"track":"<id>","return_id":"<id>","level_db":<db|null>}`.
    /// Undoable.
    ///
    /// Example: `{"cmd":"set_send","args":{"track":"t3f9k1","return_id":"r4k2n9","level_db":-12}}`
    SetSend {
        /// Id of an existing track (only tracks send).
        track: String,
        /// Id of the return bus the track feeds.
        return_id: String,
        /// Send level in dB, −120–+6; `null` removes the send.
        level_db: Option<f64>,
    },

    /// Add a return bus — a shared FX channel tracks feed with
    /// `set_send`.
    ///
    /// `name`: display name, 1–100 characters after trimming (names may
    /// repeat; the returned id is what `set_send` keys on). The new bus
    /// is an empty strip: unity gain, centered, unmuted, no inserts.
    /// Returns `{"return_id":"<id>"}`. Undoable.
    ///
    /// Example: `{"cmd":"add_return","args":{"name":"Chamber"}}`
    AddReturn {
        /// Display name, 1–100 characters after trimming.
        name: String,
    },

    /// Remove a return bus and every send feeding it.
    ///
    /// `return_id`: id of an existing return bus (a
    /// `project.returns[].id` from `get_context` — an unknown id
    /// errors and lists the valid ones). Every send to it — from
    /// tracks, other returns and the master strip — drops inside the
    /// same commit, so one undo step restores the bus AND the sends.
    /// Returns `{"removed":true}`. Undoable.
    ///
    /// Example: `{"cmd":"remove_return","args":{"return_id":"r4k2n9"}}`
    RemoveReturn {
        /// Id of the return bus to remove.
        return_id: String,
    },

    /// Insert an effect into a mixer strip's FX chain.
    ///
    /// `track`: which strip — same addressing as `set_track_volume`:
    /// a track id, a return-bus id, or the literal `"master"`; an
    /// unknown value errors and lists the valid targets. `kind`: one
    /// of `"eq"`, `"reverb"`, `"delay"`, `"compressor"`, `"limiter"`
    /// — an unknown kind errors listing them; `list_effect_kinds`
    /// describes every kind's params. `index`: optional insert
    /// position in the chain, 0–<chain length> (omit to append at the
    /// end); an out-of-range index errors stating the valid range. A
    /// strip already holding 8 effects errors — remove one with
    /// `remove_effect` first. The new slot is un-bypassed, has the
    /// kind's stock params (`list_effect_kinds` defaults) and no
    /// sidechain. Returns
    /// `{"track":"<arg>","effect_id":"<id>","index":<pos>}`.
    /// Undoable.
    ///
    /// Example: `{"cmd":"add_effect","args":{"track":"t3f9k1","kind":"compressor"}}`
    AddEffect {
        /// A track id, a return-bus id, or `"master"`.
        track: String,
        /// `"eq"`, `"reverb"`, `"delay"`, `"compressor"` or
        /// `"limiter"`.
        kind: String,
        /// Optional insert position, 0–<chain length>; default is the
        /// end of the chain.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<u64>,
    },

    /// Remove an effect from a mixer strip's FX chain.
    ///
    /// `track`: which strip — same addressing as `add_effect` (a
    /// track id, a return-bus id, or `"master"`). `effect`: id of an
    /// effect on that strip (a `strip.fx[].id` from `get_context`; an
    /// unknown id errors and lists the strip's effect ids with their
    /// kinds). Returns `{"track":"<arg>","removed":true}`. Undoable.
    ///
    /// Example: `{"cmd":"remove_effect","args":{"track":"t3f9k1","effect":"e4k2n9"}}`
    RemoveEffect {
        /// A track id, a return-bus id, or `"master"`.
        track: String,
        /// Id of an effect on that strip.
        effect: String,
    },

    /// Move or copy an effect in a mixer strip's FX chain.
    ///
    /// `track`: the source strip — same addressing as `add_effect`.
    /// `effect`: id of an effect on that strip (an unknown id errors
    /// and lists the strip's effect ids). `to_track`: optional
    /// destination strip (a track id, a return-bus id, or `"master"`;
    /// default the source strip). `copy`: optional `true` to leave the
    /// source in place and insert a duplicate with a new effect id;
    /// omit or pass `false` to move it. `index`: for a same-strip move,
    /// the final position in the chain, 0–<chain length>−1; for a copy
    /// or a cross-strip move, the insertion position in the destination
    /// chain, 0–<destination chain length> (the chain length appends at
    /// the end). An out-of-range index errors stating the range. Moving
    /// to the position the effect already holds is a no-op:
    /// `changed:false`, no undo step. A copy or cross-strip move keeps
    /// the effect's params, bypass state and hosted-plugin state; a copy
    /// returns the new id as `effect` plus the source id as
    /// `source_effect`. Automation lanes stay with the source strip: a
    /// cross-strip move drops lanes that targeted the moved effect, and
    /// a copy starts without lanes. Returns
    /// `{"track":"<destination>","effect":"<id>","index":<pos>}`.
    /// Undoable.
    ///
    /// Example: `{"cmd":"move_effect","args":{"track":"t3f9k1","effect":"e4k2n9","to_track":"master","index":0}}`
    MoveEffect {
        /// A track id, a return-bus id, or `"master"`: the source strip.
        track: String,
        /// Id of an effect on that strip.
        effect: String,
        /// New position in the chain (see the command docs above).
        index: u64,
        /// Optional destination strip; default is the source strip.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to_track: Option<String>,
        /// Optional `true` to copy instead of move.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        copy: Option<bool>,
    },

    /// Bypass or un-bypass an effect — a bypassed slot passes audio
    /// through untouched.
    ///
    /// `track`: which strip — same addressing as `add_effect`.
    /// `effect`: id of an effect on that strip (an unknown id errors
    /// and lists the strip's effect ids). `bypass`: `true` bypasses,
    /// `false` restores processing. Setting the current state is a
    /// no-op: `changed:false`, no undo step. Returns
    /// `{"track":"<arg>","effect":"<id>","bypass":<bool>}`. Undoable.
    ///
    /// Example: `{"cmd":"set_effect_bypass","args":{"track":"t3f9k1","effect":"e4k2n9","bypass":true}}`
    SetEffectBypass {
        /// A track id, a return-bus id, or `"master"`.
        track: String,
        /// Id of an effect on that strip.
        effect: String,
        /// `true` to bypass, `false` to un-bypass.
        bypass: bool,
    },

    /// Set one numeric param of an effect.
    ///
    /// `track`: which strip — same addressing as `add_effect`.
    /// `effect`: id of an effect on that strip (an unknown id errors
    /// and lists the strip's effect ids). `param`: a param id of the
    /// effect's kind — an unknown id errors and lists that kind's
    /// param ids with their ranges; `list_effect_kinds` describes
    /// them all. `value`: the new value — an out-of-range or
    /// non-finite value is REJECTED with the param's min–max
    /// (commands never clamp; materialize clamps untrusted remote
    /// ops), and an `int` param (e.g. delay's `sync`) must be a whole
    /// number. Setting the current value is a no-op:
    /// `changed:false`, no undo step. Returns
    /// `{"track":"<arg>","effect":"<id>","param":"<id>","value":<v>}`.
    /// Undoable.
    ///
    /// Example: `{"cmd":"set_effect_param","args":{"track":"t3f9k1","effect":"e4k2n9","param":"threshold_db","value":-24}}`
    SetEffectParam {
        /// A track id, a return-bus id, or `"master"`.
        track: String,
        /// Id of an effect on that strip.
        effect: String,
        /// A param id of the effect's kind (`list_effect_kinds`).
        param: String,
        /// The new value, inside the param's min–max.
        value: f64,
    },

    /// Compile and hot-swap programmable DSP code on a Pandora effect slot.
    ///
    /// `track`: a track id, a return-bus id, or `"master"`. `effect`: id of a
    /// `"pandora"` effect slot on that strip (add one with `add_effect` using
    /// `kind: "pandora"`). `source`: Pandora DSP source code defining optional
    /// `name "..."`, `param <id> ["Label"] = <default> [<min>..<max>] ["unit"];`,
    /// persistent `state <id> = <val>;` / `state <buf>[N];`, helper functions,
    /// optional `fn init() { ... }`, and required `fn process(in_l, in_r) { ... }`
    /// writing `out_l` and `out_r`. `name`: optional display name override.
    ///
    /// Compilation runs off the audio thread. If compilation fails, the last
    /// working DSP program stays active and an error with exact `line:col`,
    /// message, and hint is returned. On success, declared `param`s become
    /// adjustable (`set_effect_param`) and automatable (`add_automation_lane`)
    /// controls, and the engine crossfades smoothly into the new program.
    /// Returns `{"track","effect","name","hash","params":[...],"compile_us","bytecode_ops","state_bytes"}`.
    /// Undoable.
    ///
    /// Example: `{"cmd":"set_pandora_code","args":{"track":"t1","effect":"e1","source":"name \"Soft Clip\";\nparam drive \"Drive\" = 3.0 [1.0..20.0];\nfn process(in_l, in_r) { out_l = tanh(in_l * drive); out_r = tanh(in_r * drive); }"}}`
    SetPandoraCode {
        /// A track id, a return-bus id, or `"master"`.
        track: String,
        /// Id of a Pandora effect slot on that strip.
        effect: String,
        /// Pandora DSP source code.
        source: String,
        /// Optional display name override (defaults to the program's `name "..."`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },

    /// Save a Pandora effect's DSP program to the reusable Pandora library.
    ///
    /// `track` and `effect` identify a `"pandora"` slot whose current DSP source
    /// will be saved under `name` so it can be reloaded into any project via
    /// `load_pandora_program`. `description` and `tags` are optional metadata.
    /// Returns `{"program_id","name","params":[...]}`. Not undoable.
    ///
    /// Example: `{"cmd":"save_pandora_program","args":{"track":"t1","effect":"e1","name":"Warm Tape","tags":["distortion","tape"]}}`
    SavePandoraProgram {
        /// A track id, a return-bus id, or `"master"`.
        track: String,
        /// Id of a Pandora effect slot on that strip.
        effect: String,
        /// Display name for the saved program.
        name: String,
        /// Optional short description of what the effect does.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        /// Optional searchable tags (e.g. `["delay","pitch"]`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tags: Option<Vec<String>>,
    },

    /// Load a saved or built-in DSP program from the Pandora library into a
    /// Pandora effect slot.
    ///
    /// `program_id`: an id from `list_pandora_programs` (built-in or user-saved).
    /// Compiles and hot-swaps the program smoothly on the target Pandora slot.
    /// Undoable.
    ///
    /// Example: `{"cmd":"load_pandora_program","args":{"track":"t1","effect":"e1","program_id":"builtin_tape_grit"}}`
    LoadPandoraProgram {
        /// A track id, a return-bus id, or `"master"`.
        track: String,
        /// Id of a Pandora effect slot on that strip.
        effect: String,
        /// Program id from `list_pandora_programs`.
        program_id: String,
    },

    /// Delete a user-saved DSP program from the Pandora library.
    ///
    /// Built-in programs cannot be deleted. Not undoable.
    ///
    /// Example: `{"cmd":"delete_pandora_program","args":{"program_id":"user_warm_tape"}}`
    DeletePandoraProgram {
        /// Id of a user-saved program from `list_pandora_programs`.
        program_id: String,
    },

    /// Insert a VST3 effect plugin into a mixer strip's FX chain.
    ///
    /// `track`: a track id, a return-bus id, or `"master"`. `plugin`:
    /// an effect `uid` from `list_plugins` (an unknown one errors and
    /// lists valid uids; run `scan_plugins` when the list is empty).
    /// `index`: position, default the chain end. Returns
    /// `{"track":"<arg>","effect_id":"<id>","index":<pos>}`; use the
    /// effect id with `get_plugin`, `set_plugin_param` and
    /// `open_plugin`. Undoable.
    ///
    /// Example: `{"cmd":"add_plugin_effect","args":{"track":"master","plugin":"56535443424D36736F6C696420627573"}}`
    AddPluginEffect {
        /// A track id, a return-bus id, or `"master"`.
        track: String,
        /// Effect uid from `list_plugins`.
        plugin: String,
        /// Optional insert position; default is the end of the chain.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<u64>,
    },

    /// Replace a track's instrument with a VST3 instrument plugin.
    ///
    /// `track`: id of an instrument track. `plugin`: an instrument
    /// `uid` from `list_plugins` (an unknown one errors and lists valid
    /// uids). Patterns and clips stay. Returns
    /// `{"track_id":"<id>","plugin":"<uid>","name":"<name>"}`; use the
    /// track id with `get_plugin`, `set_plugin_param` and
    /// `open_plugin`. Undoable.
    ///
    /// Example: `{"cmd":"set_plugin_instrument","args":{"track":"t3f9k1","plugin":"56535458667358736572756D00000000"}}`
    SetPluginInstrument {
        /// Id of an instrument track.
        track: String,
        /// Instrument uid from `list_plugins`.
        plugin: String,
    },

    /// Set one param of a hosted plugin.
    ///
    /// `id`: an effect id, or a track id for a plugin instrument.
    /// `param`: a numeric param id from `get_plugin` (an unknown one
    /// errors and lists ids). `value`: normalized 0–1; `get_plugin`
    /// shows what each value means in the plugin's own units. Setting
    /// the stored value is a no-op. Returns
    /// `{"id":"<id>","param":"<id>","value":<v>}`. Undoable.
    ///
    /// Example: `{"cmd":"set_plugin_param","args":{"id":"e4k2n9","param":"12","value":0.5}}`
    SetPluginParam {
        /// Effect id, or track id for an instrument.
        id: String,
        /// Plugin param id, as a string.
        param: String,
        /// Normalized value 0–1.
        value: f64,
    },

    /// Open a plugin's own window on this machine's screen.
    ///
    /// `id`: an effect id, or a track id for a plugin instrument.
    /// Edits made in the window are stored with the next command, and
    /// undo like any edit. Errors when the plugin is not installed, not
    /// allowed yet, or has no window. NOT undoable. Returns
    /// `{"id":"<id>","opened":true}`.
    ///
    /// Example: `{"cmd":"open_plugin","args":{"id":"e4k2n9"}}`
    OpenPlugin {
        /// Effect id, or track id for an instrument.
        id: String,
    },

    /// Let a plugin that another person added run on this machine.
    ///
    /// Plugins and plugin settings that arrive from a peer stay silent
    /// until the user allows them, because a plugin is native code.
    /// `id`: an effect id, or a track id for an instrument. NOT
    /// undoable, never synced. Returns `{"id":"<id>","allowed":true}`.
    ///
    /// Example: `{"cmd":"allow_plugin","args":{"id":"e4k2n9"}}`
    AllowPlugin {
        /// Effect id, or track id for an instrument.
        id: String,
    },

    /// Look for VST3 plugins installed on this machine.
    ///
    /// Scans the standard VST3 folders in the background, each plugin
    /// in its own process so a broken one cannot crash the app. Poll
    /// `list_plugins` until `scanning` is false. NOT undoable. Returns
    /// `{"scanning":true}`.
    ///
    /// Example: `{"cmd":"scan_plugins","args":{}}`
    ScanPlugins {},

    /// Set or clear a compressor's sidechain source track — the track
    /// whose level drives the compressor instead of the strip's own
    /// signal.
    ///
    /// `track`: which strip — same addressing as `add_effect`.
    /// `effect`: id of a COMPRESSOR on that strip — another kind
    /// errors naming it. `source`: a track id
    /// (`project.tracks[].id`; returns and `"master"` are not valid
    /// sources) or `null` to clear the sidechain. A source that would
    /// close a dependency cycle — including the strip's own track —
    /// errors `sidechain_cycle` naming the cycle path and the
    /// sources that stay cycle-free. Setting the current source is a
    /// no-op: `changed:false`, no undo step. Returns
    /// `{"track":"<arg>","effect":"<id>","source":"<id>|null"}`.
    /// Undoable.
    ///
    /// Example: `{"cmd":"set_compressor_sidechain","args":{"track":"t3f9k1","effect":"e4k2n9","source":"b7x2k1"}}`
    SetCompressorSidechain {
        /// A track id, a return-bus id, or `"master"`.
        track: String,
        /// Id of a compressor on that strip.
        effect: String,
        /// A track id, or `null` to clear the sidechain.
        source: Option<String>,
    },

    /// Add an automation lane to a track — a linear breakpoint curve
    /// that drives one of the track's automatable parameters
    /// (docs/product.md §6.7).
    ///
    /// `track`: id of an existing track — only tracks carry lanes, so
    /// a return-bus id or `"master"` errors and lists the track ids,
    /// as does an unknown id. `target`: what the lane drives, on that
    /// track:
    /// - `{"kind":"volume"}` — strip volume, values in dB, −120–+6.
    /// - `{"kind":"pan"}` — strip pan, values −1–1.
    /// - `{"kind":"send","return_id":"<return id>"}` — the send level
    ///   into that return bus, values in dB, −120–+6.
    /// - `{"kind":"instrument_param","param":"<id>"}` — a numeric
    ///   instrument param (a synth's `list_param_descriptors` ids, or
    ///   `"root"` on a melodic sampler); values span the param's
    ///   min–max. Kits, slicers and audio tracks have none.
    /// - `{"kind":"effect_param","effect":"<effect id>","param":"<id>"}`
    ///   — a param of an effect on the track's strip; values span the
    ///   param's min–max (`list_effect_kinds`).
    ///
    /// An invalid target errors and lists the valid targets FOR THAT
    /// track. At most one lane per target: a duplicate errors naming
    /// the existing lane's id. The new lane starts empty — fill it
    /// with `set_automation_points`. Removing the effect/return a lane
    /// targets, or swapping the instrument so a param vanishes, drops
    /// the lane with it. Returns `{"track":"<id>","lane_id":"<id>"}`.
    /// Undoable.
    ///
    /// Example: `{"cmd":"add_automation_lane","args":{"track":"t3f9k1","target":{"kind":"effect_param","effect":"e4k2n9","param":"threshold_db"}}}`
    AddAutomationLane {
        /// Id of an existing track (only tracks carry lanes).
        track: String,
        /// What the lane drives — see the variants above.
        target: AutomationTarget,
    },

    /// Replace every breakpoint of an automation lane — one call is
    /// the whole curve, so a drawn gesture commits as ONE undo step.
    ///
    /// `track`/`lane`: ids of the track and the lane
    /// (`tracks[].automation[].id` from `get_context`); an unknown id
    /// errors and lists the valid ones. `points`:
    /// `[{"ticks":<u64>,"value":<f64>}, ...]` — `ticks` is a position
    /// in ticks (PPQ 960, 1 bar = 3840, a 16th step = 240) and `value`
    /// is in the lane target's native units (dB for volume/send,
    /// −1–1 for pan, the param's units otherwise). The command sorts
    /// points by `ticks`; duplicate ticks, non-finite values and
    /// values outside the target's range are REJECTED with the range
    /// (commands never clamp; materialize clamps untrusted remote
    /// ops). At most 4096 points — the error says so. Setting the
    /// points the lane already has is a no-op: `changed:false`, no
    /// undo step. The curve interpolates linearly between points and
    /// holds the outermost value before the first / after the last.
    /// Returns `{"track":"<id>","lane":"<id>","points":<count>}`.
    /// Undoable.
    ///
    /// Example: `{"cmd":"set_automation_points","args":{"track":"t3f9k1","lane":"a8m3x2","points":[{"ticks":0,"value":0},{"ticks":3840,"value":-12}]}}`
    SetAutomationPoints {
        /// Id of the track carrying the lane.
        track: String,
        /// Id of the lane (`tracks[].automation[].id`).
        lane: String,
        /// The lane's whole breakpoint list.
        points: Vec<AutomationPoint>,
    },

    /// Remove an automation lane from a track.
    ///
    /// `track`/`lane`: ids of the track and the lane
    /// (`tracks[].automation[].id` from `get_context`); an unknown id
    /// errors and lists the valid ones. Removing a lane never touches
    /// the parameter it drove — the current static value stays.
    /// Returns `{"track":"<id>","removed":true}`. Undoable.
    ///
    /// Example: `{"cmd":"remove_automation_lane","args":{"track":"t3f9k1","lane":"a8m3x2"}}`
    RemoveAutomationLane {
        /// Id of the track carrying the lane.
        track: String,
        /// Id of the lane to remove.
        lane: String,
    },

    /// Start playback.
    ///
    /// Runtime state only: not saved, not synced to peers, NOT undoable.
    /// Sets `playing` true (see `get_transport`), starting from the
    /// current playhead — use `set_playhead` first to start elsewhere.
    /// `stop` returns the playhead to where this play began.
    /// Returns `{"playing":true,"audible":<bool>}`; `audible` is false
    /// when the host has no real audio device open (silent output, e.g.
    /// a headless run) — nothing is heard there, and the reply adds a
    /// `hint` pointing at `render_and_analyze` to hear-check the song
    /// offline.
    ///
    /// Example: `{"cmd":"play","args":{}}`
    Play {},

    /// Stop playback.
    ///
    /// Runtime state only (see `play`): sets `playing` false and moves
    /// the playhead back to where the last `play` (or `start_recording`)
    /// began, so play → stop → play repeats the same passage. NOT
    /// undoable. Returns `{"playing":false,"playhead_ticks":<ticks>}`.
    ///
    /// Example: `{"cmd":"stop","args":{}}`
    Stop {},

    /// Start recording onto every record-armed audio track.
    ///
    /// Needs at least one armed audio track — arm one first with
    /// `set_track_arm`; the error lists the audio track ids when none
    /// is armed. Errors `already recording` while a take is running
    /// (stop it with `stop_recording`). Recording starts at the current
    /// playhead and starts playback like `play`. Runtime state only:
    /// not saved, not synced, NOT undoable — `get_transport` →
    /// `recording` reports `{start_tick, tracks}` while it runs.
    /// Returns `{"recording":true,"start_tick":<ticks>,"tracks":[<armed track ids>],"playing":true}`.
    ///
    /// Example: `{"cmd":"start_recording","args":{}}`
    StartRecording {},

    /// Stop the running recording.
    ///
    /// Errors when nothing is recording (`start_recording` first).
    /// Clears `get_transport` → `recording`; playback keeps its state —
    /// call `stop` to also halt playback. Returns
    /// `{"start_tick":<ticks>,"tracks":[<armed track ids>]}` — where the
    /// take began and which tracks it covered, so the host knows where
    /// to land the recorded files.
    ///
    /// When the host has an engine recorder attached, the reply also
    /// carries `"landed":[{"track","clip","take","audio"}]` — one entry
    /// per armed track, the new take stacked on the clip it covers (or
    /// a new clip at the engine-stamped start tick) — and
    /// `"dropped_frames":<n>`, input frames the recorder lost to
    /// overload (0 normally). Runtime state only, NOT undoable.
    ///
    /// Example: `{"cmd":"stop_recording","args":{}}`
    StopRecording {},

    /// Move the playhead.
    ///
    /// `ticks`: new playhead position in ticks, ≥ 0 (PPQ 960, 4/4: 1 bar
    /// = 3840, one 16th step = 240). Runtime state only, NOT undoable.
    ///
    /// Example: `{"cmd":"set_playhead","args":{"ticks":3840}}`
    SetPlayhead {
        /// Playhead position in ticks, ≥ 0.
        ticks: u64,
    },

    /// Set or clear the loop region.
    ///
    /// Pass `{start, end}` in ticks with 0 ≤ start < end (PPQ 960, 4/4:
    /// 1 bar = 3840), or `{clear:true}` to remove the loop. To loop a
    /// section pass its `start`/`end` from `get_context` →
    /// `project.sections`. Saved in the project doc
    /// (`project.loop_region`) and synced, but NOT undoable —
    /// `undo` skips it.
    ///
    /// Example: `{"cmd":"set_loop","args":{"start":0,"end":7680}}`
    SetLoop {
        /// First tick of the loop (inclusive), ≥ 0. Required with `end`.
        #[serde(default)]
        start: Option<u64>,
        /// Tick after the last looped tick (exclusive), > `start`.
        #[serde(default)]
        end: Option<u64>,
        /// `true` removes the loop; cannot be combined with start/end.
        #[serde(default)]
        clear: Option<bool>,
    },

    /// Turn the metronome on or off.
    ///
    /// `enabled`: true = click on the beats during playback. Saved in the
    /// project doc (`project.metronome`) and synced, but NOT undoable —
    /// `undo` skips it.
    ///
    /// Example: `{"cmd":"set_metronome","args":{"enabled":true}}`
    SetMetronome {
        /// Whether the metronome clicks during playback.
        enabled: bool,
    },

    /// Select the audio output device.
    ///
    /// `id`: a device id from `list_audio_devices` → `devices[].id`, or
    /// null for the system default. Runtime setting: not saved in the
    /// project, NOT undoable. A non-null id is rejected while the
    /// device list is empty — call `list_audio_devices` first.
    ///
    /// Example: `{"cmd":"set_audio_device","args":{"id":null}}`
    SetAudioDevice {
        /// Device id from `list_audio_devices`, or null for the system
        /// default.
        #[serde(default)]
        id: Option<String>,
    },

    /// Select the audio input device recordings and monitoring
    /// capture from.
    ///
    /// `id`: a device id from `list_audio_devices` → `inputs[].id`,
    /// or null for the system default input. Runtime setting: not
    /// saved in the project, NOT undoable. A non-null id is rejected
    /// while the input list is empty — call `list_audio_devices`
    /// first. The host reopens its capture stream on the selection; a
    /// device it cannot open falls back to the system default input
    /// and reports `audio_device_unavailable`.
    ///
    /// Example: `{"cmd":"set_input_device","args":{"id":null}}`
    SetInputDevice {
        /// Input device id from `list_audio_devices` → `inputs`, or
        /// null for the system default.
        #[serde(default)]
        id: Option<String>,
    },

    /// Set the audio engine's sample rate and the output's buffer
    /// size.
    ///
    /// `sample_rate`: Hz — one of `44100`, `48000`, `96000`.
    /// `buffer_size`: frames per audio block — one of `64`, `128`,
    /// `256`, `512`, `1024`, `2048` (smaller = lower latency, higher
    /// CPU). Omit either field to leave it unchanged; defaults are
    /// 48000 Hz / 256 frames. The host reopens the live output with
    /// the requested config: a device that cannot run it keeps its
    /// nearest supported values and the reply's `warning` says what
    /// it opened. Returns `{"sample_rate":<Hz>,"buffer_size":<frames>,
    /// "applied":<bool>}` — `applied` is false on the silent output
    /// (headless or no audio device). Read back via
    /// `list_audio_devices` → `sample_rate`/`buffer_size`. Runtime
    /// setting: not saved in the project, NOT undoable.
    ///
    /// Example: `{"cmd":"set_audio_config","args":{"sample_rate":48000,"buffer_size":256}}`
    SetAudioConfig {
        /// Sample rate in Hz: `44100`, `48000` or `96000`.
        #[serde(default)]
        sample_rate: Option<u32>,
        /// Buffer size in frames: `64`, `128`, `256`, `512`, `1024`
        /// or `2048`.
        #[serde(default)]
        buffer_size: Option<u32>,
    },

    /// Set the input-latency compensation applied when a recording
    /// lands.
    ///
    /// `ms`: how late the input pipeline delivers audio, in
    /// milliseconds, 0.0–500.0 (run `run_latency_calibration` to
    /// measure it on real hardware). While recording, that many ms of
    /// leading captured audio are discarded at write time so the take
    /// lands on the tick it was actually played at — a recording of
    /// the project's own output through a loopback lands aligned with
    /// the timeline. Runtime setting: not saved in the project, NOT
    /// undoable. Read back via `list_audio_devices` →
    /// `latency_offset_ms`. Returns `{"latency_offset_ms":<ms>}`.
    ///
    /// Example: `{"cmd":"set_latency_offset","args":{"ms":10.0}}`
    SetLatencyOffset {
        /// Input latency in milliseconds, 0.0–500.0.
        ms: f64,
    },

    /// Measure the input latency by playing a click and recording it
    /// back, then apply it like `set_latency_offset`.
    ///
    /// The host plays one click into the output, captures ~500 ms of
    /// input, finds the click's onset and sets the offset to the
    /// measured delay — the same state `set_latency_offset` writes,
    /// reported by `list_audio_devices` → `latency_offset_ms`. The
    /// input device must carry the output back (a real loopback
    /// cable, or the loopback test input); nothing is recorded onto
    /// tracks and the transport is left as it was. Returns
    /// `{"offset_ms":<ms>,"delay_frames":<frames>}`. Needs a running
    /// audio engine — a document-only core answers `engine_required`.
    /// Runtime only, NOT undoable.
    ///
    /// Example: `{"cmd":"run_latency_calibration","args":{}}`
    RunLatencyCalibration {},

    /// Set your display name — the name peers see for you in a
    /// multiplayer session (your edits and cursor are labeled "Sam" /
    /// "Sam's agent").
    ///
    /// `name`: free text, at most 32 characters after trimming;
    /// control characters (newlines, tabs) are rejected — pass a
    /// single-line name. An empty or whitespace-only name clears it:
    /// peers then see no name for you. Runtime setting: kept in the
    /// app's settings.json, never in the project document, NOT
    /// undoable. While a sync session is live the host re-publishes
    /// your presence right away so peers see the new name; read it
    /// back any time via `list_peers` → `display_name`. Returns
    /// `{"display_name":<string|null>}`.
    ///
    /// Example: `{"cmd":"set_display_name","args":{"name":"Sam"}}`
    SetDisplayName {
        /// Display name, at most 32 characters after trimming; an
        /// empty string clears it.
        name: String,
    },

    /// Turn the local MCP streamable-HTTP server on or off — off by
    /// default.
    ///
    /// `enabled: true` starts an MCP server on
    /// `http://127.0.0.1:<port>/mcp` (loopback only) serving the same
    /// tools as the MCP stdio transport, guarded by a bearer token
    /// generated fresh on each enable; clients send
    /// `Authorization: Bearer <token>`. `enabled: false` shuts the
    /// listener down (the port closes) and forgets the token.
    /// `port`: TCP port to bind, `0`–`65535` — default `4848`; `0`
    /// binds an ephemeral port; a busy port falls back to an
    /// ephemeral one. Enabling while already running is idempotent:
    /// the current url/token are returned unchanged (the token does
    /// NOT rotate and the port does NOT rebind).
    ///
    /// Returns `{"enabled":true,"url":"http://127.0.0.1:<port>/mcp",
    /// "token":"<64 lowercase hex>"}` when on,
    /// `{"enabled":false,"url":null,"token":null}` when off — read the
    /// state back any time with `get_mcp_server`. Served by the host
    /// (the app or `rdaw-headless`) — a document-only core answers
    /// `engine_required`; a host without the MCP dispatch handle
    /// answers `unavailable`. Runtime state only: never saved in the
    /// project, never synced to peers, NOT undoable.
    ///
    /// Example: `{"cmd":"set_mcp_server","args":{"enabled":true,"port":4848}}`
    SetMcpServer {
        /// `true` starts the server, `false` stops it.
        enabled: bool,
        /// TCP port on 127.0.0.1: default `4848`, `0` = ephemeral;
        /// a busy port falls back to an ephemeral one.
        #[serde(default)]
        port: Option<u16>,
    },

    /// Export the mix to a stereo audio file on this machine — PCM
    /// WAV or MP3, picked by the `path` extension.
    ///
    /// Renders the project offline through the same engine path
    /// `render_and_analyze` uses — a `.wav` export is bit-identical to
    /// that render, an `.mp3` export is the same render encoded to
    /// LAME MP3 (CBR, joint stereo, Xing/Info tag so gapless players
    /// trim encoder delay) — and writes it with no dither and no
    /// reverb tail: the file is exactly the rendered span long. Served
    /// by the host (the app or `rdaw-headless`) on values only — the
    /// document, the live engine and the transport are never touched,
    /// so it is safe during playback; a document-only core answers
    /// `engine_required`. NOT undoable, no history entry.
    ///
    /// `path`: the `.wav` or `.mp3` file to write — the extension is
    /// the format. An absolute path is used as-is (missing parent
    /// directories are created); a relative path lands under
    /// `<project dir>/exports/`; omit it for
    /// `<project dir>/exports/<project name>.wav`. On an unsaved
    /// project a relative or omitted path errors — pass an absolute
    /// path or `save_project` first. A path that would overwrite an
    /// imported audio file or a file under a library folder is
    /// rejected — exports never destroy source audio. Any other
    /// extension errors; a `.mp3` path also errors when the build has
    /// no MP3 encoder.
    /// `bit_depth`: `16` or `24`, default `24` — WAV only; passing it
    /// with an `.mp3` path errors.
    /// `bitrate_kbps`: `128`, `160`, `192`, `224`, `256` or `320`,
    /// default `320` — MP3 only; passing it with a `.wav` path errors.
    /// `sample_rate`: `44100` or `48000`, default `48000`.
    /// `span`: `"song"` (default — tick 0 to the end of the last clip)
    /// or `"loop"` (the project loop region — errors when none is set;
    /// make one with `set_loop`).
    /// `range`: an explicit tick range `{start,end}` (PPQ 960, 4/4:
    /// 1 bar = 3840, `end` > `start`) — overrides `span`.
    ///
    /// Returns `{path, format, frames, seconds, sample_rate, peak_db}`
    /// plus `bit_depth` (WAV) or `bitrate_kbps` (MP3) — `peak_db` is
    /// the rendered stereo peak in dBFS, `null` for digital silence.
    /// A `warning` field appears when the post-export taste signal
    /// could not be saved; the export itself still succeeded.
    ///
    /// An MP3 at 192 kbps: `{"cmd":"export_mix","args":{"path":"/home/me/mix.mp3","bitrate_kbps":192}}`
    ///
    /// Example: `{"cmd":"export_mix","args":{"path":"/home/me/mix.wav","bit_depth":16,"sample_rate":44100}}`
    ExportMix {
        /// Output `.wav` or `.mp3` path (the extension picks the
        /// format): absolute, or relative to
        /// `<project dir>/exports/`; omit for
        /// `<project dir>/exports/<project name>.wav`.
        #[serde(default)]
        path: Option<String>,
        /// PCM bit depth: `16` or `24` (default `24`) — WAV only.
        #[serde(default)]
        bit_depth: Option<u16>,
        /// MP3 bitrate in kbps: `128`, `160`, `192`, `224`, `256` or
        /// `320` (default `320`) — MP3 only.
        #[serde(default)]
        bitrate_kbps: Option<u16>,
        /// Sample rate in Hz: `44100` or `48000` (default `48000`).
        #[serde(default)]
        sample_rate: Option<u32>,
        /// What to render: `"song"` (default) or `"loop"` (the project
        /// loop region). Overridden by `range`.
        #[serde(default)]
        span: Option<String>,
        /// Explicit tick range `{start,end}`, `end` > `start` — when
        /// set it wins over `span`.
        #[serde(default)]
        range: Option<TickRange>,
    },

    /// Import a WAV or MP3 file into the project's audio media.
    ///
    /// `path`: a `.wav` or `.mp3` file on this machine. The source is
    /// read-only — its bytes are never modified — sniffed and
    /// validated as audio (a non-audio file errors
    /// `unsupported_audio` naming the supported formats: WAV, MP3),
    /// hashed with BLAKE3, and copied into the project media dir under
    /// the hash as the file name (no extension — decoders sniff
    /// content). The document stores metadata only — the file
    /// basename, BLAKE3 hex `hash`, `sample_rate`, `channels` and
    /// `frames` — never the path. Re-importing the same bytes returns
    /// the existing audio id (dedup by content hash, no new entry).
    /// `get_context` → `project.audio` lists imported files; create an
    /// audio track for them with `add_track` `kind:"audio"`, and draw
    /// the waveform with `audio_peaks`. Returns `{"audio_id":"<id>"}`.
    /// Undoable — undo removes the metadata entry; the copied file
    /// stays in the media dir.
    ///
    /// Example: `{"cmd":"import_audio","args":{"path":"/home/ada/samples/break.mp3"}}`
    ImportAudio {
        /// Path to a `.wav` or `.mp3` file on this machine; read-only,
        /// never stored in the document.
        path: String,
    },

    /// Replace an imported audio file in place while keeping every clip
    /// that references it.
    ///
    /// `audio`: id of an existing imported audio file (a key of
    /// `get_context` → `project.audio`; an unknown id errors and lists
    /// the valid audio ids with names). `path`: a `.wav` or `.mp3` file
    /// on this machine; read-only, probed and hashed with BLAKE3 into
    /// the project media dir just like `import_audio`. Updates the
    /// existing `project.audio[<audio>]` entry in place (`hash`, `name`,
    /// `sample_rate`, `channels`, `frames`) while keeping its `id` and
    /// `order`, so every clip take pointing at that id follows
    /// automatically. Clips keep their start, length, takes and fades —
    /// if the new file is shorter than a clip, playback simply ends
    /// early. Replacing with the exact same bytes (matching the current
    /// hash) is a no-op (`changed:false`, no undo step); bytes matching
    /// a different audio entry still replace this one. Returns
    /// `{"audio_id":"<id>","hash":"<blake3>","frames":<u64>}`.
    /// Undoable — undo restores the previous file metadata and hash in
    /// one step.
    ///
    /// Example: `{"cmd":"replace_audio","args":{"audio":"a3f9k1","path":"/home/ada/samples/break_v2.wav"}}`
    ReplaceAudio {
        /// Existing audio id from `get_context` → `project.audio`.
        audio: String,
        /// Path to the replacement `.wav` or `.mp3` file on this machine;
        /// read-only, never stored in the document.
        path: String,
    },

    /// Add a folder of audio samples to the local library.
    ///
    /// `path`: a directory on this machine; must exist (a missing or
    /// non-directory path errors and echoes the path back). Stored
    /// canonicalized, so adding the same folder twice — even through a
    /// different spelling — adds nothing, but rescans that folder so
    /// files added since show in vibe search (unchanged files are not
    /// re-embedded). `search_samples` then indexes audio files under it
    /// recursively. Runtime setting only: not
    /// saved in the project, NOT undoable, never synced to peers.
    /// Returns `{"folders":[...]}` — every library folder as a
    /// canonical absolute path.
    ///
    /// Example: `{"cmd":"add_library_folder","args":{"path":"/home/ada/samples"}}`
    AddLibraryFolder {
        /// Existing directory to index; stored canonicalized.
        path: String,
    },

    /// Remove a folder from the local sample library.
    ///
    /// `path`: a folder previously added with `add_library_folder`
    /// (matched by canonical path, so a different spelling of the same
    /// directory also works). An unknown path errors and lists the
    /// current folders — pass one of those. Runtime setting only: not
    /// saved, NOT undoable, never synced. Returns `{"folders":[...]}`.
    ///
    /// Example: `{"cmd":"remove_library_folder","args":{"path":"/home/ada/samples"}}`
    RemoveLibraryFolder {
        /// Folder to remove, as listed by `list_library_folders`.
        path: String,
    },

    /// Append a note to the active taste profile.
    ///
    /// `text`: 1–280 characters after trimming (longer or empty
    /// errors naming the limit); the profile holds at most 64 notes —
    /// when full, the error says to remove one with
    /// `remove_taste_note` and lists the valid indices. Notes are the
    /// free-text part of the user's taste profile (what
    /// `get_taste` → `active.notes` returns); write short, musical
    /// observations ("hats ~60% velocity", "likes swung 16ths").
    /// Taste memory lives in the app data dir, not the project:
    /// `changed:false`, NOT undoable, never synced to peers. Returns
    /// `{"index":<note index>}`.
    ///
    /// Example: `{"cmd":"add_taste_note","args":{"text":"hats ~60% velocity"}}`
    AddTasteNote {
        /// Note text, 1–280 characters after trimming.
        text: String,
    },

    /// Replace the text of one note in the active taste profile.
    ///
    /// `index`: a note index from `get_taste` → `active.notes`
    /// (0-based, in list order); an out-of-range index errors and
    /// lists the valid indices and the current notes, like
    /// `remove_taste_note`. `text`: the new note text — 1–280
    /// characters after trimming, like `add_taste_note` (empty or
    /// longer errors naming the limit). The note at `index` is
    /// replaced in place; the other notes keep their order. Taste
    /// memory is app data, not project data: `changed:false`, NOT
    /// undoable. Returns `{"index":<index>,"text":<new text>}`.
    ///
    /// Example: `{"cmd":"edit_taste_note","args":{"index":0,"text":"hats ~70% velocity"}}`
    EditTasteNote {
        /// 0-based index into `get_taste` → `active.notes`.
        index: u64,
        /// New note text, 1–280 characters after trimming.
        text: String,
    },

    /// Remove one note from the active taste profile by index.
    ///
    /// `index`: a note index from `get_taste` → `active.notes`
    /// (0-based, in list order). An out-of-range index errors and
    /// lists the valid indices and the current notes. Taste memory is
    /// app data, not project data: `changed:false`, NOT undoable.
    /// Returns `{"index":<removed index>,"count":<notes left>}`.
    ///
    /// Example: `{"cmd":"remove_taste_note","args":{"index":0}}`
    RemoveTasteNote {
        /// 0-based index into `get_taste` → `active.notes`.
        index: u64,
    },

    /// Make a taste profile the active one.
    ///
    /// `profile_id`: an id from `get_taste` → `profiles[].id` (or the
    /// `profile_id` `import_taste` returned); an unknown id errors
    /// and lists the valid ids with their names. The active profile
    /// is what `get_taste` → `active` reports and what `export_taste`
    /// writes. Taste memory is app data, not project data:
    /// `changed:false`, NOT undoable. Returns
    /// `{"profile_id":<id>,"name":<name>}`.
    ///
    /// Example: `{"cmd":"set_active_taste","args":{"profile_id":"tp3f9k1a2b4c6d"}}`
    SetActiveTaste {
        /// Profile id from `get_taste` → `profiles[].id`.
        profile_id: String,
    },

    /// Export the active taste profile to a `.taste` file.
    ///
    /// `path`: where to write the file; must end in `.taste` (any
    /// other ending errors with a fixed example). The file is a
    /// shareable JSON snapshot of the ACTIVE profile: name, learned
    /// stats (tempo histogram, swing mean, per-role velocity ranges,
    /// kept-vs-discarded dice strengths, favored-sound centroids, mix
    /// offsets) and notes. It never contains paths, file names, or
    /// peer ids — ids are random and paths and file names in notes
    /// are replaced by `[file]`. Share it with `import_taste` on the
    /// other side. Taste memory is app data, not project data:
    /// `changed:false`, NOT undoable. Returns
    /// `{"path":<path>,"profile_id":<id>}`.
    ///
    /// Example: `{"cmd":"export_taste","args":{"path":"/home/ada/my.taste"}}`
    ExportTaste {
        /// Output path ending in `.taste`.
        path: String,
    },

    /// Import a `.taste` file as a new (inactive) taste profile.
    ///
    /// `path`: a `.taste` file written by `export_taste`. An
    /// unreadable file errors naming the problem; a file that is not
    /// a valid `.taste` document errors `invalid_args`. The profile
    /// is added to the store but NOT activated — call
    /// `set_active_taste` with the returned id next. If its id is
    /// already taken the profile gets a fresh id. Returns
    /// `{"profile_id":<final id>,"name":<name>}`. Taste memory is app
    /// data, not project data: `changed:false`, NOT undoable.
    ///
    /// Example: `{"cmd":"import_taste","args":{"path":"/home/ada/my.taste"}}`
    ImportTaste {
        /// Path of an existing `.taste` file.
        path: String,
    },

    /// Download an AI model to this machine.
    ///
    /// `name`: a model from the manifest — `"clap"` (vibe search) or
    /// `"htdemucs"` (stem splitting, see `split_stems`); an unknown
    /// name errors and lists the valid names. Files are fetched into
    /// the app data dir and SHA-256-verified before use; a model whose
    /// files are all on disk is already ready.
    ///
    /// The fetch runs in the background and the call returns at once:
    /// `{"status":"downloading"}` when a fetch started or is already
    /// running (a second call never spawns a second download — poll
    /// progress with `ml_status` → `models[]`), or `{"status":"ready"}`
    /// when nothing needed fetching. When the CLAP download finishes,
    /// the host starts indexing the library folders in the background.
    /// Runtime only: not saved in the project, NOT undoable. Served by
    /// the host (the app or `rdaw-headless`) — a document-only core
    /// answers `engine_required`.
    ///
    /// Example: `{"cmd":"download_model","args":{"name":"clap"}}`
    DownloadModel {
        /// Model name from the manifest — `"clap"` or `"htdemucs"`.
        name: String,
    },

    /// Split an imported audio file into stems — `"drums"`, `"bass"`,
    /// `"other"`, `"vocals"` — with the local HT-Demucs model.
    ///
    /// `audio`: an audio id from `get_context` → `project.audio` — the
    /// file to split (the source audio is never modified). `stems`:
    /// which stems to keep — a non-empty subset of
    /// `["drums","bass","other","vocals"]` with no duplicates; omit
    /// for all four.
    ///
    /// The model must be downloaded first:
    /// `download_model {"name":"htdemucs"}` (watch progress with
    /// `ml_status`). The split then runs in the background and this
    /// call returns at once with `{"job_id":"<id>"}` — poll
    /// `job_status` with that id until `state` is not `"running"`
    /// (about 3 s per 8 s of audio on CPU), or stop it with
    /// `cancel_job`. When it finishes, the stems land as new audio
    /// tracks named `"<source name without extension> <stem>"`, each
    /// holding one clip that starts at the source's first clip start
    /// (tick 0 when the source has no clip) and covers the stem's
    /// full length. Every stem file is a new `project.audio` entry
    /// with `derived_from {audio:<source>, kind:"stem:<stem>"}` and
    /// the whole result is ONE undo step ("Split stems: <source
    /// name>") — a single `undo` removes all the stem tracks.
    /// Typical next step: point an instrument track's Slicer at the
    /// drums stem — `set_instrument` `{"preset":"slicer","audio":
    /// "<stem audio_id>"}` — then `auto_slice`. Runtime only, NOT
    /// undoable itself. Served by the host (the app or
    /// `rdaw-headless`) — a document-only core answers
    /// `engine_required`.
    ///
    /// Split only part of it (much faster: a few bars split in
    /// seconds): pass an audio CLIP id as `audio` to split just the
    /// region that clip plays, and/or `range` `{start_sec,end_sec}`
    /// to slice it further (seconds into the file for an audio id,
    /// into the clip's played region for a clip id). A partial split
    /// lands its stem clips exactly where that audio plays on the
    /// timeline (the clip's start + `range.start_sec`). 4 bars at 120
    /// BPM from a clip's start: `"range":{"start_sec":0,"end_sec":8}`.
    ///
    /// Example: `{"cmd":"split_stems","args":{"audio":"a4f2c1","stems":["drums","vocals"]}}`
    SplitStems {
        /// Audio id from `get_context` → `project.audio` to split, or
        /// an audio clip id to split only the region it plays.
        audio: String,
        /// Subset of `["drums","bass","other","vocals"]` to keep;
        /// omit for all four. No duplicates; non-empty when given.
        #[serde(default)]
        stems: Option<Vec<String>>,
        /// Optional `{start_sec, end_sec}` slice in seconds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range: Option<SecRange>,
    },

    /// Analyze one pitched note and rebuild it from additive sine partials +
    /// band noise on a new `"Resynth: <name>"` audio track (one undo step,
    /// source untouched). Returns `{audio_id,track_id,f0_hz,partials,ruler,summary}`.
    ///
    /// Example: `{"cmd":"resynthesize_note","args":{"audio":"a4f2c1"}}`
    ResynthesizeNote {
        /// Audio id or audio clip id.
        audio: String,
        /// Optional `{start_sec, end_sec}` slice.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range: Option<SecRange>,
    },

    /// Build a playable formant-preserving `resynth` instrument with a ~30 ms
    /// derived attack splice from one pitched note (one undo step, source
    /// untouched). Omit `track` to create a new track + pattern + clip.
    ///
    /// Example: `{"cmd":"resynth_instrument","args":{"audio":"a4f2c1"}}`
    ResynthInstrument {
        /// Audio id or audio clip id.
        audio: String,
        /// Optional `{start_sec, end_sec}` slice.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range: Option<SecRange>,
        /// Optional existing instrument track id.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        track: Option<String>,
        /// Optional new track name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },

    /// Sculpt a `resynth` instrument in one undo step: per-partial gains
    /// (`0..=4`), brightness (`-12..=12` dB/oct), decay stretch (`0.25..=4`),
    /// freeze time (`0..=duration_sec` or `unfreeze: true`), attack (`0..=100`
    /// ms), or morph blend (`0..=1`). Omit fields to keep unchanged.
    ///
    /// Example: `{"cmd":"sculpt_resynth","args":{"track":"t2","brightness":3.0,"decay_stretch":1.5}}`
    SculptResynth {
        /// Resynth instrument track id.
        track: String,
        /// Per-partial `{index, gain}` edits (`0..=4`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        partial_gains: Option<Vec<PartialGainEdit>>,
        /// Brightness tilt (`-12..=12` dB/oct).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        brightness: Option<f64>,
        /// Decay stretch (`0.25..=4.0`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        decay_stretch: Option<f64>,
        /// Freeze time in seconds (`0..=duration_sec`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        freeze_sec: Option<f64>,
        /// Set `true` to clear freeze.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unfreeze: Option<bool>,
        /// Morph blend (`0..=1`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        morph_amount: Option<f64>,
        /// Attack splice ms (`0..=100`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attack_ms: Option<f64>,
    },

    /// Analyze a second note and attach it as a `resynth` track's morph target
    /// (one undo step, source untouched).
    ///
    /// Example: `{"cmd":"set_resynth_morph_target","args":{"track":"t2","audio":"a9b1c2","amount":0.5}}`
    SetResynthMorphTarget {
        /// Resynth instrument track id.
        track: String,
        /// Second note's audio id or clip id.
        audio: String,
        /// Optional `{start_sec, end_sec}` slice.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range: Option<SecRange>,
        /// Optional initial morph blend (`0..=1`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        amount: Option<f64>,
    },

    /// Fit an Osmium (`synth_model = 1`) track's params to a target single note
    /// using measurement initialization + seeded evolutionary search scored by
    /// the STFT ruler (one undo step, source untouched).
    ///
    /// Example: `{"cmd":"match_synth","args":{"track":"t2","target":"a4f2c1"}}`
    MatchSynth {
        /// Osmium synth track id.
        track: String,
        /// Target audio id or audio clip id.
        target: String,
        /// Optional `{start_sec, end_sec}` slice.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range: Option<SecRange>,
        /// Render budget (`8..=120`, default `48`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_renders: Option<u32>,
        /// Optional RNG seed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<u64>,
    },

    /// Cancel a running background job — a `split_stems` stem split
    /// or a `record_bars` take (`hum_to_notes`/`beatbox_to_pattern`
    /// return `job_id`s like `"capture-<n>"`).
    ///
    /// `job_id`: the id the background command returned. A
    /// still-running job stops and this returns
    /// `{"job_id","state":"cancelled"}`; a job that already ended
    /// returns its final state (`"done"`, `"cancelled"` or `"error"`)
    /// instead — check `job_status` for the full record. Cancelling
    /// a running `record_bars` take also returns the transport to the
    /// state it had when the take armed (the `stop` transport command
    /// does the same). Cancelling a finished job never removes what
    /// already landed — `undo` does. Runtime only, NOT undoable.
    /// Served by the host (the app or `rdaw-headless`) — a
    /// document-only core answers `engine_required`.
    ///
    /// Example: `{"cmd":"cancel_job","args":{"job_id":"capture-1"}}`
    CancelJob {
        /// Job id returned by a background command such as
        /// `split_stems` or a `record_bars` call.
        job_id: String,
    },

    /// Turn a hummed take into notes: a local pitch model transcribes
    /// the take, the notes quantize to the 16th grid and land as a
    /// NEW alternative in the track's slot — the previous pattern
    /// stays on the stack (flip back with `[` `]` or the stack badge).
    ///
    /// `track`: id of a melodic instrument track — a synth, melodic
    /// sampler or slicer. A kit or audio track errors and lists the
    /// melodic track ids with their kinds.
    ///
    /// Pass exactly one of `audio` or `record_bars` (sending both or
    /// neither errors saying which to pass):
    /// - `audio`: an audio id from `get_context` → `project.audio`
    ///   whose take is transcribed (the source file is never
    ///   modified). Synchronous: returns `{"pattern_id":"<id>"}`.
    /// - `record_bars`: a BACKGROUND job — record this many bars
    ///   (1–16) from the input while the transport rolls from the
    ///   playhead at the project tempo (hum along to the song). The
    ///   call returns at once with `{"job_id":"capture-<n>","bars":
    ///   <n>}` — poll `job_status {"job_id":"capture-<n>"}` until
    ///   `state` is not `"running"` (it reports `bars_done` of
    ///   `bars_total` as the take rolls), then read
    ///   `result.pattern_id` — or `error` when it failed.
    ///   `cancel_job` or the `stop` transport command ends the take
    ///   early and lands nothing. When the take ends the transport
    ///   goes back the way it was: stopped at the take's start tick
    ///   when it was not already playing, left rolling when it was.
    ///   Needs the audio engine — a document-only host answers
    ///   `engine_required` and suggests `audio` instead. Without the
    ///   Basic Pitch model the call fails at once with `model_missing`
    ///   (before recording). If nobody
    ///   polls, the take still finishes (and lands or fails) at the
    ///   next command or `job_status` call.
    ///
    /// `key_snap`: snap every detected note to the nearest pitch in
    /// the project key (default true) — pass false to keep the
    /// transcription chromatic.
    ///
    /// The result lands in the slot of the track's earliest clip as
    /// the new active alternative — a track with no clip gets a slot
    /// and a clip at tick 0. The landing is ONE undo step ("Hum to
    /// notes"). Served by the host (the app or `rdaw-headless`) — a
    /// document-only core answers `engine_required`.
    ///
    /// For a recording of real instruments (a song, a stem, a played
    /// part) use `transcribe_audio` instead: it takes a clip and a
    /// range, keeps chromatic notes and can skip quantizing.
    ///
    /// Example: `{"cmd":"hum_to_notes","args":{"track":"t3f9k1","record_bars":4}}`
    HumToNotes {
        /// Id of a melodic instrument track (synth, melodic sampler
        /// or slicer).
        track: String,
        /// Audio id to transcribe — exactly one of
        /// `audio`/`record_bars`.
        #[serde(default)]
        audio: Option<String>,
        /// Bars to record from the input, 1–16 — a background job:
        /// returns `{"job_id","bars"}` at once; poll `job_status` for
        /// the take and its `result.pattern_id`. Rolls the transport
        /// from the playhead at the project tempo; needs the audio
        /// engine. Exactly one of `audio`/`record_bars`.
        #[serde(default)]
        record_bars: Option<u32>,
        /// Snap detected notes into the project key; default true.
        #[serde(default)]
        key_snap: Option<bool>,
    },

    /// Transcribe recorded music — a song, a stem, a played part, not
    /// just humming — into notes with the local Basic Pitch model,
    /// which hears several notes at once (chords, bass under a
    /// melody). The notes land as a NEW alternative in the track's
    /// slot — the previous pattern stays on the stack. ONE undo step
    /// ("Transcribe audio"). The source is never modified and no media
    /// is added.
    ///
    /// `track`: id of a melodic instrument track (synth, GM program,
    /// melodic sampler or slicer); a kit or audio track errors and
    /// lists the melodic track ids. Chords need a polyphonic
    /// instrument — e.g. make one with `add_track`
    /// `{"kind":"instrument","instrument_preset":"gm_000"}`. On a
    /// track with no pattern clip yet the new clip is placed where the
    /// source plays (an audio clip's start + `range.start_sec`), so
    /// the notes line up with the recording; a track that already has
    /// a clip gets the notes in its earliest clip, measured from that
    /// clip's start.
    ///
    /// `source`: an audio id (`get_context` → `project.audio`) or an
    /// audio clip id (the region it plays, active take). `range`:
    /// optional `{start_sec,end_sec}` slice into that material (4 bars
    /// at 120 BPM = 8 s). The result is capped at 64 bars — a longer
    /// source errors asking for a `range`.
    ///
    /// `quantize`: `"16th"` (default, 240 ticks), `"16th_triplet"`
    /// (160), `"8th_triplet"` (320), or `"off"` to keep the played
    /// timing. `min_key`/`max_key`: keep only notes in this MIDI range
    /// (0–127; e.g. 28–55 pulls out a bass line). `key_snap`: snap
    /// notes into the project key — default false, so passing tones
    /// survive. Velocity follows the detected loudness.
    ///
    /// Tips: transcribe a stem (`split_stems` with a clip id or
    /// `range` is quick) for much cleaner parts than a full mix; run
    /// `analyze_audio` with `["bpm","key"]` and `set_tempo` first so
    /// the grid matches the recording. Returns
    /// `{"pattern_id","notes":<count>}`, plus `"source_bpm"` when the
    /// source is long enough to measure (about 4 s) and a
    /// `"tempo_warning"` when it differs from the project tempo by
    /// more than 3% (half/double time counts as a match) — the notes
    /// then sit on the wrong grid: `set_tempo` to `source_bpm` and
    /// transcribe again. Served by the host (the app
    /// or `rdaw-headless`) — a document-only core answers
    /// `engine_required`.
    ///
    /// Example: `{"cmd":"transcribe_audio","args":{"track":"t3f9k1","source":"c7d2e1","range":{"start_sec":0,"end_sec":8},"min_key":28,"max_key":55}}`
    TranscribeAudio {
        /// Id of a melodic instrument track.
        track: String,
        /// Audio id or audio clip id to transcribe.
        source: String,
        /// Optional `{start_sec, end_sec}` slice in seconds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range: Option<SecRange>,
        /// `"16th"` (default), `"16th_triplet"`, `"8th_triplet"` or `"off"`.
        #[serde(default)]
        quantize: Option<String>,
        /// Lowest MIDI note kept, 0–127; default 0.
        #[serde(default)]
        min_key: Option<u8>,
        /// Highest MIDI note kept, 0–127; default 127.
        #[serde(default)]
        max_key: Option<u8>,
        /// Snap notes into the project key; default false.
        #[serde(default)]
        key_snap: Option<bool>,
    },

    /// Turn a beatboxed take into a drum pattern: a local onset
    /// detector + classifier labels each hit kick, snare or hat, the
    /// hits map onto the kit's pads and quantize to 16th steps,
    /// landing as a NEW alternative in the track's slot — the
    /// previous pattern stays on the stack.
    ///
    /// `track`: id of a kit track (a kit-sampler instrument — make
    /// one with `add_track` preset `"starter_kit"`). A synth, slicer
    /// or audio track errors and lists the kit track ids.
    ///
    /// Pass exactly one of `audio` or `record_bars` (sending both or
    /// neither errors saying which to pass):
    /// - `audio`: an audio id from `get_context` → `project.audio`
    ///   whose take is transcribed (the source file is never
    ///   modified). Synchronous: returns `{"pattern_id":"<id>",
    ///   "hits":<n>,"labeler":"<which labeler ran>"}`.
    /// - `record_bars`: a BACKGROUND job — record this many bars
    ///   (1–16) from the input while the transport rolls from the
    ///   playhead at the project tempo (beatbox along to the song).
    ///   The call returns at once with `{"job_id":"capture-<n>",
    ///   "bars":<n>}` — poll `job_status {"job_id":"capture-<n>"}`
    ///   until `state` is not `"running"` (it reports `bars_done` of
    ///   `bars_total` as the take rolls), then read
    ///   `result.pattern_id` (plus `result.hits`/`result.labeler`) —
    ///   or `error` when it failed. `cancel_job` or the `stop`
    ///   transport command ends the take early and lands nothing.
    ///   When the take ends the transport goes back the way it was:
    ///   stopped at the take's start tick when it was not already
    ///   playing, left rolling when it was. Needs the audio engine —
    ///   a document-only host answers `engine_required` and suggests
    ///   `audio` instead. If nobody polls, the take still finishes
    ///   (and lands or fails) at the next command or `job_status`
    ///   call.
    ///
    /// Hits land as one-step notes on the kit's kick/snare/hat pads —
    /// matched by sample name (`kit:kick`, `kit:snare`,
    /// `kit:hat_closed`, …); a kit missing a needed pad errors and
    /// lists its pads. The result is the new active alternative in
    /// the slot of the track's earliest clip — a track with no clip
    /// gets a slot and a clip at tick 0. The landing is ONE undo step
    /// ("Beatbox to pattern"). Served by the host (the app or
    /// `rdaw-headless`) — a document-only core answers
    /// `engine_required`.
    ///
    /// Example: `{"cmd":"beatbox_to_pattern","args":{"track":"t3f9k1","audio":"a4f2c1"}}`
    BeatboxToPattern {
        /// Id of a kit (drum sampler) track.
        track: String,
        /// Audio id to transcribe — exactly one of
        /// `audio`/`record_bars`.
        #[serde(default)]
        audio: Option<String>,
        /// Bars to record from the input, 1–16 — a background job:
        /// returns `{"job_id","bars"}` at once; poll `job_status` for
        /// the take and its `result.pattern_id`. Rolls the transport
        /// from the playhead at the project tempo; needs the audio
        /// engine. Exactly one of `audio`/`record_bars`.
        #[serde(default)]
        record_bars: Option<u32>,
    },

    /// Hear a sample once through the engine's preview voice — mixed
    /// over whatever is playing, also while stopped. Runtime only: no
    /// document write, NOT undoable, never synced.
    ///
    /// Pass exactly one of `sample` or `path`:
    /// - `sample`: a `"kit:<name>"` starter-kit ref — the same refs
    ///   `add_pad` accepts (an unknown ref errors and lists them).
    /// - `path`: an absolute file path as returned by a
    ///   `search_samples` folder hit (`results[].path`). It must
    ///   canonicalize to a file under a folder in
    ///   `list_library_folders`; any other path errors and lists the
    ///   folders — arbitrary paths are never read. Only `.wav` files
    ///   preview for now: other extensions error "preview supports
    ///   .wav until the M7 decoder; use a kit sample or a .wav".
    ///
    /// `gain_db`: preview loudness, −60–12 dB, default 0. A new
    /// preview cuts the one still sounding. With no audio engine
    /// attached (document-only host, no output) the call still
    /// validates and returns `{"previewing":"<name>"}` — there is
    /// simply nothing to play through. Returns
    /// `{"previewing":"<name>"}` — the kit sample name or the file
    /// stem.
    ///
    /// Example: `{"cmd":"preview_sample","args":{"sample":"kit:snare"}}`
    PreviewSample {
        /// Starter-kit ref `"kit:<name>"`. Mutually exclusive with
        /// `path`.
        #[serde(default)]
        sample: Option<String>,
        /// Absolute `.wav` path under a library folder, from a
        /// `search_samples` folder hit. Mutually exclusive with
        /// `sample`.
        #[serde(default)]
        path: Option<String>,
        /// Preview gain in dB, −60–12; default 0.
        #[serde(default)]
        gain_db: Option<f64>,
    },

    /// Audition a key on an instrument track through the engine's
    /// preview voice: plays, once, exactly what a note with that `key`
    /// would sound like on that track right now — on a kit the pad
    /// mapped to the key (pad gain/pan/pitch/start-end/ADSR), on a
    /// synth or 808 the track's current params rendered live, on a
    /// melodic sampler its sample pitched to the key, on a slicer the
    /// slice at `key`. Powers the piano-roll keyboard column and "PC
    /// keyboard as piano". Works while stopped and while playing (it
    /// mixes over the transport). Runtime only: no document write, NOT
    /// undoable, never synced.
    ///
    /// `track`: id of an existing instrument track (an unknown or
    /// audio-track id errors and lists the instrument track ids).
    /// `key`: MIDI note 0–127; on a kit, a key with no pad errors and
    /// lists the kit's keys; on a melodic sampler with no playable
    /// sample the call errors naming `set_instrument_param` to pick
    /// one. `velocity`: 0–1, default 0.8. A new audition cuts the
    /// preview still sounding. With no audio engine attached the call
    /// still validates and returns `{"auditioning":<key>}` — nothing
    /// plays.
    ///
    /// Example: `{"cmd":"audition_note","args":{"track":"t3f9k1","key":38}}`
    AuditionNote {
        /// Id of the instrument track to audition.
        track: String,
        /// MIDI note number, 0–127.
        key: u8,
        /// Velocity 0–1; default 0.8.
        #[serde(default)]
        velocity: Option<f64>,
    },

    /// Preview one continuous-control value through the host's audio
    /// engine without writing the document.
    ///
    /// This is the low-latency gesture path behind fader, pan, send,
    /// effect-param, and synth-param drags: the host validates the target
    /// exactly like the matching committed setter, applies the value to
    /// the live engine when it can, and keeps history untouched. Runtime
    /// only: no document write, NOT undoable, never synced. UIs may send
    /// it repeatedly during a pointer drag and must send the committed
    /// setter once on release. `value` uses the same native unit and range
    /// as the matching setter (dB for volume/send, −1–1 for pan, native
    /// param units for effect/instrument params). Returns the same shape
    /// as the matching setter with `changed:false`. Unsupported live
    /// targets (for example plugin-owned params) still validate; the host
    /// simply has nothing it can preview before the release commit.
    ///
    /// Example: `{"cmd":"preview_param","args":{"target":{"kind":"track_pan","track":"t3f9k1"},"value":-0.25}}`
    PreviewParam {
        /// What the preview moves.
        target: PreviewParamTarget,
        /// Preview value in the target's native units.
        value: f64,
    },

    /// Append a message to the project's agent chat.
    ///
    /// `role`: `"user"` (a human's prompt) or `"assistant"` (the
    /// agent's reply); any other value errors and lists the two.
    /// `text`: the message body, at most 20000 characters (a longer
    /// text errors and states the limit). `chips`: optional tool-call
    /// chip labels shown under the message — at most 50 chips, each at
    /// most 160 characters; a violation errors and names the limit and
    /// the offending index. Returns `{"id":"<id>"}`.
    ///
    /// Chat lives in the project document (saved, synced, read back
    /// with `get_chat`) but is NOT a project-history moment: the commit
    /// is hidden from `list_history` and `undo` never removes messages.
    /// It is safe to call inside `begin_tx`…`end_tx` — the message does
    /// not join that undo group.
    ///
    /// Example: `{"cmd":"add_chat_message","args":{"role":"assistant","text":"Added a boom bap kick on steps 1 and 9.","chips":["toggle_step","toggle_step"]}}`
    AddChatMessage {
        /// `"user"` or `"assistant"`.
        role: String,
        /// Message text, at most 20000 characters.
        text: String,
        /// Tool-call chip labels: at most 50, each at most 160
        /// characters.
        #[serde(default)]
        chips: Option<Vec<String>>,
    },

    /// Delete every agent chat message (`/clear`).
    ///
    /// The agent then starts with a fresh context. Hidden from
    /// `list_history` like `add_chat_message`; `undo` does not bring the
    /// messages back. Returns `{"removed":<count>}`.
    ///
    /// Example: `{"cmd":"clear_chat","args":{}}`
    ClearChat {},

    /// Focus a UI view — the playlist, step sequencer, piano roll, or
    /// mixer.
    ///
    /// `view`: `"playlist"` | `"steps"` | `"piano"` | `"mixer"`; any
    /// other value errors and lists the four. `target`: the id of the
    /// pattern or track the view shows (an unknown id errors and lists
    /// the valid pattern and track ids); omit it to keep the current
    /// target, pass `null` to clear it. `range`: the visible tick
    /// range `{start,end}` with `end` > `start` (PPQ 960, 4/4: 1 bar =
    /// 3840, one 16th step = 240); omit it to keep the current range,
    /// pass `null` to clear it.
    ///
    /// Runtime view state only: never written to the document, never
    /// synced to peers, NOT undoable and no history entry — safe to
    /// call inside `begin_tx`…`end_tx` (it never joins the undo group).
    /// Returns `{"view":{view,target,range,selection}}` — the full
    /// view state (`selection` is set with `select`).
    ///
    /// Example: `{"cmd":"show","args":{"view":"steps","target":"p3f9k1"}}`
    Show {
        /// Which view to focus: `"playlist"`, `"steps"`, `"piano"` or
        /// `"mixer"`.
        view: String,
        /// Pattern or track id the view focuses on. Omit to keep the
        /// current target; `null` clears it.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_some"
        )]
        target: Option<Option<String>>,
        /// Visible tick range `{start,end}` (`end` > `start`). Omit to
        /// keep the current range; `null` clears it.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_some"
        )]
        range: Option<Option<TickRange>>,
    },

    /// Replace the current selection with a list of entity ids.
    ///
    /// `entities`: every id must exist — a track id
    /// (`get_context` → `project.tracks[].id`), a pattern id (a key of
    /// `project.patterns`), a slot id (a key of `project.slots`), or a
    /// note id (`get_pattern` → `notes[].id`); unknown ids error and
    /// name the unknown ones plus where valid ids come from. `[]`
    /// clears the selection.
    ///
    /// Runtime view state only, like `show`: not in the document, NOT
    /// undoable, no history entry, safe inside a transaction. Returns
    /// `{"view":{view,target,range,selection}}`.
    ///
    /// Example: `{"cmd":"select","args":{"entities":["t3f9k1","p3f9k1"]}}`
    Select {
        /// Entity ids to select — track, pattern, slot or note ids.
        /// `[]` clears the selection.
        entities: Vec<String>,
    },

    /// Start hosting this project for multiplayer and mint a join
    /// ticket to hand to a peer.
    ///
    /// NOT undoable (network). Returns `{"ticket":"rdaw1…"}` — the
    /// peer joins with `join {"ticket":"<that text>"}`. The sync
    /// endpoint binds lazily on this first call — no network runs
    /// until an invite is created or a join is made. Every earlier
    /// ticket keeps admitting peers until `revoke_invites` rotates the
    /// secret; the peer list is `list_peers`. Errors:
    /// `already_joined` when this node joined someone else's session
    /// (`leave` first, which keeps the synced copy); `engine_required`
    /// when the host is not a running server.
    ///
    /// Example: `{"cmd":"create_invite","args":{}}`
    CreateInvite {},

    /// Kill every outstanding join ticket and drop every connected
    /// peer.
    ///
    /// NOT undoable (network). Rotates the invite secret so all
    /// previously issued `rdaw1…` tickets stop working (a join with
    /// one gets `invite_revoked`) and every authenticated peer is
    /// disconnected. The project itself is untouched and stays fully
    /// editable; mint a fresh ticket with `create_invite` to admit new
    /// peers. Returns `{"revoked":true}`. Errors: `not_hosting` when
    /// no `create_invite` ran — start hosting first.
    ///
    /// Example: `{"cmd":"revoke_invites","args":{}}`
    RevokeInvites {},

    /// Join another peer's hosted project by invite ticket. The live
    /// project is REPLACED by the host's — this node's unsaved local
    /// project is discarded (every peer keeps a full synced copy
    /// afterwards; get it back only by joining again).
    ///
    /// NOT undoable (network). `ticket`: the whole `rdaw1…` text a
    /// host's `create_invite` returned — one line starting with
    /// `rdaw1`. Returns `{"joined":true,"peer":"<host node id>"}`; the
    /// host's full history then syncs in, so `get_context` fills in
    /// over the next moments and missing audio follows by hash.
    /// Errors: `invalid_ticket` (the text is not a `rdaw1…` ticket —
    /// paste the whole line); `invite_revoked` (the host rotated
    /// invites — ask it for a new one); `wrong_project`;
    /// `connect`/`timeout` (host unreachable — check the ticket is
    /// complete and the host online); `already_hosting` (this node is
    /// hosting — `leave` first); `tx_open` (a `begin_tx` group is open
    /// — `end_tx` first).
    ///
    /// Example: `{"cmd":"join","args":{"ticket":"rdaw1abc…"}}`
    Join {
        /// The `rdaw1…` ticket text a host's `create_invite` returned.
        ticket: String,
    },

    /// Leave the multiplayer session.
    ///
    /// NOT undoable (network). As a joined peer this drops the link to
    /// the host; as the host it stops sharing — all tickets die and
    /// every peer is dropped (peers keep their synced copy). The local
    /// copy of the project stays fully editable either way — every
    /// peer owns a full copy. Returns `{"left":true}`. Errors:
    /// `not_joined` when no session is running (nothing to leave —
    /// `create_invite` to host or `join` a ticket first).
    ///
    /// Example: `{"cmd":"leave","args":{}}`
    Leave {},

    /// Follow a peer's view: while following, every `{view, target}`
    /// the peer's presence reports is applied locally through the same
    /// path as `show` — you see what they look at. Selection and
    /// transport are never mirrored.
    ///
    /// NOT undoable (network/runtime view state). `peer`: a connected
    /// peer id from `list_peers` → `peers[].peer`; `null` (or the field
    /// omitted) stops following — which also happens by itself when the
    /// peer leaves or the session ends. Returns
    /// `{"following":"<peer id>"|null}`; `list_peers` → `following`
    /// reports the same. Errors: `not_in_session` when no session runs
    /// (`create_invite` to host or `join` a ticket first);
    /// `invalid_args` for an id no connected peer has — the message
    /// lists the connected peer ids.
    ///
    /// Example: `{"cmd":"follow_peer","args":{"peer":"k51qzi5vv7x4…"}}`
    FollowPeer {
        /// Connected peer id to mirror (`list_peers` → `peers[].peer`);
        /// `null` stops following.
        #[serde(default)]
        peer: Option<String>,
    },
}

impl Command {
    /// The command's snake_case wire name (`"cmd"` tag value).
    pub fn name(&self) -> &'static str {
        match self {
            Command::SetTempo { .. } => "set_tempo",
            Command::SetKey { .. } => "set_key",
            Command::RenameProject { .. } => "rename_project",
            Command::Undo {} => "undo",
            Command::Redo {} => "redo",
            Command::BeginTx { .. } => "begin_tx",
            Command::EndTx { .. } => "end_tx",
            Command::NewProject {} => "new_project",
            Command::SaveProject { .. } => "save_project",
            Command::OpenProject { .. } => "open_project",
            Command::ListHistory { .. } => "list_history",
            Command::PreviewMoment { .. } => "preview_moment",
            Command::RestoreMoment { .. } => "restore_moment",
            Command::CreateBranch { .. } => "create_branch",
            Command::SwitchBranch { .. } => "switch_branch",
            Command::ListBranches { .. } => "list_branches",
            Command::MergeBranch { .. } => "merge_branch",
            Command::ResolveConflict { .. } => "resolve_conflict",
            Command::AddTrack { .. } => "add_track",
            Command::RemoveTrack { .. } => "remove_track",
            Command::RenameTrack { .. } => "rename_track",
            Command::SetTrackColor { .. } => "set_track_color",
            Command::SetTrackRole { .. } => "set_track_role",
            Command::MoveTrack { .. } => "move_track",
            Command::SetTrackMute { .. } => "set_track_mute",
            Command::SetTrackSolo { .. } => "set_track_solo",
            Command::SetTrackArm { .. } => "set_track_arm",
            Command::SetTrackMonitor { .. } => "set_track_monitor",
            Command::CreatePattern { .. } => "create_pattern",
            Command::AddNotes { .. } => "add_notes",
            Command::RemoveNotes { .. } => "remove_notes",
            Command::UpdateNotes { .. } => "update_notes",
            Command::SetPerformance { .. } => "set_performance",
            Command::SetSwing { .. } => "set_swing",
            Command::SetPatternLength { .. } => "set_pattern_length",
            Command::SetRowLength { .. } => "set_row_length",
            Command::ToggleStep { .. } => "toggle_step",
            Command::AddPatternClip { .. } => "add_pattern_clip",
            Command::AddAudioClip { .. } => "add_audio_clip",
            Command::MoveClips { .. } => "move_clips",
            Command::TrimClip { .. } => "trim_clip",
            Command::SplitClip { .. } => "split_clip",
            Command::DuplicateClips { .. } => "duplicate_clips",
            Command::DuplicateRange { .. } => "duplicate_range",
            Command::DeleteClips { .. } => "delete_clips",
            Command::SetClipMuted { .. } => "set_clip_muted",
            Command::SetClipGain { .. } => "set_clip_gain",
            Command::SetClipFades { .. } => "set_clip_fades",
            Command::NormalizeClips { .. } => "normalize_clips",
            Command::StripSilence { .. } => "strip_silence",
            Command::DeleteRange { .. } => "delete_range",
            Command::MakeSlotUnique { .. } => "make_slot_unique",
            Command::AddAlternative { .. } => "add_alternative",
            Command::SetActiveAlternative { .. } => "set_active_alternative",
            Command::Dice { .. } => "dice",
            Command::SetKeeper { .. } => "set_keeper",
            Command::CleanStack { .. } => "clean_stack",
            Command::RemoveAlternative { .. } => "remove_alternative",
            Command::SetActiveTake { .. } => "set_active_take",
            Command::AddSection { .. } => "add_section",
            Command::UpdateSection { .. } => "update_section",
            Command::RemoveSection { .. } => "remove_section",
            Command::SetEnergyPoints { .. } => "set_energy_points",
            Command::FillFromCurve { .. } => "fill_from_curve",
            Command::AddPad { .. } => "add_pad",
            Command::UpdatePad { .. } => "update_pad",
            Command::RemovePad { .. } => "remove_pad",
            Command::SetInstrument { .. } => "set_instrument",
            Command::SetSoundfont { .. } => "set_soundfont",
            Command::SetInstrumentParam { .. } => "set_instrument_param",
            Command::SetSliceMarkers { .. } => "set_slice_markers",
            Command::AutoSlice { .. } => "auto_slice",
            Command::SlicerToKit { .. } => "slicer_to_kit",
            Command::SetTrackVolume { .. } => "set_track_volume",
            Command::SetTrackPan { .. } => "set_track_pan",
            Command::SetSend { .. } => "set_send",
            Command::AddReturn { .. } => "add_return",
            Command::RemoveReturn { .. } => "remove_return",
            Command::AddEffect { .. } => "add_effect",
            Command::RemoveEffect { .. } => "remove_effect",
            Command::MoveEffect { .. } => "move_effect",
            Command::SetEffectBypass { .. } => "set_effect_bypass",
            Command::SetEffectParam { .. } => "set_effect_param",
            Command::SetPandoraCode { .. } => "set_pandora_code",
            Command::SavePandoraProgram { .. } => "save_pandora_program",
            Command::LoadPandoraProgram { .. } => "load_pandora_program",
            Command::DeletePandoraProgram { .. } => "delete_pandora_program",
            Command::AddPluginEffect { .. } => "add_plugin_effect",
            Command::SetPluginInstrument { .. } => "set_plugin_instrument",
            Command::SetPluginParam { .. } => "set_plugin_param",
            Command::OpenPlugin { .. } => "open_plugin",
            Command::AllowPlugin { .. } => "allow_plugin",
            Command::ScanPlugins {} => "scan_plugins",
            Command::SetCompressorSidechain { .. } => "set_compressor_sidechain",
            Command::AddAutomationLane { .. } => "add_automation_lane",
            Command::SetAutomationPoints { .. } => "set_automation_points",
            Command::RemoveAutomationLane { .. } => "remove_automation_lane",
            Command::Play {} => "play",
            Command::Stop {} => "stop",
            Command::StartRecording {} => "start_recording",
            Command::StopRecording {} => "stop_recording",
            Command::SetPlayhead { .. } => "set_playhead",
            Command::SetLoop { .. } => "set_loop",
            Command::SetMetronome { .. } => "set_metronome",
            Command::SetAudioDevice { .. } => "set_audio_device",
            Command::SetInputDevice { .. } => "set_input_device",
            Command::SetAudioConfig { .. } => "set_audio_config",
            Command::SetLatencyOffset { .. } => "set_latency_offset",
            Command::RunLatencyCalibration {} => "run_latency_calibration",
            Command::SetDisplayName { .. } => "set_display_name",
            Command::SetMcpServer { .. } => "set_mcp_server",
            Command::ExportMix { .. } => "export_mix",
            Command::ImportAudio { .. } => "import_audio",
            Command::ReplaceAudio { .. } => "replace_audio",
            Command::AddLibraryFolder { .. } => "add_library_folder",
            Command::RemoveLibraryFolder { .. } => "remove_library_folder",
            Command::AddTasteNote { .. } => "add_taste_note",
            Command::EditTasteNote { .. } => "edit_taste_note",
            Command::RemoveTasteNote { .. } => "remove_taste_note",
            Command::SetActiveTaste { .. } => "set_active_taste",
            Command::ExportTaste { .. } => "export_taste",
            Command::ImportTaste { .. } => "import_taste",
            Command::DownloadModel { .. } => "download_model",
            Command::SplitStems { .. } => "split_stems",
            Command::ResynthesizeNote { .. } => "resynthesize_note",
            Command::ResynthInstrument { .. } => "resynth_instrument",
            Command::SculptResynth { .. } => "sculpt_resynth",
            Command::SetResynthMorphTarget { .. } => "set_resynth_morph_target",
            Command::MatchSynth { .. } => "match_synth",
            Command::CancelJob { .. } => "cancel_job",
            Command::HumToNotes { .. } => "hum_to_notes",
            Command::TranscribeAudio { .. } => "transcribe_audio",
            Command::BeatboxToPattern { .. } => "beatbox_to_pattern",
            Command::PreviewSample { .. } => "preview_sample",
            Command::AuditionNote { .. } => "audition_note",
            Command::PreviewParam { .. } => "preview_param",
            Command::AddChatMessage { .. } => "add_chat_message",
            Command::ClearChat {} => "clear_chat",
            Command::Show { .. } => "show",
            Command::Select { .. } => "select",
            Command::CreateInvite {} => "create_invite",
            Command::RevokeInvites {} => "revoke_invites",
            Command::Join { .. } => "join",
            Command::Leave {} => "leave",
            Command::FollowPeer { .. } => "follow_peer",
        }
    }

    /// Whether the command mutates project state in a way `undo` reverts.
    ///
    /// False for undo/redo themselves, transaction framing, project
    /// lifecycle, transport/settings commands (they either live outside
    /// the doc or commit under the undo-excluded `transport:` origin
    /// prefix), and read-only commands.
    pub fn undoable(&self) -> bool {
        matches!(
            self,
            Command::SetTempo { .. }
                | Command::SetKey { .. }
                | Command::RenameProject { .. }
                | Command::RestoreMoment { .. }
                | Command::ResolveConflict { .. }
                | Command::AddTrack { .. }
                | Command::RemoveTrack { .. }
                | Command::RenameTrack { .. }
                | Command::SetTrackColor { .. }
                | Command::SetTrackRole { .. }
                | Command::MoveTrack { .. }
                | Command::SetTrackMute { .. }
                | Command::SetTrackSolo { .. }
                | Command::SetTrackArm { .. }
                | Command::SetTrackMonitor { .. }
                | Command::CreatePattern { .. }
                | Command::AddNotes { .. }
                | Command::RemoveNotes { .. }
                | Command::UpdateNotes { .. }
                | Command::SetPerformance { .. }
                | Command::SetSwing { .. }
                | Command::SetPatternLength { .. }
                | Command::SetRowLength { .. }
                | Command::ToggleStep { .. }
                | Command::AddPatternClip { .. }
                | Command::AddAudioClip { .. }
                | Command::MoveClips { .. }
                | Command::TrimClip { .. }
                | Command::SplitClip { .. }
                | Command::DuplicateClips { .. }
                | Command::DuplicateRange { .. }
                | Command::DeleteClips { .. }
                | Command::SetClipMuted { .. }
                | Command::SetClipGain { .. }
                | Command::SetClipFades { .. }
                | Command::NormalizeClips { .. }
                | Command::StripSilence { .. }
                | Command::DeleteRange { .. }
                | Command::MakeSlotUnique { .. }
                | Command::AddAlternative { .. }
                | Command::SetActiveAlternative { .. }
                | Command::Dice { .. }
                | Command::SetKeeper { .. }
                | Command::CleanStack { .. }
                | Command::RemoveAlternative { .. }
                | Command::SetActiveTake { .. }
                | Command::AddSection { .. }
                | Command::UpdateSection { .. }
                | Command::RemoveSection { .. }
                | Command::SetEnergyPoints { .. }
                | Command::AddPad { .. }
                | Command::UpdatePad { .. }
                | Command::RemovePad { .. }
                | Command::SetInstrument { .. }
                | Command::SetSoundfont { .. }
                | Command::SetInstrumentParam { .. }
                | Command::SetSliceMarkers { .. }
                | Command::AutoSlice { .. }
                | Command::SlicerToKit { .. }
                | Command::SetTrackVolume { .. }
                | Command::SetTrackPan { .. }
                | Command::SetSend { .. }
                | Command::AddReturn { .. }
                | Command::RemoveReturn { .. }
                | Command::AddEffect { .. }
                | Command::RemoveEffect { .. }
                | Command::MoveEffect { .. }
                | Command::SetEffectBypass { .. }
                | Command::SetEffectParam { .. }
                | Command::SetPandoraCode { .. }
                | Command::LoadPandoraProgram { .. }
                | Command::AddPluginEffect { .. }
                | Command::SetPluginInstrument { .. }
                | Command::SetPluginParam { .. }
                | Command::SetCompressorSidechain { .. }
                | Command::AddAutomationLane { .. }
                | Command::SetAutomationPoints { .. }
                | Command::RemoveAutomationLane { .. }
                | Command::ImportAudio { .. }
                | Command::ReplaceAudio { .. }
                | Command::ResynthesizeNote { .. }
                | Command::ResynthInstrument { .. }
                | Command::SculptResynth { .. }
                | Command::SetResynthMorphTarget { .. }
                | Command::MatchSynth { .. }
        )
    }
}

/// `auto_slice`'s `method` — where the slice markers come from.
/// Serializes as the snake_case strings `"transients"`/`"grid"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AutoSliceMethod {
    /// Onset detection (`rdaw_analysis::onsets`) over the sliced
    /// file's mono mixdown — one marker per detected transient.
    Transients,
    /// `count` evenly spaced markers across the file's duration,
    /// starting at 0.
    Grid,
}

/// One note for [`Command::AddNotes`] — see that command's description for
/// ranges and the meaning of each field.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct NewNote {
    /// MIDI note number, 0–127.
    pub key: u64,
    /// Start offset in ticks from the pattern start, < the pattern's
    /// `length_ticks`.
    pub start: u64,
    /// Note length in ticks, ≥ 1.
    pub len: u64,
    /// Velocity 0–1; default 0.8.
    #[serde(default)]
    pub vel: Option<f64>,
    /// Pitch offset in semitones; default 0.
    #[serde(default)]
    pub detune: Option<f32>,
}

/// Phrase-level gestures for `set_performance`'s `phrase` arg; they
/// expand into ordinary per-note gestures.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PhraseGestures {
    /// Notes to act on; omitted = every note.
    #[serde(default)]
    pub note_ids: Option<Vec<String>>,
    /// Only notes whose written start is in this pattern tick range.
    #[serde(default)]
    pub range: Option<TickRange>,
    /// A rest of at least this many ticks starts a new phrase (default 480).
    #[serde(default)]
    pub gap: Option<u64>,
    /// A player's habits as a preset; expands before `gestures`.
    #[serde(default)]
    pub style: Option<PhraseStyle>,
    /// Applied in order (`gate` first, so `fall` lands on the new end).
    #[serde(default)]
    pub gestures: Vec<PhraseGesture>,
}

/// Named playing styles: preset phrase gestures. Tweak the result with
/// more gestures or per-note `notes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PhraseStyle {
    /// Scoops into phrases, warm late vibrato, soft fall at the end.
    Singer,
    /// Slurred lines, sharp scoops, quick narrow vibrato, short falls.
    BalkanClarinet,
    /// Laid back, scooped entries, long falls, late vibrato.
    JazzHorn,
    /// Slurred bowing with steady vibrato.
    Strings,
    /// Bends into phrases, slides off the ends, notes ring longer.
    Guitar,
}

/// One phrase gesture; `target` picks which selected notes it touches.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum PhraseGesture {
    /// Bend up into the note from `cents` (default −80) over `ms` (90).
    /// Default target `phrase_starts`.
    Scoop {
        #[serde(default)]
        cents: Option<f32>,
        #[serde(default)]
        ms: Option<f32>,
        #[serde(default)]
        target: Option<PhraseTarget>,
    },
    /// Bend off the note's end by `cents` (default −500) over `ms` (200).
    /// Default target `phrase_ends`.
    Fall {
        #[serde(default)]
        cents: Option<f32>,
        #[serde(default)]
        ms: Option<f32>,
        #[serde(default)]
        target: Option<PhraseTarget>,
    },
    /// Set `shift_ms`: + laid back, − pushed. Default target `all`.
    Shift {
        ms: f32,
        #[serde(default)]
        target: Option<PhraseTarget>,
    },
    /// Set vibrato (defaults 5.5 Hz, 20 cents, 150 ms delay). Default `all`.
    Vibrato {
        #[serde(default)]
        rate_hz: Option<f32>,
        #[serde(default)]
        depth_cents: Option<f32>,
        #[serde(default)]
        delay_ms: Option<f32>,
        #[serde(default)]
        target: Option<PhraseTarget>,
    },
    /// Set `gate` (length × written). Default target `all`.
    Gate {
        value: f32,
        #[serde(default)]
        target: Option<PhraseTarget>,
    },
    /// Set `slur` (legato, no new attack; `on` false removes it). Default
    /// target `all`; a phrase's first note is never slurred.
    Slur {
        #[serde(default)]
        on: Option<bool>,
        #[serde(default)]
        target: Option<PhraseTarget>,
    },
}

/// Which selected notes a phrase gesture touches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PhraseTarget {
    /// Every selected note.
    All,
    /// The first note (or chord) of each phrase.
    PhraseStarts,
    /// The last note (or chord) of each phrase.
    PhraseEnds,
}

/// A note's gestures.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct NoteGestures {
    /// Note id.
    pub id: String,
    /// `null` clears.
    pub gestures: Option<crate::model::NotePerformance>,
}

/// One per-note update for [`Command::UpdateNotes`]: the `id` of an
/// existing note plus only the fields to change (same ranges as
/// `add_notes`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct NoteUpdate {
    /// Id of the note to change (from `add_notes` → `note_ids` or
    /// `get_pattern` → `notes[].id`).
    pub id: String,
    /// New MIDI note number, 0–127.
    #[serde(default)]
    pub key: Option<u64>,
    /// New start offset in ticks, < the pattern's `length_ticks`.
    #[serde(default)]
    pub start: Option<u64>,
    /// New length in ticks, ≥ 1.
    #[serde(default)]
    pub len: Option<u64>,
    /// New velocity, 0–1.
    #[serde(default)]
    pub vel: Option<f64>,
    /// New pitch offset in semitones.
    #[serde(default)]
    pub detune: Option<f32>,
}

/// A tick range for [`Command::Show`]'s `range` arg: `[start, end)` on
/// the timeline (PPQ 960, 4/4: 1 bar = 3840); `end` must be > `start`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TickRange {
    /// First visible tick (inclusive), ≥ 0.
    pub start: u64,
    /// Tick after the last visible one (exclusive), > `start`.
    pub end: u64,
}

/// A range in seconds for `analyze_audio`'s `range` arg:
/// `[start_sec, end_sec)` into the analyzed material — the file for an
/// audio id, the clip's played region for a clip id. `end_sec` must be
/// > `start_sec`, both ≥ 0.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SecRange {
    /// Start in seconds (inclusive), ≥ 0.
    pub start_sec: f64,
    /// End in seconds (exclusive), > `start_sec`.
    pub end_sec: f64,
}

/// One per-partial gain edit for `sculpt_resynth`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PartialGainEdit {
    /// 0-based partial index in `model.partials` (`0..partials.len()`).
    pub index: usize,
    /// Linear gain multiplier (`0.0..=4.0`; `1.0` = original, `0.0` = muted).
    pub gain: f64,
}

/// A read of project state, run via [`Core::query`](crate::Core::query).
///
/// Queries never mutate the document and are never undoable.
/// Wire format: `{"query":"<snake_case name>","args":{...}}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "query", content = "args", rename_all = "snake_case")]
pub enum Query {
    /// Compact snapshot of the current state, auto-included in every
    /// agent turn (size-capped by default — safe to call often).
    ///
    /// Returns `{project:{name,tempo_bpm,key:{root,scale},schema_version,
    /// sections,tracks,patterns,slots,loop_region,metronome,audio},
    /// view:{view,target,range,selection}, can_undo, can_redo,
    /// project_path, open_tx_label, open_tx_owner, warnings}`.
    /// `open_tx_label`/`open_tx_owner` describe an open `begin_tx`
    /// group — the label and the kind of origin that opened it
    /// (`"user"`/`"agent"`, never a peer id) — or null when none is.
    /// `project.audio` lists
    /// imported files as `{id,name,hash,sample_rate,channels,frames,
    /// seconds}` — metadata only, never a source path. Chat is never
    /// included — read it with `get_chat`.
    ///
    /// `full`: default false caps the serialized result at ~8000
    /// characters for per-turn injection. When it would exceed that,
    /// each pattern's `performance` becomes `{on, performed}` (gesture
    /// count); if still over, its `notes` become `note_count`; then
    /// tracks and slots shrink to ids + names. `truncated`/`hint` flag
    /// it (read a pattern back with `get_pattern`).
    /// `full: true` returns everything except chat — the UI mirror
    /// passes it.
    ///
    /// Example: `{"query":"get_context","args":{}}`
    GetContext {
        /// `true` returns the uncapped context (still without chat);
        /// default false caps the result at ~8000 characters.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        full: Option<bool>,
    },

    /// Read one track and the slots it owns.
    ///
    /// `track`: id of an existing track (a `project.tracks[].id` from
    /// `get_context`; an unknown id errors and lists the valid ones).
    /// Returns `{"track":{...},"slots":[...]}` — the materialized track
    /// (instrument, clips, mute/solo included) plus every slot belonging
    /// to it. While previewing (`preview_moment`), answers from the
    /// previewed moment.
    ///
    /// Example: `{"query":"get_track","args":{"track":"t3f9k1"}}`
    GetTrack {
        /// Id of an existing track.
        track: String,
    },

    /// Read one pattern.
    ///
    /// `pattern`: id of an existing pattern (a key of
    /// `get_context` → `project.patterns`; an unknown id errors and lists
    /// the valid ones). Returns `{"pattern":{...}}` — the materialized
    /// pattern including `notes`, each `{id,key,start,len,vel,detune}`.
    /// While previewing (`preview_moment`), answers from the previewed
    /// moment.
    ///
    /// Example: `{"query":"get_pattern","args":{"pattern":"p3f9k1"}}`
    GetPattern {
        /// Id of an existing pattern.
        pattern: String,
    },

    /// Read one slot's stack of alternatives.
    ///
    /// Pass exactly one of `slot` / `clip` — both or neither errors.
    /// `slot`: id of an existing slot (a key of `get_context` →
    /// `project.slots`; an unknown id errors and lists the valid ones).
    /// `clip` resolves a pattern clip to its slot; an audio clip errors
    /// — audio clip alternatives are takes, read the clip's `takes` with
    /// `get_track` instead. Returns `{"slot_id","track","active",
    /// "keeper","clips","variants"}` — `clips` lists the ids of every
    /// clip playing this slot (linked clips share it, so a flip changes
    /// all of them), `variants` one entry per alternative
    /// `{"index","pattern_id","name","note_count","length","origin"}` in
    /// stack order, where `length` is the pattern's `length_ticks`.
    /// While previewing (`preview_moment`), answers from the previewed
    /// moment.
    ///
    /// Example: `{"query":"get_slot","args":{"slot":"sl3f9k1"}}`
    GetSlot {
        /// Id of an existing slot. Mutually exclusive with `clip`.
        #[serde(default)]
        slot: Option<String>,
        /// Id of a pattern clip whose slot to read. Mutually exclusive
        /// with `slot`.
        #[serde(default)]
        clip: Option<String>,
    },

    /// Read transport, loop/metronome, and audio-device state.
    ///
    /// Returns `{playing, playhead_ticks, pending_switch_ticks,
    /// previewing, loop_region, metronome, audio_device, audible,
    /// recording}`. `playing`/`playhead_ticks`, `audio_device` and
    /// `audible` are runtime state (never saved or synced);
    /// `audible` is false when the host has no real audio device open
    /// (silent output) — playback then makes no sound here, and the
    /// reply adds a `hint` pointing at `render_and_analyze`.
    /// `loop_region` (null or `{start,end}` in ticks) and `metronome`
    /// (`{enabled}`) are project fields. While previewing
    /// (`preview_moment`), `loop_region` and `metronome` answer from
    /// the previewed moment.
    ///
    /// `previewing`: the moment id whose snapshot the ENGINE was last
    /// sent, or null for the live project (a send made while a switch
    /// is pending sounds when that switch lands); without an engine,
    /// the core's own preview id (same as `get_context` →
    /// `previewing`). `pending_switch_ticks`: the timeline tick a
    /// queued quantized alternative switch (`set_active_alternative`
    /// with `quantize:"bar"|"beat"` while playing) lands on, or null
    /// when no switch is pending — a bar flip reads a multiple of 3840
    /// after the playhead (or on it), or the loop start's tick when the
    /// loop wraps first. It clears when the swap lands; `stop` and a
    /// playhead jump land it at once. The engine publishes it once per
    /// rendered block like `playhead_ticks`, so a read can lag one block.
    ///
    /// Reply: `{"playing":true,"playhead_ticks":2010,"pending_switch_ticks":3840,"previewing":null,"loop_region":null,"metronome":{"enabled":false},"audio_device":"default","audible":true,"recording":null}`
    ///
    /// Example: `{"query":"get_transport","args":{}}`
    GetTransport {},

    /// Read the live peak level of every mixer strip.
    ///
    /// Returns `{"floor_db": -96.0, "strips": [...]}` — one entry per
    /// strip in mixer order: every track in `get_context` →
    /// `project.tracks` order (`{"id": <track_id>, "kind": "track"}`),
    /// then every return in `project.returns` order (`kind: "return"`,
    /// `id` = the return id), then `{"id": "master", "kind": "master"}`.
    /// `peak_db` is `[L, R]`: the highest absolute sample value the
    /// strip produced since the last `get_meters` call (peak-since-
    /// last-read, post-fader — a strip you turned down reads lower),
    /// in dBFS; above 0 means it clipped during the window. Silence —
    /// and anything at/below the floor — reads `floor_db` (−96.0; JSON
    /// has no −inf). With no engine attached every strip reads the
    /// floor. Poll it while playing; each call resets the peaks.
    ///
    /// Example: `{"query":"get_meters","args":{}}`
    GetMeters {},

    /// List the audio devices the host reported, plus the audio
    /// settings.
    ///
    /// Returns `{"devices":[{"id","name","is_default"}...],"current",
    /// "inputs":[{"id","name","is_default"}...],"current_input",
    /// "sample_rate","buffer_size","latency_offset_ms","host"}` —
    /// `devices`/`inputs` are the host's output/input devices,
    /// `current`/`current_input` the selected ids (null = system
    /// default), `sample_rate`/`buffer_size` the configured engine
    /// rate (Hz) and block frames (`set_audio_config`),
    /// `latency_offset_ms` the input-latency compensation recordings
    /// apply (set by `set_latency_offset`/`run_latency_calibration`,
    /// 0.0 by default), and `host` the audio host's name ("WASAPI",
    /// "ALSA", …) or "none" without live audio. The host injects the
    /// device lists and host name; until it does the lists are empty,
    /// the currents null and `host` is "none".
    ///
    /// Example: `{"query":"list_audio_devices","args":{}}`
    ListAudioDevices {},

    /// List the local sample library folders.
    ///
    /// Returns `{"folders":[...]}` — the canonical absolute paths added
    /// with `add_library_folder`, in insertion order. Runtime data on
    /// this machine only: never saved in the project, never synced to
    /// peers.
    ///
    /// Example: `{"query":"list_library_folders","args":{}}`
    ListLibraryFolders {},

    /// List one directory inside a library folder, to browse it.
    ///
    /// `path`: a folder from `list_library_folders` or any directory
    /// under one (a `path` from an earlier `list_library_dir` entry);
    /// anything else errors and lists the library folders. Returns
    /// `{"path":"<canonical dir>","entries":[{"name","path","kind"}...]}`
    /// — `kind` is `"dir"`, `"file"` (.wav/.mp3), `"midi"` (.mid/.midi,
    /// read with `read_midi_file`) or `"soundfont"` (.sf2, play it with
    /// `set_soundfont`); subfolders come first, then files,
    /// each group sorted by name. Other files,
    /// hidden entries and unreadable entries are skipped. At most 2000
    /// entries; `"truncated":true` marks a longer listing (use
    /// `search_samples` to find files in a huge folder). A file `path`
    /// works with `preview_sample` and `import_audio` (then put the
    /// returned `audio_id` on a pad with `update_pad`). Local paths
    /// only: never saved in the project or synced.
    ///
    /// Example: `{"query":"list_library_dir","args":{"path":"/home/ada/samples/drums"}}`
    ListLibraryDir {
        /// A library folder or a directory under one.
        path: String,
    },

    /// Read a MIDI file (.mid/.midi) from a library folder as notes,
    /// without importing anything — to recreate, borrow from or study a
    /// song's parts with `create_pattern` + `add_notes`.
    ///
    /// `path`: a `"midi"` entry from `list_library_dir` (any .mid/.midi
    /// file under a library folder; other paths error and list the
    /// folders). Without `part` it returns an overview:
    /// `{"path","ppq":960,"source_ppq","tempo_bpm"|null,
    /// "time_signature":"4/4"|null,"length_ticks","pattern_length_ticks",
    /// "parts":[{"part","track","name"|null,"channel":1-16,"drums":bool,
    /// "program":0-127|null,"note_count","low","high"}]}` — one part per
    /// file track and channel. Call again with `part` (an index from
    /// that list) for that part's `"notes":[{"key","start","len","vel"}]`,
    /// already in project ticks (PPQ 960, 1 bar of 4/4 = 3840) from the
    /// file start with `vel` 0–1: pass them to `add_notes` as-is on a
    /// pattern of `pattern_length_ticks` (whole bars, at most 64; for a
    /// longer file subtract a bar offset and use several patterns).
    /// `drums:true` (channel 10) uses General MIDI drum keys — put it on
    /// a kit track. `program` is the General MIDI instrument (0 = piano)
    /// for picking a preset. Set `tempo_bpm` with `set_tempo` to match
    /// the file. At most 20000 notes per part (`"truncated":true` past
    /// that); files over 8 MiB and frame-timed (SMPTE) files error.
    /// Read-only.
    ///
    /// Example: `{"query":"read_midi_file","args":{"path":"/home/ada/samples/midi/song.mid","part":0}}`
    ReadMidiFile {
        /// Absolute path of a .mid/.midi file under a library folder.
        path: String,
        /// Which part's notes to return (`parts[].part` from the
        /// overview). Omit for the overview without notes.
        #[serde(default)]
        part: Option<u64>,
    },

    /// List the sounds (presets) inside a SoundFont.
    ///
    /// Reads only the preset table, never the samples. Pass `track` (a
    /// track playing a SoundFont) or `path` (a `.sf2` file on this
    /// machine, e.g. a `"soundfont"` entry from `list_library_dir`). Returns `{"name","presets":[{"bank","preset",
    /// "name","drums"}]}` sorted by bank then preset; `drums` is true for
    /// bank 128 (drum kits — play GM drum keys 35–81). Use the values
    /// with `set_soundfont`. Read-only.
    ///
    /// Example: `{"query":"list_soundfont_presets","args":{"track":"t3f9k1"}}`
    ListSoundfontPresets {
        /// Track id.
        #[serde(default)]
        track: Option<String>,
        /// .sf2 path.
        #[serde(default)]
        path: Option<String>,
    },

    /// Read the taste memory: the active profile plus every known
    /// profile.
    ///
    /// Returns `{"active": <profile>, "profiles":
    /// [{"id","name"}...]}`. `active` is the full profile —
    /// `{"id","name","stats","notes"}` where `stats` holds the learned
    /// aggregates (tempo histogram, swing `{n,mean}`, per-role
    /// `velocity` ranges, kept-vs-discarded `dice_*` strengths per
    /// focus, `mix_offsets_db` per role) — except
    /// `stats.sound_centroids`, which is summarized per role as
    /// `{"n": <vectors folded in>}` instead of the 512-float vectors.
    /// `profiles` lists every stored profile's `id` + `name` (pass an
    /// `id` to `set_active_taste`). `notes` is the free-text list
    /// `add_taste_note`/`remove_taste_note` edit. Taste memory lives
    /// in the app data dir, not the project — the same answer
    /// regardless of the open project.
    ///
    /// Example: `{"query":"get_taste","args":{}}`
    GetTaste {},

    /// Search the starter kit and every library folder for samples.
    ///
    /// `query`: in `"name"` mode, one or more words matched against
    /// sample name stems (`"deep kick"` finds `deep_kick_01.wav`); in
    /// `"vibe"`/`"both"` modes, a free-text sound description
    /// (`"dark kick drum"`) ranked by CLAP text↔audio cosine
    /// similarity over the library folders' embedding indexes. An
    /// empty query errors — pass a word. `mode`: `"name"` (default)
    /// matches on the file name; `"vibe"` returns vibe-ranked folder
    /// hits only; `"both"` is the name results first, then vibe hits
    /// not already listed (deduped by `path`), all cut to `limit`.
    /// `kind`: optional filter, one of
    /// `kick|snare|clap|hat|cymbal|tom|perc|other`, guessed from the
    /// name (`kick_808` → kick, `hat_open` → hat, `crash` → cymbal,
    /// `rim`/`shaker`/`perc_*` → perc) — applies to vibe hits too; an
    /// unknown kind errors and lists the valid ones. `limit`: max
    /// results, 1–200, default 50.
    ///
    /// The vibe modes are served by the host (the app or
    /// rdaw-headless), which owns the folder indexes and the CLAP text
    /// encoder; they need the local CLAP model — fetch it with
    /// `download_model {"name":"clap"}` and watch `ml_status` until the
    /// model and folder indexes are ready. A document-only core (or a
    /// missing model) answers an error naming that fix; use `"name"`
    /// meanwhile.
    ///
    /// Sources: the 12 bundled starter-kit samples plus `.wav`, `.aif`,
    /// `.aiff`, `.flac`, `.mp3` and `.ogg` files (any case) found
    /// recursively under each library folder. Best name match ranks
    /// first; ties go kit before folder, then shorter name, then
    /// alphabetical. Returns `{"results":[{"name","source":"kit"|
    /// "folder","kind","sample"?: "kit:<name>" (kit hits only),
    /// "path"?: <absolute path> (folder hits only),
    /// "score"?: <cosine −1…1> (vibe hits only)}],
    /// "total":<matches before limiting>}`; vibe/both replies add
    /// `"vibe_status"`: `"ready"` when every folder's index is built,
    /// `"indexing"` while any is still building (results cover what is
    /// ready so far), `"idle"` when there are no folders or no jobs
    /// yet.
    ///
    /// Example: `{"query":"search_samples","args":{"query":"kick","limit":10}}`
    SearchSamples {
        /// Words to match against sample names, or a sound
        /// description for vibe/both modes.
        query: String,
        /// `"name"` (default) | `"vibe"` | `"both"` — the vibe modes
        /// are host-served and need the local CLAP model
        /// (`download_model {"name":"clap"}`).
        #[serde(default)]
        mode: Option<String>,
        /// Optional drum-kind filter:
        /// kick|snare|clap|hat|cymbal|tom|perc|other.
        #[serde(default)]
        kind: Option<String>,
        /// Max results, 1–200; default 50.
        #[serde(default)]
        limit: Option<u64>,
    },

    /// Spell the notes of a scale — use it to pick notes that are in
    /// key instead of guessing.
    ///
    /// `root`: note root like `set_key` (`"A"`, `"F#"`, `"Bb"`;
    /// default = the project key's root). `scale`: a scale id like
    /// `set_key` (`"major"`, `"minor"`, `dorian`, `phrygian`, `lydian`,
    /// `mixolydian`, `locrian`, `harmonic_minor`, `melodic_minor`,
    /// `major_pentatonic`, `minor_pentatonic`, `blues`, `chromatic`;
    /// default = the project key's scale). `low`/`high`: MIDI note
    /// bounds, 0–127, defaults 36 and 84, `low` ≤ `high`, and the span
    /// `high - low` must be ≤ 48. Returns
    /// `{"root","scale","notes":[{"key","name"}...],"keys":[...]}`
    /// ascending, with `name` like `"C4"` (C4 = MIDI 60) spelled in the
    /// key's accidentals — a flat key names flats (C minor → `Eb`,
    /// `Ab`, `Bb`), a sharp key names sharps (E major → `F#`, `C#`).
    /// `keys` is the same MIDI list as a plain array — map it into
    /// `add_notes` `notes[].key` directly.
    ///
    /// Example: `{"query":"scale_notes","args":{"low":48,"high":72}}`
    ScaleNotes {
        /// Note root, like `set_key`; default = project key root.
        #[serde(default)]
        root: Option<String>,
        /// Scale id, like `set_key`; default = project key scale.
        #[serde(default)]
        scale: Option<String>,
        /// Lowest MIDI note to return, 0–127; default 36.
        #[serde(default)]
        low: Option<u64>,
        /// Highest MIDI note to return, 0–127; default 84. `high - low`
        /// must be ≤ 48.
        #[serde(default)]
        high: Option<u64>,
    },

    /// Spell a chord's notes — pass exactly one of `chord` or `degree`.
    ///
    /// `chord`: a chord symbol = root (A–G, optional `#`/`b`,
    /// case-insensitive) + quality. Valid qualities: `""` (major — so
    /// `"Bb"` is Bb major), `m`, `dim`, `aug`, `sus2`, `sus4`, `6`,
    /// `m6`, `7`, `maj7`, `m7`, `dim7`, `m7b5`, `9`, `add9`
    /// (`"Am7"`, `"F#dim"`, `"Cadd9"`). `degree`: scale degree 1–7 —
    /// builds the diatonic triad on that degree of the project key
    /// (degree 5 of C minor = G minor); `seventh: true` adds the
    /// diatonic 7th (degree 2 + seventh in C major = Dm7). `degree`
    /// needs a 7-note project scale — pentatonic/blues/chromatic keys
    /// error. `seventh` without `degree` errors. `octave`: places the
    /// chord root at MIDI `12*(octave+1)+pc`, −1 to 9, default 3 (so
    /// Am7 at 3 = A3 C4 E4 G4); an error names the valid octave when
    /// the chord would exceed MIDI 127. Returns
    /// `{"chord","root_key","notes":[{"key","name"}...],"keys":[...]}` —
    /// `chord` is the canonical symbol with the root kept as spelled
    /// (`"Bb"` stays `"Bb"`), `root_key` the chord root's MIDI key.
    /// Note names follow the root/key's accidentals — `Cm7` names
    /// `Eb`/`Bb`, a degree chord in an Eb key spells `Eb`/`Bb` — and
    /// `keys` is the same MIDI list as a plain array for `add_notes`.
    ///
    /// Example: `{"query":"chord_notes","args":{"chord":"Am7","octave":3}}`
    ChordNotes {
        /// Chord symbol, e.g. `"Am7"`, `"F#dim"`, `"Bb"`. Mutually
        /// exclusive with `degree`.
        #[serde(default)]
        chord: Option<String>,
        /// Scale degree 1–7 of the project key; builds the diatonic
        /// triad. Mutually exclusive with `chord`.
        #[serde(default)]
        degree: Option<u64>,
        /// `true` adds the diatonic 7th; only valid with `degree`.
        #[serde(default)]
        seventh: Option<bool>,
        /// Octave the chord root sits in, −1 to 9; default 3.
        #[serde(default)]
        octave: Option<i64>,
    },

    /// The undo/redo stacks as labels — what `undo` would revert and
    /// what `redo` would re-apply.
    ///
    /// `limit`: max entries per stack, 1–200, default 20. Returns
    /// `{"can_undo","can_redo","undo":[{"label"}...],"redo":[{"label"}...]}`,
    /// each newest first — `undo[0]` is what the next `undo` reverts.
    /// A label is the `begin_tx` label for a grouped step, otherwise the
    /// command's own history message (e.g. `"Set key: A minor"`).
    /// Only this peer's changes appear (multiplayer undo is
    /// local-scoped).
    ///
    /// Example: `{"query":"undo_history","args":{"limit":20}}`
    UndoHistory {
        /// Max labels per stack, 1–200; default 20.
        #[serde(default)]
        limit: Option<u32>,
    },

    /// Read the project's agent chat, oldest first.
    ///
    /// `limit`: max messages returned, 1–1000, default 200 — the most
    /// recent `limit` messages in chronological order. Returns
    /// `{"messages":[{"id","role":"user"|"assistant","text","chips",
    /// "origin","timestamp"}...]}`. `origin` is the commit origin that
    /// wrote the message (`"user:<peer>"` or `"agent:<peer>"`);
    /// `timestamp` is unix seconds.
    ///
    /// Example: `{"query":"get_chat","args":{"limit":50}}`
    GetChat {
        /// Max messages, 1–1000; default 200.
        #[serde(default)]
        limit: Option<u32>,
    },

    /// List the instruments and presets `add_track` can load.
    ///
    /// Returns `{"instruments":[{kind,presets:[{id,name,pads?}]}]}` —
    /// one entry per instrument kind, each preset carrying its display
    /// name (kit presets also report their pad count). Pass a preset
    /// `id` as `add_track`'s `instrument_preset` arg. Presets today:
    /// `"starter_kit"` (kind `"kit"`, 12 pads on GM keys),
    /// `"synth_basic"`, `"808"`, `"osmium"`, `"osmium_bass"` and
    /// `"osmium_pad"` (kind `"synth"`), `"sampler_melodic"`
    /// (kind `"sampler_melodic"`), every General MIDI melodic program
    /// (kind `"gm"`, ids `"gm_000"` … `"gm_127"` plus the official GM
    /// name and 0-based `program`), and `"gm_percussion_standard"`
    /// (kind `"gm_percussion"`, with the standard MIDI key → drum-name
    /// map in `keys`). GM ids are stable musical identities independent
    /// of the sound implementation that renders them.
    ///
    /// Example: `{"query":"list_instruments_and_presets","args":{}}`
    ListInstrumentsAndPresets {},

    /// Describe the parameters a track's instrument exposes — the
    /// valid field names, value kinds, ranges and defaults, so you
    /// never guess.
    ///
    /// `track`: id of an existing track (a `project.tracks[].id` from
    /// `get_context`; an unknown id errors and lists the valid ones).
    /// `pad`: optional id of a pad on that track — kit tracks only;
    /// passing it for a synth or melodic-sampler track errors (omit
    /// `pad`). An unknown pad on a kit errors and lists the kit's pads.
    /// Returns `{"params":[{name,kind,min?,max?,default,unit?,values?}...]}`:
    /// on a kit, one entry per `update_pad` field (`key`, `sample`,
    /// `gain_db`, `pan`, `pitch`, `start`, `end`, `attack_ms`,
    /// `decay_ms`, `sustain`, `release_ms`, `choke`, `mode`); on a
    /// synth, the current model's registry view: Basic lists the
    /// original 18 controls (`wave`, `gain_db`, `cutoff_hz`,
    /// `resonance`, `filter_env_oct`, `amp_*`, `filt_*`,
    /// `pitch_env_*`, `drive`, `mono`, `glide_ms`); DVN-1 Osmium
    /// additionally lists its `os_*` oscillator, noise, LFO,
    /// modulation-matrix and stereo-spread controls; on a melodic
    /// sampler, `sample` and `root`.
    ///
    /// Example: `{"query":"list_param_descriptors","args":{"track":"t3f9k1"}}`
    ListParamDescriptors {
        /// Id of an existing track.
        track: String,
        /// Optional pad id on that track's kit; validated when given.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pad: Option<String>,
    },

    /// Describe every effect kind `add_effect` can insert — the valid
    /// `kind` values and each kind's params (ids, ranges, defaults,
    /// units), so you never guess a `set_effect_param` call.
    ///
    /// Returns `{"kinds":[{"kind":"eq","name":"EQ","params":[{name,
    /// kind,min,max,default,unit?}...]}...]}` — one entry per kind
    /// (`"eq"`, `"reverb"`, `"delay"`, `"compressor"`, `"limiter"`);
    /// the same `{name,kind,min,max,default,unit?}` param shape
    /// `list_param_descriptors` returns. Pass `kind` to
    /// `add_effect`, a param `name` to `set_effect_param`.
    ///
    /// Example: `{"query":"list_effect_kinds","args":{}}`
    ListEffectKinds {},

    /// Dry-run compile Pandora DSP source code without modifying the project.
    ///
    /// Returns `{"ok":true,"name","hash","params":[...],"compile_us","bytecode_ops","state_bytes"}`
    /// on success, or `{"ok":false,"error":{"line","col","message","hint"}}` on
    /// syntax/validation errors. Use this to validate or iterate on DSP code before
    /// applying it with `set_pandora_code`.
    ///
    /// Example: `{"query":"compile_pandora","args":{"source":"fn process(in_l, in_r) { out_l = tanh(in_l * 2.0); out_r = tanh(in_r * 2.0); }"}}`
    CompilePandora {
        /// Pandora DSP source code to compile.
        source: String,
    },

    /// Inspect a Pandora effect slot's active DSP program, declared parameters,
    /// current values, and live runtime telemetry (CPU %, block duration, ops/sample,
    /// peak output dB, clipped/non-finite counts, and fault status).
    ///
    /// Example: `{"query":"get_pandora_status","args":{"track":"t1","effect":"e1"}}`
    GetPandoraStatus {
        /// A track id, a return-bus id, or `"master"`.
        track: String,
        /// Id of a Pandora effect slot on that strip.
        effect: String,
    },

    /// List all reusable Pandora DSP programs (built-in starters and user-saved
    /// programs) available to load via `load_pandora_program`.
    ///
    /// Example: `{"query":"list_pandora_programs","args":{}}`
    ListPandoraPrograms {},

    /// List the VST3 plugins installed on this machine.
    ///
    /// Returns `{"plugins":[{"uid","name","vendor","instrument"}],
    /// "scanning":bool,"scanned":n,"total":n,"failed":["<name>"]}`.
    /// Pass a `uid` to `add_plugin_effect` (`instrument:false`) or
    /// `set_plugin_instrument` (`instrument:true`). Empty until
    /// `scan_plugins` ran once on this machine.
    ///
    /// Example: `{"query":"list_plugins","args":{}}`
    ListPlugins {},

    /// Describe one plugin in the project and its params.
    ///
    /// `id`: an effect id, or a track id for a plugin instrument.
    /// `filter`: only params whose name contains this text. `ids`: only
    /// these exact param ids. `offset`: skip this many matches (paging).
    /// Returns `{"id","name","status":"ready"|"missing"|"blocked"|"failed",
    /// "message","has_window":bool,"params":[{"id","name","value",
    /// "display","default"}],"total_params":n,"offset":n,
    /// "next_offset":n|null}` — at most 64 params per call; pass
    /// `next_offset` as `offset` for the next page. `missing`: not installed here.
    /// `blocked`: came from a peer, the user must allow it.
    ///
    /// Example: `{"query":"get_plugin","args":{"id":"e4k2n9","filter":"cutoff"}}`
    GetPlugin {
        /// Effect id, or track id for an instrument.
        id: String,
        /// Only params whose name contains this text.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filter: Option<String>,
        /// Only these exact param ids (as `get_plugin` lists them).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ids: Option<Vec<String>>,
        /// Skip this many matching params; default 0.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offset: Option<u32>,
    },

    /// Waveform peaks of an imported audio file — what a waveform view
    /// draws.
    ///
    /// `audio`: id of an imported file (a key of `get_context` →
    /// `project.audio`; an unknown id errors and lists the valid ones).
    /// `buckets`: how many `[min, max]` pairs to return, 1–4096 — the
    /// file's whole mono-mixdown waveform is sliced into that many
    /// equal buckets, values in −1..=1. An audio id whose blob has not
    /// synced to this machine yet errors `audio_not_synced` — retry
    /// once sync finishes. Repeat calls are cheap: each blob is decoded
    /// once into a cached peak table. Returns `{"audio", "buckets",
    /// "peaks":[[min,max]...]}` with exactly `buckets` entries.
    ///
    /// Example: `{"query":"audio_peaks","args":{"audio":"a3f9k1","buckets":512}}`
    AudioPeaks {
        /// Id of an imported audio file (a `project.audio` key).
        audio: String,
        /// Number of `[min, max]` buckets, 1–4096.
        buckets: u32,
    },

    /// Analyze imported audio or an audio clip — this is how you
    /// "hear" what a file or clip sounds like without playing it.
    ///
    /// `source`: an audio id (a key of `get_context` →
    /// `project.audio`) or an audio clip id (a `type:"audio_clip"`
    /// clip). A clip analyzes its PLAYED region of the active take —
    /// `src_offset_sec` .. + the clip's length in seconds at the
    /// project tempo, with the clip's `gain_db` applied. An unknown
    /// source errors and lists the valid audio ids and audio clip ids;
    /// a pattern clip id errors saying so. `range`: optional
    /// `{start_sec, end_sec}` in seconds into the analyzed material (0
    /// = the start of the file, or the start of the clip's played
    /// region); `end_sec` past the material's end clamps, a
    /// `start_sec` at or past it errors naming the duration.
    ///
    /// `features`: which measurements to return — `"peak_db"`,
    /// `"rms_db"`, `"lufs"`, `"silences"`, `"onsets"`, `"bpm"`,
    /// `"bands"`, `"pitch"`, `"key"`, `"duration"`; an unknown name
    /// errors and lists them all. Omit or pass `[]` for the default
    /// set `["peak_db","rms_db","lufs","duration"]`. Optional
    /// detector tunables: `threshold_db` — silence threshold in dBFS,
    /// −120..0, default −50; `min_silence_ms` — shortest reported
    /// silence in ms, 1–600000, default 200; `sensitivity` — onset
    /// detection 0..1, default 0.5 (higher catches fainter hits).
    ///
    /// Returns `{"source","sample_rate", <features>}`. Levels are
    /// dBFS/LUFS rounded to 0.1, times seconds to 0.001, `bpm` to 0.1.
    /// `"bands"` is `{center_hz:[10],db:[10]}` (octave bands);
    /// `"pitch"` is `{hz,note,midi,cents,confidence}` (note like
    /// `"A4"`); `"key"` is `{root,scale,confidence}`; `"silences"` is
    /// `[start,end]` second pairs, `"onsets"` is `[t]` seconds —
    /// capped at 200/500 entries with a `"*_truncated":true` flag when
    /// clipped. A measurement with no answer (silence, noise, too
    /// short) is `null`, never NaN.
    ///
    /// Example: `{"query":"analyze_audio","args":{"source":"a3f9k1","features":["peak_db","silences","onsets","pitch"]}}`
    AnalyzeAudio {
        /// Audio id or audio clip id to analyze.
        source: String,
        /// Optional `{start_sec, end_sec}` slice in seconds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range: Option<SecRange>,
        /// Feature names; empty/omitted =
        /// `["peak_db","rms_db","lufs","duration"]`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        features: Option<Vec<String>>,
        /// Silence threshold in dBFS, −120..0; default −50.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        threshold_db: Option<f64>,
        /// Shortest reported silence in ms, 1–600000; default 200.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_silence_ms: Option<f64>,
        /// Onset sensitivity 0..1; default 0.5.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sensitivity: Option<f64>,
    },

    /// Offline-render the project (or a subset of tracks) and analyze
    /// what it sounds like — the same engine code path as playback, so
    /// the result is exactly what you would hear. Nothing is touched:
    /// not the live engine, not the transport, not the document, not
    /// undo history.
    ///
    /// `range`: optional `{start, end}` in ticks (PPQ 960, 4/4: 1 bar
    /// = 3840, one 16th step = 240), `end` > `start`; default `0` ..
    /// the end of the last clip in the project (a project with no
    /// clips errors — add one with `add_pattern_clip` or
    /// `add_audio_clip`). The rendered span is capped at 600 s (10
    /// min); a longer one errors asking for a narrower range.
    /// `tracks`: optional list of track ids — only those play, their
    /// doc mute/solo overridden for this render only (never written);
    /// omit it to render the mix as the project is set. An empty list
    /// and an unknown id both error (the latter lists the valid track
    /// ids).
    ///
    /// `features`, `threshold_db`, `min_silence_ms`, `sensitivity`:
    /// exactly like `analyze_audio`. Returns
    /// `{"range","tracks","sample_rate", <features>}` with the same
    /// compact JSON shape — a silent render reads `null` levels.
    ///
    /// `per_track`: optional bool, default false. When true every
    /// track in the render set (the `tracks` arg, else all tracks) is
    /// additionally rendered alone and the reply gains
    /// `"per_track":[{"track","name","lufs","peak_db"}, ...]` sorted
    /// loudest first by `lufs` (silent tracks last, `null` levels) —
    /// "which track is loud?" is one call. The mix-level keys are
    /// unchanged. Per-track call: `{"query":"render_and_analyze","args":{"per_track":true}}`.
    ///
    /// `moment`: optional `id` from `list_history` (a live-branch,
    /// non-hidden moment, like `preview_moment`) — renders the
    /// project exactly as it was at that moment without previewing or
    /// restoring it. `branch`: optional branch id or name from
    /// `list_branches` — renders that branch's project without
    /// switching to it. Passing both `moment` and `branch` is an
    /// error — drop one; passing neither renders the project as it is
    /// today (the live project, or the active `preview_moment`
    /// snapshot). Everything else — `range`, `tracks`, `per_track`,
    /// the reply shape — applies to the chosen project.
    ///
    /// `compare_to`: optional track id of a reference — e.g. the
    /// original recording you are recreating, muted. It renders alone
    /// over the same range (its mute overridden for this render only)
    /// and is left out of the main render, and the reply gains
    /// `"compare":{"summary", "hits":{"reference","rendered","matched",
    /// "recall","precision","mean_offset_ms","max_abs_offset_ms",
    /// "missed_sec","extra_sec"}, "lufs":{"rendered","reference",
    /// "diff"}, "bands":{"center_hz","diff_db"}, "key":{"rendered",
    /// "reference"}}` — hits are onsets matched within 50 ms (a
    /// positive offset means the render is late; `missed_sec`/
    /// `extra_sec` list up to 20 unmatched hit times, seconds from the
    /// range start), `diff`s are rendered minus reference in dB. This
    /// is how you check a recreation against its source without
    /// listening. It cannot be one of `tracks`.
    ///
    /// Example: `{"query":"render_and_analyze","args":{"features":["onsets","peak_db","lufs"]}}`
    RenderAndAnalyze {
        /// Optional `{start, end}` tick range; default 0 .. last clip
        /// end.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range: Option<TickRange>,
        /// Track ids to render; default all.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tracks: Option<Vec<String>>,
        /// Feature names; empty/omitted =
        /// `["peak_db","rms_db","lufs","duration"]`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        features: Option<Vec<String>>,
        /// Silence threshold in dBFS, −120..0; default −50.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        threshold_db: Option<f64>,
        /// Shortest reported silence in ms, 1–600000; default 200.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_silence_ms: Option<f64>,
        /// Onset sensitivity 0..1; default 0.5.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sensitivity: Option<f64>,
        /// Also report `lufs`/`peak_db` per track, ranked loudest
        /// first; default false.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        per_track: Option<bool>,
        /// Render the project at this `list_history` moment instead
        /// of the live one. Cannot be combined with `branch`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        moment: Option<String>,
        /// Render this `list_branches` id or name instead of the live
        /// branch. Cannot be combined with `moment`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
        /// Track id of a reference to compare the render against
        /// (hits, loudness, bands, key).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        compare_to: Option<String>,
    },

    /// Perceptually calibrated hearing audit of the rendered mix and stems
    /// (recommended for every model).
    ///
    /// Renders `range` offline in one stem-tapped pass, then evaluates:
    /// - **Microtiming & flams:** Gammatone P-center vs. grid + swing, flams, `masked_in_mix`.
    /// - **Loudness & pumping:** stereo LUFS, LRA, true peak, ISO 532-2 sones/phons, 1.5–12 Hz pumping.
    /// - **Masking & tonal balance:** partial-loudness masking vs. stems/returns (`culprits`), mud (150–500 Hz), harshness (2–6 kHz).
    /// - **Tuning & beating:** per-note cents vs. 12-TET + cross-track unison/octave beating.
    /// - **Stereo & artifacts:** L/R correlation, width, balance, low-end (<150 Hz) mono loss, clipping, DC, clicks.
    /// - **Edit diff (`compare_moment` / `compare_branch`):** loudness-matched ERB & residual diff, per-track deltas, and collateral regressions.
    ///
    /// Every metric pairs physical units with `audibility_ratio`, `d_prime`,
    /// and `tier` (`"imperceptible"`, `"borderline"`, `"clear"`, `"obvious"`).
    /// Reports what is audible; never dictates taste. Read-only.
    /// Pass a `range` of the bars you changed: a whole song takes ~20 s.
    ///
    /// `range`: optional `{start, end}` ticks (PPQ 960); default 0..last clip.
    /// `tracks`: optional track ids; omit for all audible tracks.
    /// `moment` / `branch`: optional target history moment or branch (not both).
    /// `compare_moment` / `compare_branch`: optional baseline to diff against (not both).
    /// `include_hits`: per-hit/note records (cap 200) and worst examples; default false.
    ///
    /// Example: `{"query":"hear","args":{}}`
    Hear {
        /// Tick range; default whole song.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range: Option<TickRange>,
        /// Track ids; default all audible.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tracks: Option<Vec<String>>,
        /// History moment id (mutually exclusive with `branch`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        moment: Option<String>,
        /// Branch id or name (mutually exclusive with `moment`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
        /// Baseline moment id to diff against (mutually exclusive with `compare_branch`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        compare_moment: Option<String>,
        /// Baseline branch id or name to diff against (mutually exclusive with `compare_moment`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        compare_branch: Option<String>,
        /// Include per-hit records (up to 200 per voice).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        include_hits: Option<bool>,
    },

    /// Render a short stereo WAV snippet for audio-capable models (optional;
    /// prefer `hear` for calibrated JND measurements on every model).
    ///
    /// Offline read-only render (max 30 s, 16-bit PCM WAV, default 24 kHz).
    /// Returns `{"mime":"audio/wav","wav_base64","sample_rate","channels",
    /// "bits_per_sample","duration_sec","bytes","range","tempo_bpm","tracks",
    /// "caption"}` — over MCP the WAV arrives as audio content.
    ///
    /// `range`: optional `{start, end}` ticks (PPQ 960); default 0..last clip (max 30 s).
    /// `tracks`: optional track ids; omit for the whole mix.
    /// `moment` / `branch`: optional history moment or branch (not both).
    /// `sample_rate`: optional `16000`, `24000` (default), or `48000` Hz.
    ///
    /// Example: `{"query":"listen","args":{"range":{"start":0,"end":7680}}}`
    Listen {
        /// Tick range; default whole song (max 30 s).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range: Option<TickRange>,
        /// Track ids; default whole mix.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tracks: Option<Vec<String>>,
        /// History moment id (mutually exclusive with `branch`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        moment: Option<String>,
        /// Branch id or name (mutually exclusive with `moment`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
        /// WAV sample rate: `16000`, `24000` (default), or `48000` Hz.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sample_rate: Option<u32>,
    },

    /// Render a labeled mel spectrogram to PNG — this is how you SEE
    /// what audio or the project sounds like: brightness = loudness,
    /// the y axis is frequency in Hz (log/mel, labeled at
    /// 50/100/200/500/1k/2k/5k/10k) and the x axis is bar numbers for
    /// clip/track/mix sources or seconds for a raw audio id.
    ///
    /// `source`: omit or pass `"mix"` to render the whole mix; a track
    /// id renders just that track (its doc mute/solo overridden for
    /// this render only — never written); an audio id (a key of
    /// `get_context` → `project.audio`) decodes the file itself; an
    /// audio clip id decodes its played region of the active take
    /// with `gain_db` applied, like `analyze_audio`. An unknown id
    /// errors listing the valid audio ids, audio clip ids and track
    /// ids; a pattern clip id errors saying so (it holds no audio —
    /// pass its track id or `"mix"`).
    ///
    /// `range`: optional `{start, end}` in ticks (PPQ 960, 4/4: 1 bar
    /// = 3840), `end` > `start` — the timeline span for clip, track
    /// and mix sources; a clip's default is its own span. `sec_range`:
    /// optional `{start_sec, end_sec}` seconds into a raw audio id's
    /// material — the only source it applies to; `end_sec` past the
    /// file's end clamps, a `start_sec` at or past it errors naming
    /// the duration. `range` with an audio id, or `sec_range` with a
    /// clip/track/mix, errors naming the right arg.
    ///
    /// `width`/`height`: image size in pixels, default 1024×512,
    /// clamped to 64–1024 / 64–512.
    ///
    /// Track and mix sources are offline renders: they need a host
    /// with the engine (the app or `rdaw-headless`) and answer
    /// `engine_required` on a document-only core. Returns
    /// `{"mime":"image/png","png_base64","width","height","x_axis":
    /// "seconds"|"bars","source","y_ticks_hz":[...],"caption"}` — over
    /// MCP the PNG arrives as image content.
    ///
    /// Example: `{"query":"view_spectrogram","args":{"source":"mix","range":{"start":0,"end":7680}}}`
    ViewSpectrogram {
        /// Audio id, audio clip id or track id; omit or pass `"mix"`
        /// for the whole mix.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
        /// Optional `{start, end}` timeline tick range for clip,
        /// track and mix sources (a clip defaults to its own span).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range: Option<TickRange>,
        /// Optional `{start_sec, end_sec}` seconds into a raw audio
        /// id's material — the only source it applies to.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sec_range: Option<SecRange>,
        /// Image width in pixels; default 1024, clamped 64–1024.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<u32>,
        /// Image height in pixels; default 512, clamped 64–512.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<u32>,
    },

    /// ML status: ONNX runtime, model downloads, and per-folder
    /// indexing progress. Always instant — never waits on a download
    /// or index job.
    ///
    /// Returns `{"runtime_available","models","indexing"}`:
    /// - `runtime_available`: whether the ONNX runtime loaded on this
    ///   machine (`false` → run `scripts/fetch-models.sh`; ML features
    ///   stay off, everything else works).
    /// - `models`: one entry per manifest model —
    ///   `{"name","ready","downloading","bytes_done","bytes_total",
    ///   "error"?}`. `ready` means every file is on disk and verified;
    ///   `downloading` plus the byte counters track a `download_model`
    ///   fetch; `error` carries the last failure.
    /// - `indexing`: one entry per library folder —
    ///   `{"folder","state","done","total","failed","error"?}` where
    ///   `state` is `"idle"` (waiting for the CLAP model),
    ///   `"indexing"`, `"ready"`, `"error"` or `"cancelled"`, and
    ///   `done`/`total`/`failed` count audio files.
    ///
    /// Served by the host (the app or `rdaw-headless`) — a
    /// document-only core answers `engine_required`.
    ///
    /// Example: `{"query":"ml_status","args":{}}`
    MlStatus {},

    /// Status of a background job the host runs — a `split_stems`
    /// stem split (`"stems-<n>"`) or a `record_bars` take
    /// (`"capture-<n>"`, armed by `hum_to_notes`/`beatbox_to_pattern`).
    ///
    /// `job_id`: the id the background command returned (an unknown
    /// id errors naming the valid ones). Always instant — never waits
    /// on the job. Returns
    /// `{"job_id","kind","state","progress","error"?,"result"?}`
    /// plus, for a capture job, `bars_done`/`bars_total` (whole bars
    /// captured so far) and, while running, `input_peak_db` (loudest
    /// input since the last poll, -96 = silence; near -96 means the mic
    /// hears nothing):
    /// - `kind`: `"split_stems"`, `"hum_to_notes"` or
    ///   `"beatbox_to_pattern"`.
    /// - `state`: `"running"`, `"done"`, `"cancelled"` or `"error"`.
    /// - `progress`: 0–1 while running.
    /// - `error`: why it failed, when `state` is `"error"`.
    /// - `result`: when `state` is `"done"` — for `split_stems`,
    ///   `{"tracks":[{"stem","track_id","audio_id","clip_id"}]}`; for
    ///   a capture job, `{"pattern_id"}` (`beatbox_to_pattern` adds
    ///   `"hits"`/`"labeler"`).
    ///
    /// Poll it until `state` is not `"running"` — a stem split takes
    /// about 3 s per 8 s of audio on CPU; a `record_bars` take takes
    /// its bars at the project tempo. A finished take lands (or
    /// fails) on the next `job_status` poll or command — keep polling
    /// to learn the outcome. Served by the host (the app or
    /// `rdaw-headless`) — a document-only core answers
    /// `engine_required`.
    ///
    /// Example: `{"query":"job_status","args":{"job_id":"capture-1"}}`
    JobStatus {
        /// Job id returned by a background command such as
        /// `split_stems` or a `record_bars` call.
        job_id: String,
    },

    /// Who is in the multiplayer session right now, plus each peer's
    /// live presence and what the remote peers just edited.
    ///
    /// Returns `{"peers":[{"peer":"<node id>","name":"<display
    /// name>"|null,"doc_peer":<u64>|null,"connected":true|false,
    /// "presence":{view,target,selection,playing,agent_busy,name,
    /// doc_peer}|null}],"recent_edits":[{"seq":<u64>,"peer":"<node
    /// id>"|null,"doc_peer":<u64>,"agent":bool,"entities":["<entity
    /// id>",…]}],"display_name":"<your display name>"|null,
    /// "hosting":bool,"joined":bool,"following":"<peer id>"|null}` —
    /// `hosting:true` after `create_invite`, `joined:true` after
    /// `join`; both false means this node is offline (no session).
    /// `following` is the `follow_peer` target. `display_name` is YOUR
    /// `set_display_name` value (null when unset — reported whether or
    /// not a session is live); each peer row's `name` is that peer's
    /// own `set_display_name` value as carried by its presence (null
    /// when unset or not yet seen).
    ///
    /// `presence` is ephemeral (never in the document): the peer's
    /// focused `show` view + target, its selected entity ids, whether
    /// it is playing, whether an agent `begin_tx` group is open, its
    /// display name, and its `doc_peer` — the peer's Loro doc peer id
    /// as decimal text (also the row's `doc_peer` string; null until
    /// the peer's presence carries it). A peer listed with
    /// `connected:false` is still finishing its join handshake, OR is
    /// a peer with no direct link whose presence the host relayed
    /// (peers link only the host — the star topology — but still see
    /// every other peer this way; such a peer shows
    /// `connected:false` with `presence` set). Peer entries are iroh
    /// node ids — the sync channel; the human label is the `name`
    /// field.
    ///
    /// `recent_edits` is the last ≤32 remote-edit bursts, oldest
    /// first: `seq` grows monotonically within the session, `peer` is
    /// the node whose presence `doc_peer` matches (null when no row
    /// claims it), `doc_peer` the authoring Loro peer id as decimal
    /// text (a string — u64 ids overflow JSON numbers), `agent`
    /// whether the commits carried an `agent:` origin ("Sam's agent"
    /// vs "Sam"), and `entities` the entity ids the burst created,
    /// edited or moved (deduped, ≤64). Attribute a row to a person by
    /// matching `doc_peer` to a peer row's `doc_peer`. Cleared on
    /// new/open/join/leave. Served by the host (the app or
    /// `rdaw-headless`) — a document-only core answers
    /// `engine_required`.
    ///
    /// Example: `{"query":"list_peers","args":{}}`
    ListPeers {},

    /// Read the MCP streamable-HTTP server state — what Settings shows.
    ///
    /// Returns `{"enabled":bool,"url":"http://127.0.0.1:<port>/mcp"|
    /// null,"token":"<64 hex>"|null}` — `url`/`token` are null while
    /// the server is off (the default; `set_mcp_server` turns it on).
    /// Served by the host (the app or `rdaw-headless`) — a
    /// document-only core answers `engine_required`.
    ///
    /// Example: `{"query":"get_mcp_server","args":{}}`
    GetMcpServer {},

    /// The full help for one tool: every rule, the return shape and
    /// its example. MCP tool lists carry only a short summary.
    ///
    /// `name`: a tool name (an unknown one errors and lists them all).
    /// Returns `{"name","kind":"command"|"query","description"}`.
    ///
    /// Example: `{"query":"describe_tool","args":{"name":"get_plugin"}}`
    DescribeTool {
        /// The tool to describe, e.g. `"add_notes"`.
        name: String,
    },
}

impl Query {
    /// The query's snake_case wire name (`"query"` tag value).
    pub fn name(&self) -> &'static str {
        match self {
            Query::GetContext { .. } => "get_context",
            Query::GetTrack { .. } => "get_track",
            Query::GetPattern { .. } => "get_pattern",
            Query::GetSlot { .. } => "get_slot",
            Query::GetTransport {} => "get_transport",
            Query::GetMeters {} => "get_meters",
            Query::ListAudioDevices {} => "list_audio_devices",
            Query::ListLibraryFolders {} => "list_library_folders",
            Query::ListLibraryDir { .. } => "list_library_dir",
            Query::ReadMidiFile { .. } => "read_midi_file",
            Query::ListSoundfontPresets { .. } => "list_soundfont_presets",
            Query::GetTaste {} => "get_taste",
            Query::SearchSamples { .. } => "search_samples",
            Query::ScaleNotes { .. } => "scale_notes",
            Query::ChordNotes { .. } => "chord_notes",
            Query::UndoHistory { .. } => "undo_history",
            Query::GetChat { .. } => "get_chat",
            Query::ListInstrumentsAndPresets {} => "list_instruments_and_presets",
            Query::ListParamDescriptors { .. } => "list_param_descriptors",
            Query::ListEffectKinds {} => "list_effect_kinds",
            Query::CompilePandora { .. } => "compile_pandora",
            Query::GetPandoraStatus { .. } => "get_pandora_status",
            Query::ListPandoraPrograms {} => "list_pandora_programs",
            Query::ListPlugins {} => "list_plugins",
            Query::GetPlugin { .. } => "get_plugin",
            Query::AudioPeaks { .. } => "audio_peaks",
            Query::AnalyzeAudio { .. } => "analyze_audio",
            Query::RenderAndAnalyze { .. } => "render_and_analyze",
            Query::Hear { .. } => "hear",
            Query::Listen { .. } => "listen",
            Query::ViewSpectrogram { .. } => "view_spectrogram",
            Query::MlStatus {} => "ml_status",
            Query::JobStatus { .. } => "job_status",
            Query::ListPeers {} => "list_peers",
            Query::GetMcpServer {} => "get_mcp_server",
            Query::DescribeTool { .. } => "describe_tool",
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn command_json_wire_format() {
        // Adjacently tagged: {"cmd":<name>,"args":{...}}.
        let cmd: Command =
            serde_json::from_str(r#"{"cmd":"set_tempo","args":{"bpm":120}}"#).unwrap();
        assert_eq!(cmd, Command::SetTempo { bpm: 120.0 });

        // Field-less commands still require (and produce) "args":{}.
        let cmd: Command = serde_json::from_str(r#"{"cmd":"undo","args":{}}"#).unwrap();
        assert_eq!(cmd, Command::Undo {});
        assert_eq!(
            serde_json::to_value(&Command::Undo {}).unwrap(),
            json!({"cmd": "undo", "args": {}}),
        );
        assert_eq!(
            serde_json::to_value(&Command::SetTempo { bpm: 120.0 }).unwrap(),
            json!({"cmd": "set_tempo", "args": {"bpm": 120.0}}),
        );

        // Optional fields default when omitted.
        let cmd: Command = serde_json::from_str(r#"{"cmd":"save_project","args":{}}"#).unwrap();
        assert_eq!(cmd, Command::SaveProject { path: None });
        let cmd: Command = serde_json::from_str(r#"{"cmd":"list_history","args":{}}"#).unwrap();
        assert_eq!(cmd, Command::ListHistory { limit: None });

        // Queries use the same shape with a "query" tag.
        let q: Query = serde_json::from_str(r#"{"query":"get_context","args":{}}"#).unwrap();
        assert_eq!(q, Query::GetContext { full: None });
        assert_eq!(
            serde_json::to_value(&Query::GetContext { full: None }).unwrap(),
            json!({"query": "get_context", "args": {}}),
        );

        // Names match the wire tags.
        for (cmd, name) in [
            (Command::SetTempo { bpm: 1.0 }, "set_tempo"),
            (
                Command::SetKey {
                    root: String::new(),
                    scale: String::new(),
                },
                "set_key",
            ),
            (
                Command::RenameProject {
                    name: String::new(),
                },
                "rename_project",
            ),
            (Command::Undo {}, "undo"),
            (Command::Redo {}, "redo"),
            (
                Command::BeginTx {
                    label: String::new(),
                },
                "begin_tx",
            ),
            (Command::EndTx {}, "end_tx"),
            (Command::NewProject {}, "new_project"),
            (Command::SaveProject { path: None }, "save_project"),
            (
                Command::OpenProject {
                    path: String::new(),
                },
                "open_project",
            ),
            (Command::ListHistory { limit: None }, "list_history"),
            (Command::PreviewMoment { moment: None }, "preview_moment"),
            (
                Command::RestoreMoment {
                    moment: String::new(),
                },
                "restore_moment",
            ),
            (
                Command::CreateBranch {
                    name: String::new(),
                    from_moment: None,
                },
                "create_branch",
            ),
            (
                Command::SwitchBranch {
                    branch: String::new(),
                },
                "switch_branch",
            ),
            (Command::ListBranches {}, "list_branches"),
            (
                Command::MergeBranch {
                    from: String::new(),
                    into: None,
                },
                "merge_branch",
            ),
            (
                Command::AddTrack {
                    kind: String::new(),
                    instrument_preset: None,
                    name: None,
                    index: None,
                },
                "add_track",
            ),
            (
                Command::RemoveTrack {
                    track: String::new(),
                },
                "remove_track",
            ),
            (
                Command::RenameTrack {
                    track: String::new(),
                    name: String::new(),
                },
                "rename_track",
            ),
            (
                Command::SetTrackColor {
                    track: String::new(),
                    color: 0,
                },
                "set_track_color",
            ),
            (
                Command::SetTrackRole {
                    track: String::new(),
                    role: String::new(),
                },
                "set_track_role",
            ),
            (
                Command::MoveTrack {
                    track: String::new(),
                    index: 0,
                },
                "move_track",
            ),
            (
                Command::SetTrackMute {
                    track: String::new(),
                    mute: false,
                },
                "set_track_mute",
            ),
            (
                Command::SetTrackSolo {
                    track: String::new(),
                    solo: false,
                },
                "set_track_solo",
            ),
            (
                Command::SetTrackArm {
                    track: String::new(),
                    arm: false,
                },
                "set_track_arm",
            ),
            (
                Command::SetTrackMonitor {
                    track: String::new(),
                    monitor: false,
                },
                "set_track_monitor",
            ),
            (
                Command::CreatePattern {
                    track: String::new(),
                    name: None,
                    length_ticks: None,
                },
                "create_pattern",
            ),
            (
                Command::AddNotes {
                    pattern: String::new(),
                    notes: vec![],
                },
                "add_notes",
            ),
            (
                Command::RemoveNotes {
                    pattern: String::new(),
                    note_ids: vec![],
                },
                "remove_notes",
            ),
            (
                Command::UpdateNotes {
                    pattern: String::new(),
                    updates: vec![],
                },
                "update_notes",
            ),
            (
                Command::SetPerformance {
                    pattern: String::new(),
                    notes: vec![],
                    on: None,
                    phrase: None,
                },
                "set_performance",
            ),
            (
                Command::AddPatternClip {
                    track: String::new(),
                    slot: None,
                    pattern: None,
                    start: 0,
                    len: None,
                },
                "add_pattern_clip",
            ),
            (
                Command::AddAudioClip {
                    track: String::new(),
                    audio: String::new(),
                    start: 0,
                    len: None,
                },
                "add_audio_clip",
            ),
            (
                Command::MoveClips {
                    clips: vec![],
                    delta: 0,
                    track: None,
                },
                "move_clips",
            ),
            (
                Command::TrimClip {
                    clip: String::new(),
                    start: None,
                    len: None,
                },
                "trim_clip",
            ),
            (
                Command::SplitClip {
                    clip: String::new(),
                    at: 0,
                },
                "split_clip",
            ),
            (
                Command::DuplicateClips {
                    clips: vec![],
                    delta: None,
                    track: None,
                },
                "duplicate_clips",
            ),
            (
                Command::DuplicateRange {
                    start: 0,
                    end: 0,
                    to: 0,
                    tracks: None,
                },
                "duplicate_range",
            ),
            (Command::DeleteClips { clips: vec![] }, "delete_clips"),
            (
                Command::SetClipMuted {
                    clips: vec![],
                    muted: false,
                },
                "set_clip_muted",
            ),
            (
                Command::SetClipGain {
                    clip: String::new(),
                    gain_db: 0.0,
                },
                "set_clip_gain",
            ),
            (
                Command::SetClipFades {
                    clip: String::new(),
                    fade_in: None,
                    fade_out: None,
                    curve: None,
                },
                "set_clip_fades",
            ),
            (
                Command::NormalizeClips {
                    ids: vec![],
                    target_db: None,
                },
                "normalize_clips",
            ),
            (
                Command::StripSilence {
                    ids: vec![],
                    threshold_db: None,
                    min_silence_ms: None,
                    pad_ms: None,
                    fade_ms: None,
                },
                "strip_silence",
            ),
            (
                Command::DeleteRange {
                    start: 0,
                    end: 0,
                    tracks: None,
                },
                "delete_range",
            ),
            (
                Command::MakeSlotUnique {
                    clip: String::new(),
                },
                "make_slot_unique",
            ),
            (
                Command::AddAlternative {
                    slot: String::new(),
                    from: None,
                    pattern_id: None,
                },
                "add_alternative",
            ),
            (
                Command::SetActiveAlternative {
                    slot: None,
                    clip: None,
                    index: 0,
                    quantize: None,
                },
                "set_active_alternative",
            ),
            (
                Command::Dice {
                    slot: String::new(),
                    clip: None,
                    strength: 0.0,
                    seed: None,
                    focus: None,
                    use_taste: None,
                    variation: None,
                },
                "dice",
            ),
            (
                Command::SetKeeper {
                    slot: String::new(),
                    index: None,
                },
                "set_keeper",
            ),
            (
                Command::CleanStack {
                    slot: String::new(),
                },
                "clean_stack",
            ),
            (
                Command::RemoveAlternative {
                    slot: String::new(),
                    index: 0,
                },
                "remove_alternative",
            ),
            (
                Command::SetActiveTake {
                    clip: String::new(),
                    take: 0,
                },
                "set_active_take",
            ),
            (
                Command::AddSection {
                    name: String::new(),
                    start: 0,
                    end: 0,
                },
                "add_section",
            ),
            (
                Command::UpdateSection {
                    section: String::new(),
                    name: None,
                    start: None,
                    end: None,
                },
                "update_section",
            ),
            (
                Command::RemoveSection {
                    section: String::new(),
                },
                "remove_section",
            ),
            (
                Command::SetEnergyPoints { points: vec![] },
                "set_energy_points",
            ),
            (
                Command::FillFromCurve {
                    seed: None,
                    name: None,
                },
                "fill_from_curve",
            ),
            (
                Command::SetTrackVolume {
                    track: String::new(),
                    volume_db: 0.0,
                },
                "set_track_volume",
            ),
            (
                Command::SetTrackPan {
                    track: String::new(),
                    pan: 0.0,
                },
                "set_track_pan",
            ),
            (
                Command::SetSend {
                    track: String::new(),
                    return_id: String::new(),
                    level_db: None,
                },
                "set_send",
            ),
            (
                Command::AddReturn {
                    name: String::new(),
                },
                "add_return",
            ),
            (
                Command::RemoveReturn {
                    return_id: String::new(),
                },
                "remove_return",
            ),
            (Command::Play {}, "play"),
            (Command::Stop {}, "stop"),
            (Command::StartRecording {}, "start_recording"),
            (Command::StopRecording {}, "stop_recording"),
            (Command::SetPlayhead { ticks: 0 }, "set_playhead"),
            (
                Command::SetLoop {
                    start: None,
                    end: None,
                    clear: None,
                },
                "set_loop",
            ),
            (Command::SetMetronome { enabled: false }, "set_metronome"),
            (Command::SetAudioDevice { id: None }, "set_audio_device"),
            (Command::SetInputDevice { id: None }, "set_input_device"),
            (
                Command::SetAudioConfig {
                    sample_rate: None,
                    buffer_size: None,
                },
                "set_audio_config",
            ),
            (Command::SetLatencyOffset { ms: 0.0 }, "set_latency_offset"),
            (Command::RunLatencyCalibration {}, "run_latency_calibration"),
            (
                Command::SetDisplayName {
                    name: String::new(),
                },
                "set_display_name",
            ),
            (
                Command::SetMcpServer {
                    enabled: true,
                    port: None,
                },
                "set_mcp_server",
            ),
            (
                Command::ImportAudio {
                    path: String::new(),
                },
                "import_audio",
            ),
            (
                Command::ReplaceAudio {
                    audio: String::new(),
                    path: String::new(),
                },
                "replace_audio",
            ),
            (
                Command::AddLibraryFolder {
                    path: String::new(),
                },
                "add_library_folder",
            ),
            (
                Command::RemoveLibraryFolder {
                    path: String::new(),
                },
                "remove_library_folder",
            ),
            (
                Command::AddTasteNote {
                    text: String::new(),
                },
                "add_taste_note",
            ),
            (
                Command::EditTasteNote {
                    index: 0,
                    text: String::new(),
                },
                "edit_taste_note",
            ),
            (Command::RemoveTasteNote { index: 0 }, "remove_taste_note"),
            (
                Command::SetActiveTaste {
                    profile_id: String::new(),
                },
                "set_active_taste",
            ),
            (
                Command::ExportTaste {
                    path: String::new(),
                },
                "export_taste",
            ),
            (
                Command::ImportTaste {
                    path: String::new(),
                },
                "import_taste",
            ),
            (
                Command::DownloadModel {
                    name: String::new(),
                },
                "download_model",
            ),
            (
                Command::SplitStems {
                    audio: String::new(),
                    stems: None,
                    range: None,
                },
                "split_stems",
            ),
            (
                Command::ResynthesizeNote {
                    audio: String::new(),
                    range: None,
                },
                "resynthesize_note",
            ),
            (
                Command::ResynthInstrument {
                    audio: String::new(),
                    range: None,
                    track: None,
                    name: None,
                },
                "resynth_instrument",
            ),
            (
                Command::SculptResynth {
                    track: String::new(),
                    partial_gains: None,
                    brightness: None,
                    decay_stretch: None,
                    freeze_sec: None,
                    unfreeze: None,
                    morph_amount: None,
                    attack_ms: None,
                },
                "sculpt_resynth",
            ),
            (
                Command::SetResynthMorphTarget {
                    track: String::new(),
                    audio: String::new(),
                    range: None,
                    amount: None,
                },
                "set_resynth_morph_target",
            ),
            (
                Command::MatchSynth {
                    track: String::new(),
                    target: String::new(),
                    range: None,
                    max_renders: None,
                    seed: None,
                },
                "match_synth",
            ),
            (
                Command::CancelJob {
                    job_id: String::new(),
                },
                "cancel_job",
            ),
            (
                Command::HumToNotes {
                    track: String::new(),
                    audio: None,
                    record_bars: None,
                    key_snap: None,
                },
                "hum_to_notes",
            ),
            (
                Command::TranscribeAudio {
                    track: String::new(),
                    source: String::new(),
                    range: None,
                    quantize: None,
                    min_key: None,
                    max_key: None,
                    key_snap: None,
                },
                "transcribe_audio",
            ),
            (
                Command::BeatboxToPattern {
                    track: String::new(),
                    audio: None,
                    record_bars: None,
                },
                "beatbox_to_pattern",
            ),
            (
                Command::PreviewSample {
                    sample: None,
                    path: None,
                    gain_db: None,
                },
                "preview_sample",
            ),
            (
                Command::AuditionNote {
                    track: String::new(),
                    key: 0,
                    velocity: None,
                },
                "audition_note",
            ),
            (
                Command::PreviewParam {
                    target: PreviewParamTarget::TrackVolume {
                        track: String::new(),
                    },
                    value: 0.0,
                },
                "preview_param",
            ),
            (
                Command::AddChatMessage {
                    role: String::new(),
                    text: String::new(),
                    chips: None,
                },
                "add_chat_message",
            ),
            (Command::ClearChat {}, "clear_chat"),
            (
                Command::Show {
                    view: String::new(),
                    target: None,
                    range: None,
                },
                "show",
            ),
            (Command::Select { entities: vec![] }, "select"),
        ] {
            assert_eq!(cmd.name(), name);
            assert_eq!(
                serde_json::to_value(&cmd).unwrap()["cmd"],
                json!(name),
                "{name}"
            );
        }

        // Undoability flags.
        assert!(Command::SetTempo { bpm: 1.0 }.undoable());
        assert!(Command::SetKey {
            root: String::new(),
            scale: String::new()
        }
        .undoable());
        assert!(Command::RenameProject {
            name: String::new()
        }
        .undoable());
        assert!(Command::AddTrack {
            kind: String::new(),
            instrument_preset: None,
            name: None,
            index: None,
        }
        .undoable());
        for cmd in [
            Command::RemoveTrack {
                track: String::new(),
            },
            Command::RenameTrack {
                track: String::new(),
                name: String::new(),
            },
            Command::SetTrackColor {
                track: String::new(),
                color: 0,
            },
            Command::SetTrackRole {
                track: String::new(),
                role: String::new(),
            },
            Command::MoveTrack {
                track: String::new(),
                index: 0,
            },
            Command::SetTrackMute {
                track: String::new(),
                mute: false,
            },
            Command::SetTrackSolo {
                track: String::new(),
                solo: false,
            },
            Command::SetTrackArm {
                track: String::new(),
                arm: false,
            },
            Command::SetTrackMonitor {
                track: String::new(),
                monitor: false,
            },
            Command::SetActiveTake {
                clip: String::new(),
                take: 0,
            },
        ] {
            assert!(cmd.undoable(), "{}", cmd.name());
        }
        assert!(Command::CreatePattern {
            track: String::new(),
            name: None,
            length_ticks: None,
        }
        .undoable());
        for cmd in [
            Command::AddNotes {
                pattern: String::new(),
                notes: vec![],
            },
            Command::RemoveNotes {
                pattern: String::new(),
                note_ids: vec![],
            },
            Command::UpdateNotes {
                pattern: String::new(),
                updates: vec![],
            },
            Command::SetPerformance {
                pattern: String::new(),
                notes: vec![],
                on: None,
                phrase: None,
            },
            Command::AddPatternClip {
                track: String::new(),
                slot: None,
                pattern: None,
                start: 0,
                len: None,
            },
            Command::AddAudioClip {
                track: String::new(),
                audio: String::new(),
                start: 0,
                len: None,
            },
            Command::MoveClips {
                clips: vec![],
                delta: 0,
                track: None,
            },
            Command::TrimClip {
                clip: String::new(),
                start: None,
                len: None,
            },
            Command::SplitClip {
                clip: String::new(),
                at: 0,
            },
            Command::DuplicateClips {
                clips: vec![],
                delta: None,
                track: None,
            },
            Command::DuplicateRange {
                start: 0,
                end: 0,
                to: 0,
                tracks: None,
            },
            Command::DeleteClips { clips: vec![] },
            Command::SetClipMuted {
                clips: vec![],
                muted: false,
            },
            Command::SetClipGain {
                clip: String::new(),
                gain_db: 0.0,
            },
            Command::SetClipFades {
                clip: String::new(),
                fade_in: None,
                fade_out: None,
                curve: None,
            },
            Command::NormalizeClips {
                ids: vec![],
                target_db: None,
            },
            Command::StripSilence {
                ids: vec![],
                threshold_db: None,
                min_silence_ms: None,
                pad_ms: None,
                fade_ms: None,
            },
            Command::DeleteRange {
                start: 0,
                end: 0,
                tracks: None,
            },
            Command::MakeSlotUnique {
                clip: String::new(),
            },
            Command::AddAlternative {
                slot: String::new(),
                from: None,
                pattern_id: None,
            },
            Command::SetActiveAlternative {
                slot: None,
                clip: None,
                index: 0,
                quantize: None,
            },
            Command::Dice {
                slot: String::new(),
                clip: None,
                strength: 0.0,
                seed: None,
                focus: None,
                use_taste: None,
                variation: None,
            },
            Command::SetKeeper {
                slot: String::new(),
                index: None,
            },
            Command::CleanStack {
                slot: String::new(),
            },
            Command::RemoveAlternative {
                slot: String::new(),
                index: 0,
            },
            Command::AddSection {
                name: String::new(),
                start: 0,
                end: 0,
            },
            Command::UpdateSection {
                section: String::new(),
                name: None,
                start: None,
                end: None,
            },
            Command::RemoveSection {
                section: String::new(),
            },
            Command::SetEnergyPoints { points: vec![] },
            Command::ImportAudio {
                path: String::new(),
            },
            Command::ReplaceAudio {
                audio: String::new(),
                path: String::new(),
            },
            Command::RestoreMoment {
                moment: String::new(),
            },
        ] {
            assert!(cmd.undoable(), "{}", cmd.name());
        }
        for cmd in [
            Command::Undo {},
            Command::Redo {},
            Command::BeginTx {
                label: String::new(),
            },
            Command::EndTx {},
            Command::NewProject {},
            Command::SaveProject { path: None },
            Command::OpenProject {
                path: String::new(),
            },
            Command::ListHistory { limit: None },
            Command::PreviewMoment { moment: None },
            Command::CreateBranch {
                name: String::new(),
                from_moment: None,
            },
            Command::SwitchBranch {
                branch: String::new(),
            },
            Command::ListBranches {},
            Command::MergeBranch {
                from: String::new(),
                into: None,
            },
            Command::FillFromCurve {
                seed: None,
                name: None,
            },
            Command::Play {},
            Command::Stop {},
            Command::StartRecording {},
            Command::StopRecording {},
            Command::SetPlayhead { ticks: 0 },
            Command::SetLoop {
                start: None,
                end: None,
                clear: None,
            },
            Command::SetMetronome { enabled: true },
            Command::SetAudioDevice { id: None },
            Command::SetInputDevice { id: None },
            Command::SetAudioConfig {
                sample_rate: None,
                buffer_size: None,
            },
            Command::SetLatencyOffset { ms: 0.0 },
            Command::RunLatencyCalibration {},
            Command::SetDisplayName {
                name: String::new(),
            },
            Command::SetMcpServer {
                enabled: true,
                port: None,
            },
            Command::AddLibraryFolder {
                path: String::new(),
            },
            Command::RemoveLibraryFolder {
                path: String::new(),
            },
            Command::AddTasteNote {
                text: String::new(),
            },
            Command::EditTasteNote {
                index: 0,
                text: String::new(),
            },
            Command::RemoveTasteNote { index: 0 },
            Command::SetActiveTaste {
                profile_id: String::new(),
            },
            Command::ExportTaste {
                path: String::new(),
            },
            Command::ImportTaste {
                path: String::new(),
            },
            Command::DownloadModel {
                name: String::new(),
            },
            Command::SplitStems {
                audio: String::new(),
                stems: None,
                range: None,
            },
            Command::CancelJob {
                job_id: String::new(),
            },
            Command::HumToNotes {
                track: String::new(),
                audio: None,
                record_bars: None,
                key_snap: None,
            },
            Command::TranscribeAudio {
                track: String::new(),
                source: String::new(),
                range: None,
                quantize: None,
                min_key: None,
                max_key: None,
                key_snap: None,
            },
            Command::BeatboxToPattern {
                track: String::new(),
                audio: None,
                record_bars: None,
            },
            Command::PreviewSample {
                sample: None,
                path: None,
                gain_db: None,
            },
            Command::AuditionNote {
                track: String::new(),
                key: 0,
                velocity: None,
            },
            Command::PreviewParam {
                target: PreviewParamTarget::TrackVolume {
                    track: String::new(),
                },
                value: 0.0,
            },
            Command::AddChatMessage {
                role: String::new(),
                text: String::new(),
                chips: None,
            },
            Command::ClearChat {},
            Command::Show {
                view: String::new(),
                target: None,
                range: None,
            },
            Command::Select { entities: vec![] },
            Command::CreateInvite {},
            Command::RevokeInvites {},
            Command::Join {
                ticket: String::new(),
            },
            Command::Leave {},
            Command::FollowPeer { peer: None },
        ] {
            assert!(!cmd.undoable(), "{}", cmd.name());
        }
    }

    /// C-99: `set_instrument_param`'s `value` is `serde_json::Value`
    /// on the wire — any JSON parses, and a wrong type (e.g. a bool)
    /// still gets the command's helpful param error — but the schema
    /// the LLM sees must allow exactly `number` and `string`, not "any".
    #[test]
    fn set_instrument_param_value_schema_is_number_or_string() {
        let schema = serde_json::to_value(schemars::schema_for!(Command)).unwrap();
        let variant = schema["oneOf"]
            .as_array()
            .expect("Command oneOf")
            .iter()
            .find(|v| v["properties"]["cmd"]["const"] == json!("set_instrument_param"))
            .expect("set_instrument_param variant");
        let value = &variant["properties"]["args"]["properties"]["value"];
        assert_eq!(
            value["type"],
            json!(["number", "string"]),
            "value schema: {value}"
        );
    }
}
