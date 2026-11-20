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
use serde::{Deserialize, Serialize};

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
    /// Example: `{"cmd":"begin_tx","args":{"label":"Agent: make a beat"}}`
    BeginTx {
        /// Label for the grouped undo step, non-empty after trimming.
        label: String,
    },

    /// End the transaction opened by `begin_tx`.
    ///
    /// Errors if no transaction is open — call `begin_tx` first.
    ///
    /// Example: `{"cmd":"end_tx","args":{}}`
    EndTx {},

    /// Discard the current project and start a fresh one (Untitled, 90 BPM).
    ///
    /// NOT undoable. Clears the saved project path and the undo history.
    /// Cannot run while a transaction is open.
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

    /// Add a track to the project.
    ///
    /// `kind`: only `"instrument"` is valid today (audio tracks arrive in a
    /// later milestone). `instrument_preset`: which instrument the track
    /// loads; only `"starter_kit"` exists now (a 12-pad drum kit on GM keys:
    /// kick, 808 kick, snare, clap, rim, closed/open hat, shaker, tom, two
    /// percs, crash). Defaults to `"starter_kit"`. `name`: display name,
    /// 1–100 characters; defaults to `"Drums"` (then `"Drums 2"`, …).
    /// `index`: insertion position in the track list, 0 = first; defaults
    /// to appending at the end and is clamped to the end if larger.
    /// Returns `{"track_id":"<id>"}`. Undoable.
    ///
    /// Example: `{"cmd":"add_track","args":{"kind":"instrument"}}`
    AddTrack {
        /// Track kind. Only `"instrument"` is valid.
        kind: String,
        /// Instrument preset id. Only `"starter_kit"` exists; default.
        #[serde(default)]
        instrument_preset: Option<String>,
        /// Display name, 1–100 characters after trimming. Defaults to
        /// `"Drums"`, then `"Drums 2"`, `"Drums 3"`, … when taken.
        #[serde(default)]
        name: Option<String>,
        /// Insertion index into the track list. Default: end.
        /// Values beyond the track count are clamped to the end.
        #[serde(default)]
        index: Option<u32>,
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
}

impl Command {
    /// The command's snake_case wire name (`"cmd"` tag value).
    pub fn name(&self) -> &'static str {
        match self {
            Command::SetTempo { .. } => "set_tempo",
            Command::RenameProject { .. } => "rename_project",
            Command::Undo {} => "undo",
            Command::Redo {} => "redo",
            Command::BeginTx { .. } => "begin_tx",
            Command::EndTx { .. } => "end_tx",
            Command::NewProject {} => "new_project",
            Command::SaveProject { .. } => "save_project",
            Command::OpenProject { .. } => "open_project",
            Command::ListHistory { .. } => "list_history",
            Command::AddTrack { .. } => "add_track",
            Command::CreatePattern { .. } => "create_pattern",
        }
    }

    /// Whether the command mutates project state in a way `undo` reverts.
    ///
    /// False for undo/redo themselves, transaction framing, project
    /// lifecycle, and read-only commands.
    pub fn undoable(&self) -> bool {
        matches!(
            self,
            Command::SetTempo { .. }
                | Command::RenameProject { .. }
                | Command::AddTrack { .. }
                | Command::CreatePattern { .. }
        )
    }
}

/// A read of project state, run via [`Core::query`](crate::Core::query).
///
/// Queries never mutate the document and are never undoable.
/// Wire format: `{"query":"<snake_case name>","args":{...}}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "query", content = "args", rename_all = "snake_case")]
pub enum Query {
    /// Compact snapshot of the current state, auto-included in every agent
    /// turn (~small; safe to call often).
    ///
    /// Returns `{project:{name,tempo_bpm,schema_version,tracks,patterns,
    /// slots,loop_region,metronome}, can_undo, can_redo, project_path,
    /// open_tx_label, warnings}`.
    ///
    /// Example: `{"query":"get_context","args":{}}`
    GetContext {},
}

impl Query {
    /// The query's snake_case wire name (`"query"` tag value).
    pub fn name(&self) -> &'static str {
        match self {
            Query::GetContext {} => "get_context",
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
        assert_eq!(q, Query::GetContext {});
        assert_eq!(
            serde_json::to_value(&Query::GetContext {}).unwrap(),
            json!({"query": "get_context", "args": {}}),
        );

        // Names match the wire tags.
        for (cmd, name) in [
            (Command::SetTempo { bpm: 1.0 }, "set_tempo"),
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
                Command::CreatePattern {
                    track: String::new(),
                    name: None,
                    length_ticks: None,
                },
                "create_pattern",
            ),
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
        assert!(Command::CreatePattern {
            track: String::new(),
            name: None,
            length_ticks: None,
        }
        .undoable());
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
        ] {
            assert!(!cmd.undoable(), "{}", cmd.name());
        }
    }
}
