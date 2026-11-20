//! [`Core`]: owns the [`ProjectDoc`] and dispatches [`Command`]/[`Query`].
//!
//! `Core` is the single entry point the UI, the websocket server, and the
//! MCP tools call. It validates every command against the materialized
//! model *before* writing (a failed command writes nothing), tags every
//! commit with an [`Origin`] and a human label, manages Loro undo/redo with
//! `begin_tx`/`end_tx` grouping, and saves/loads projects as a directory
//! containing `project.loro`.
//!
//! Error contract: every [`CoreError`] message tells an LLM what was wrong
//! and the valid options or an example call.

use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use loro::{CommitOptions, LoroList, LoroMap, LoroValue, UndoManager};
use serde::Serialize;
use serde_json::{json, Value};

use crate::command::{Command, Query};
use crate::doc::{
    insert_forcing_op, DocError, Materialized, Origin, ProjectDoc, K_PATTERNS, K_SLOTS, K_TRACKS,
};
use crate::model::{
    Project, DEFAULT_PATTERN_LEN, NAME_MAX_CHARS, PATTERN_LEN_MAX, PATTERN_LEN_MIN,
    PATTERN_LEN_STEP, TEMPO_MAX, TEMPO_MIN, TRACK_COLOR_COUNT,
};

/// File name of the Loro snapshot inside a project directory.
const PROJECT_FILE: &str = "project.loro";

/// Maximum entries `list_history` will return in one call.
const HISTORY_MAX_LIMIT: u32 = 1000;
/// Default `list_history` limit.
const HISTORY_DEFAULT_LIMIT: u32 = 50;

/// Successful result of [`Core::dispatch`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DispatchOk {
    /// Command-specific payload, e.g. `{"undone":true}` or `{"path":"..."}`.
    pub value: Value,
    /// Whether the materialized project may differ from before the call
    /// (UI mirror should re-read it). False for reads, save, and tx framing.
    pub changed: bool,
}

/// A dispatch/query failure. `message` always explains what was wrong and
/// the valid options so an LLM can fix the call without guessing.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CoreError {
    /// Stable machine-readable code, e.g. `"invalid_args"`, `"tx_open"`,
    /// `"no_tx"`, `"no_project_path"`, `"io"`, `"invalid_snapshot"`, `"loro"`.
    pub code: String,
    /// Human/LLM-readable explanation + how to fix the call.
    pub message: String,
}

impl CoreError {
    /// Builds an error with a stable `code` and an LLM-facing `message`.
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CoreError {}

impl From<DocError> for CoreError {
    fn from(e: DocError) -> Self {
        CoreError::new("loro", format!("document error: {e}"))
    }
}

fn invalid_args(message: impl Into<String>) -> CoreError {
    CoreError::new("invalid_args", message)
}

/// The command/query processor: one [`ProjectDoc`], one [`UndoManager`]
/// bound to the local peer, the on-disk project directory, and the open
/// transaction label (if any).
#[derive(Debug)]
pub struct Core {
    doc: ProjectDoc,
    undo: UndoManager,
    project_dir: Option<PathBuf>,
    open_tx: Option<String>,
    /// Monotone counter feeding [`Core::next_id`]; combined with the doc's
    /// peer id it makes every generated entity id unique across peers.
    id_counter: u64,
}

impl Default for Core {
    fn default() -> Self {
        Self::new()
    }
}

impl Core {
    /// A fresh `Core` holding a new default project (Untitled, 90 BPM).
    pub fn new() -> Self {
        Self::wrap(ProjectDoc::new(), None)
    }

    /// Replaces the whole document + undo manager (new/open project).
    fn wrap(doc: ProjectDoc, project_dir: Option<PathBuf>) -> Self {
        let mut undo = UndoManager::new(doc.raw_doc());
        // One command = one undo step; grouping happens only via begin_tx.
        undo.set_merge_interval(0);
        Core {
            doc,
            undo,
            project_dir,
            open_tx: None,
            id_counter: 0,
        }
    }

    /// A short unique entity id: base36(peer)-base36(counter). Unique
    /// across peers because the peer id is in it; unique within this doc
    /// because the counter is monotone.
    fn next_id(&mut self) -> String {
        self.id_counter += 1;
        format!("{}-{}", base36(self.doc.peer_id()), base36(self.id_counter))
    }

    /// The materialized typed project (always valid; clamps/warns inside).
    pub fn project(&self) -> Project {
        self.doc.materialize().project
    }

    /// The directory this project was last saved to / opened from.
    pub fn project_dir(&self) -> Option<&Path> {
        self.project_dir.as_deref()
    }

    /// This document's Loro peer ID (each fork/peer has its own).
    pub fn peer_id(&self) -> u64 {
        self.doc.peer_id()
    }

    /// The oplog version vector as opaque sync bytes — "what this core
    /// already knows". Peers pass this to [`Core::export_updates`] to fetch
    /// exactly the ops they are missing.
    pub fn version(&self) -> Vec<u8> {
        self.doc.version()
    }

    /// Exports the ops `since` does not cover. `since` is a peer's encoded
    /// version vector from [`Core::version`]; an empty slice exports the
    /// whole history. `Err` tells the caller to pass bytes from
    /// `version()`, nothing is partially produced.
    pub fn export_updates(&self, since: &[u8]) -> Result<Vec<u8>, CoreError> {
        self.doc
            .export_updates(since)
            .map_err(|e| CoreError::new("invalid_version", format!("cannot export updates: {e}")))
    }

    /// Merges remote ops into this project. `bytes` must come from a peer's
    /// [`Core::export_updates`] (or be a `project.loro` snapshot).
    ///
    /// Returns `true` when the document gained new ops. Garbage bytes return
    /// `Err` and change nothing — Loro validates the whole blob before
    /// applying and rolls back on failure. The *content* stays untrusted:
    /// [`Core::project`] always materializes a clamped, valid project and
    /// `get_context` reports any schema violations as `warnings`.
    pub fn import_remote(&mut self, bytes: &[u8]) -> Result<bool, CoreError> {
        let before = self.doc.version();
        self.doc.import_updates(bytes).map_err(|e| {
            CoreError::new("invalid_updates", format!("cannot merge remote ops: {e}"))
        })?;
        Ok(self.doc.version() != before)
    }

    /// Branches this project: identical content and history under a NEW Loro
    /// peer id, a fresh undo stack, and no remembered save path. Merge the
    /// fork back later with [`Core::export_updates`] + [`Core::import_remote`].
    pub fn fork(&self) -> Core {
        Core::wrap(self.doc.fork(), None)
    }

    /// Runs a read-only [`Query`]. Never mutates the document.
    pub fn query(&self, q: Query) -> Result<Value, CoreError> {
        match q {
            Query::GetContext {} => Ok(self.context()),
        }
    }

    /// Validates and applies a [`Command`] with the given `origin`.
    ///
    /// A failed command writes nothing to the document.
    pub fn dispatch(&mut self, cmd: Command, origin: Origin) -> Result<DispatchOk, CoreError> {
        match cmd {
            Command::SetTempo { bpm } => self.set_tempo(bpm, &origin),
            Command::RenameProject { name } => self.rename_project(&name, &origin),
            Command::Undo {} => self.undo_step(&origin, UndoOrRedo::Undo),
            Command::Redo {} => self.undo_step(&origin, UndoOrRedo::Redo),
            Command::BeginTx { label } => self.begin_tx(&label),
            Command::EndTx {} => self.end_tx(),
            Command::NewProject {} => self.new_project(),
            Command::SaveProject { path } => self.save_project(path.as_deref()),
            Command::OpenProject { path } => self.open_project(&path),
            Command::ListHistory { limit } => self.list_history(limit),
            Command::AddTrack {
                kind,
                instrument_preset,
                name,
                index,
            } => self.add_track(
                &kind,
                instrument_preset.as_deref(),
                name.as_deref(),
                index,
                &origin,
            ),
            Command::CreatePattern {
                track,
                name,
                length_ticks,
            } => self.create_pattern(&track, name.as_deref(), length_ticks, &origin),
        }
    }

    fn set_tempo(&mut self, bpm: f64, origin: &Origin) -> Result<DispatchOk, CoreError> {
        if !bpm.is_finite() || !(TEMPO_MIN..=TEMPO_MAX).contains(&bpm) {
            return Err(invalid_args(format!(
                "bpm must be between {TEMPO_MIN} and {TEMPO_MAX} (got {bpm}). Example: {{\"bpm\":120}}"
            )));
        }
        self.doc.commit(
            origin.clone(),
            &format!("Set tempo to {} BPM", fmt_bpm(bpm)),
            |root| insert_forcing_op(root, "tempo_bpm", bpm),
        )?;
        Ok(DispatchOk {
            value: json!({ "tempo_bpm": bpm }),
            changed: true,
        })
    }

    fn rename_project(&mut self, name: &str, origin: &Origin) -> Result<DispatchOk, CoreError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(invalid_args(
                "name must not be empty or whitespace. Example: {\"name\":\"My Song\"}",
            ));
        }
        let len = name.chars().count();
        if len > NAME_MAX_CHARS {
            return Err(invalid_args(format!(
                "name must be at most {NAME_MAX_CHARS} characters (got {len})"
            )));
        }
        self.doc.commit(
            origin.clone(),
            &format!("Rename project to \"{name}\""),
            |root| insert_forcing_op(root, "name", name),
        )?;
        Ok(DispatchOk {
            value: json!({ "name": name }),
            changed: true,
        })
    }

    fn undo_step(&mut self, origin: &Origin, kind: UndoOrRedo) -> Result<DispatchOk, CoreError> {
        let cmd = kind.name();
        self.require_no_tx(cmd)?;
        // Undo/redo write new ops (history stays append-only); label the
        // generated commit so the history scrubber shows who did it.
        self.doc
            .raw_doc()
            .set_next_commit_options(self.doc.commit_options(origin, kind.label()));
        let result = match kind {
            UndoOrRedo::Undo => self.undo.undo(),
            UndoOrRedo::Redo => self.undo.redo(),
        };
        // If nothing was consumed (empty stack) the staged options would
        // linger into the next unrelated commit; clear them.
        self.doc
            .raw_doc()
            .set_next_commit_options(CommitOptions::new());
        let did = result.map_err(|e| CoreError::new("loro", format!("{cmd} failed: {e}")))?;
        Ok(DispatchOk {
            value: json!({ kind.key(): did }),
            changed: did,
        })
    }

    fn begin_tx(&mut self, label: &str) -> Result<DispatchOk, CoreError> {
        if let Some(open) = &self.open_tx {
            return Err(CoreError::new(
                "tx_open",
                format!(
                    "a transaction is already open: \"{open}\". Call end_tx first: {{\"cmd\":\"end_tx\",\"args\":{{}}}}"
                ),
            ));
        }
        let label = label.trim();
        if label.is_empty() {
            return Err(invalid_args(
                "label must not be empty. Example: {\"label\":\"Agent: make a beat\"}",
            ));
        }
        self.undo
            .group_start()
            .map_err(|e| CoreError::new("loro", format!("begin_tx failed: {e}")))?;
        self.open_tx = Some(label.to_string());
        Ok(DispatchOk {
            value: json!({ "tx": label }),
            changed: false,
        })
    }

    fn end_tx(&mut self) -> Result<DispatchOk, CoreError> {
        let Some(label) = self.open_tx.take() else {
            return Err(CoreError::new(
                "no_tx",
                "no transaction is open. Call begin_tx first: {\"cmd\":\"begin_tx\",\"args\":{\"label\":\"my edit\"}}",
            ));
        };
        self.undo.group_end();
        Ok(DispatchOk {
            value: json!({ "tx": label }),
            changed: false,
        })
    }

    fn new_project(&mut self) -> Result<DispatchOk, CoreError> {
        self.require_no_tx("new_project")?;
        *self = Core::wrap(ProjectDoc::new(), None);
        Ok(DispatchOk {
            value: json!({ "project": self.project() }),
            changed: true,
        })
    }

    fn save_project(&mut self, path: Option<&str>) -> Result<DispatchOk, CoreError> {
        let dir = match path {
            Some(p) => {
                let p = p.trim();
                if p.is_empty() {
                    return Err(invalid_args(
                        "path must not be empty. Example: {\"path\":\"/home/me/beats/song1\"}",
                    ));
                }
                PathBuf::from(p)
            }
            None => self.project_dir.clone().ok_or_else(|| {
                CoreError::new(
                    "no_project_path",
                    "no project path yet: pass path, e.g. {\"path\":\"/home/me/beats/song1\"}",
                )
            })?,
        };

        fs::create_dir_all(&dir).map_err(|e| {
            CoreError::new(
                "io",
                format!("cannot create project directory \"{}\": {e}", dir.display()),
            )
        })?;
        let bytes = self.doc.snapshot()?;
        // Atomic-ish save: write a temp file in the same dir, then rename.
        let target = dir.join(PROJECT_FILE);
        let tmp = dir.join(format!(".{PROJECT_FILE}.tmp"));
        fs::write(&tmp, &bytes).map_err(|e| {
            CoreError::new("io", format!("cannot write \"{}\": {e}", tmp.display()))
        })?;
        fs::rename(&tmp, &target).map_err(|e| {
            CoreError::new(
                "io",
                format!(
                    "cannot rename \"{}\" to \"{}\": {e}",
                    tmp.display(),
                    target.display()
                ),
            )
        })?;
        self.project_dir = Some(dir.clone());
        Ok(DispatchOk {
            value: json!({ "path": dir.display().to_string(), "bytes": bytes.len() }),
            changed: false,
        })
    }

    fn open_project(&mut self, path: &str) -> Result<DispatchOk, CoreError> {
        self.require_no_tx("open_project")?;
        let path = path.trim();
        if path.is_empty() {
            return Err(invalid_args(
                "path must not be empty. Example: {\"path\":\"/home/me/beats/song1\"}",
            ));
        }
        let dir = PathBuf::from(path);
        let file = dir.join(PROJECT_FILE);
        let bytes = fs::read(&file).map_err(|e| {
            CoreError::new(
                "io",
                format!(
                    "cannot open project: failed to read \"{}\": {e}",
                    file.display()
                ),
            )
        })?;
        let doc = ProjectDoc::from_snapshot(&bytes).map_err(|e| {
            CoreError::new(
                "invalid_snapshot",
                format!(
                    "\"{}\" is not a valid project snapshot: {e}",
                    file.display()
                ),
            )
        })?;
        *self = Core::wrap(doc, Some(dir.clone()));
        Ok(DispatchOk {
            value: json!({
                "path": dir.display().to_string(),
                "name": self.project().name,
            }),
            changed: true,
        })
    }

    fn list_history(&mut self, limit: Option<u32>) -> Result<DispatchOk, CoreError> {
        let limit = limit.unwrap_or(HISTORY_DEFAULT_LIMIT);
        if limit == 0 || limit > HISTORY_MAX_LIMIT {
            return Err(invalid_args(format!(
                "limit must be between 1 and {HISTORY_MAX_LIMIT} (got {limit}). Example: {{\"limit\":50}}"
            )));
        }
        // doc.history() is oldest-first; the command returns newest first.
        let mut entries = self.doc.history();
        entries.reverse();
        entries.truncate(limit as usize);
        let entries: Vec<Value> = entries
            .iter()
            .map(|e| {
                json!({
                    "id": e.id,
                    "origin": e.origin.as_ref().map(ToString::to_string),
                    "message": e.message,
                    "timestamp": e.timestamp,
                    "peer": e.peer,
                })
            })
            .collect();
        Ok(DispatchOk {
            value: json!({ "entries": entries }),
            changed: false,
        })
    }

    /// `add_track`: validates args, builds the starter-kit instrument, and
    /// writes the whole track map (with pads + empty clips list) in ONE
    /// commit so it is one history entry / one undo step.
    fn add_track(
        &mut self,
        kind: &str,
        instrument_preset: Option<&str>,
        name: Option<&str>,
        index: Option<u32>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        if kind != "instrument" {
            return Err(invalid_args(format!(
                "kind must be \"instrument\" (the only track kind today; audio tracks arrive in a later milestone), got \"{kind}\". Example: {{\"kind\":\"instrument\"}}"
            )));
        }
        let preset = instrument_preset.unwrap_or("starter_kit");
        if preset != "starter_kit" {
            return Err(invalid_args(format!(
                "unknown instrument_preset \"{preset}\". Valid presets: [\"starter_kit\"]. Example: {{\"kind\":\"instrument\",\"instrument_preset\":\"starter_kit\"}}"
            )));
        }
        let project = self.doc.materialize().project;
        let existing: HashSet<&str> = project.tracks.iter().map(|t| t.name.as_str()).collect();
        let name = match name {
            Some(n) => check_name(n, "name")?,
            None => unique_name(&existing, "Drums"),
        };
        let color = i64::from(project.tracks.len() as u8 % TRACK_COLOR_COUNT);
        let track_id = self.next_id();
        let pads: Vec<(String, u8, String)> = STARTER_KIT
            .iter()
            .map(|(key, sample)| (self.next_id(), *key, format!("kit:{sample}")))
            .collect();
        let pos = index.map_or(project.tracks.len(), |i| i as usize);
        let tid = track_id.clone();
        self.doc.commit(
            origin.clone(),
            &format!("Add track \"{name}\""),
            move |root| {
                let tracks = root.ensure_mergeable_movable_list(K_TRACKS)?;
                // pos was computed from the materialized model; clamp again
                // in case unmaterializable garbage hides list elements.
                let pos = pos.min(tracks.len());
                let tm = tracks.insert_container(pos, LoroMap::new())?;
                tm.insert("id", tid)?;
                tm.insert("name", name)?;
                tm.insert("color", color)?;
                tm.insert("role", "drums")?;
                tm.insert("kind", "instrument")?;
                let im = tm.insert_container("instrument", LoroMap::new())?;
                im.insert("type", "sampler")?;
                let mode = im.insert_container("mode", LoroMap::new())?;
                mode.insert("type", "kit")?;
                let pads_list = mode.insert_container("pads", LoroList::new())?;
                for (pad_id, key, sample) in &pads {
                    let pm = pads_list.push_container(LoroMap::new())?;
                    pm.insert("id", pad_id.clone())?;
                    pm.insert("key", i64::from(*key))?;
                    pm.insert("sample", sample.clone())?;
                    pm.insert("gain_db", 0.0_f64)?;
                }
                tm.insert_container("clips", LoroList::new())?;
                tm.insert("mute", false)?;
                tm.insert("solo", false)?;
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "track_id": track_id }),
            changed: true,
        })
    }

    /// `create_pattern`: validates args, then writes the pattern map and
    /// its owning slot map in ONE commit (one undo step).
    fn create_pattern(
        &mut self,
        track: &str,
        name: Option<&str>,
        length_ticks: Option<u64>,
        origin: &Origin,
    ) -> Result<DispatchOk, CoreError> {
        let project = self.doc.materialize().project;
        if !project.tracks.iter().any(|t| t.id == track) {
            let known = project
                .tracks
                .iter()
                .map(|t| format!("{} (\"{}\")", t.id, t.name))
                .collect::<Vec<_>>()
                .join(", ");
            return Err(invalid_args(if known.is_empty() {
                format!(
                    "unknown track \"{track}\": the project has no tracks yet. Create one first with add_track: {{\"kind\":\"instrument\"}}"
                )
            } else {
                format!("unknown track \"{track}\". Existing tracks: {known}")
            }));
        }
        let length = length_ticks.unwrap_or(DEFAULT_PATTERN_LEN);
        if !(PATTERN_LEN_MIN..=PATTERN_LEN_MAX).contains(&length)
            || !length.is_multiple_of(PATTERN_LEN_STEP)
        {
            return Err(invalid_args(format!(
                "length_ticks must be a multiple of {PATTERN_LEN_STEP} between {PATTERN_LEN_MIN} and {PATTERN_LEN_MAX} (got {length}). One bar is 3840, one step is 240. Example: {{\"length_ticks\":7680}}"
            )));
        }
        let existing: HashSet<&str> = project.patterns.values().map(|p| p.name.as_str()).collect();
        let name = match name {
            Some(n) => check_name(n, "name")?,
            None => numbered_name(&existing, "Pattern"),
        };
        let pattern_id = self.next_id();
        let slot_id = self.next_id();
        let pat_id = pattern_id.clone();
        let sl_id = slot_id.clone();
        let track_id = track.to_string();
        self.doc.commit(
            origin.clone(),
            &format!("Create pattern \"{name}\""),
            move |root| {
                let patterns = root.ensure_mergeable_map(K_PATTERNS)?;
                let pm = patterns.insert_container(&pat_id, LoroMap::new())?;
                pm.insert("id", pat_id.clone())?;
                pm.insert("name", name)?;
                pm.insert("length_ticks", length as i64)?;
                pm.insert("swing", 0.0_f64)?;
                pm.insert("origin", "manual")?;
                pm.insert_container("notes", LoroList::new())?;
                let slots = root.ensure_mergeable_map(K_SLOTS)?;
                let sm = slots.insert_container(&sl_id, LoroMap::new())?;
                sm.insert("id", sl_id.clone())?;
                sm.insert("track", track_id)?;
                let variants = sm.insert_container("variants", LoroList::new())?;
                variants.push(pat_id.clone())?;
                sm.insert("active", 0_i64)?;
                sm.insert("keeper", LoroValue::Null)?;
                Ok(())
            },
        )?;
        Ok(DispatchOk {
            value: json!({ "pattern_id": pattern_id, "slot_id": slot_id }),
            changed: true,
        })
    }

    fn context(&self) -> Value {
        let Materialized { project, warnings } = self.doc.materialize();
        json!({
            "project": project,
            "can_undo": self.undo.can_undo(),
            "can_redo": self.undo.can_redo(),
            "project_path": self.project_dir.as_ref().map(|p| p.display().to_string()),
            "open_tx_label": self.open_tx,
            "warnings": warnings,
        })
    }

    /// Commands that would corrupt or split an open transaction are refused
    /// with a pointer to `end_tx`.
    fn require_no_tx(&self, cmd: &str) -> Result<(), CoreError> {
        match &self.open_tx {
            Some(label) => Err(CoreError::new(
                "tx_open",
                format!(
                    "{cmd} cannot run while transaction \"{label}\" is open. Call end_tx first: {{\"cmd\":\"end_tx\",\"args\":{{}}}}"
                ),
            )),
            None => Ok(()),
        }
    }
}

/// Internal discriminator shared by the `undo`/`redo` dispatch arms.
#[derive(Debug, Clone, Copy)]
enum UndoOrRedo {
    Undo,
    Redo,
}

impl UndoOrRedo {
    fn name(self) -> &'static str {
        match self {
            UndoOrRedo::Undo => "undo",
            UndoOrRedo::Redo => "redo",
        }
    }

    /// Commit label written onto the ops undo/redo generates.
    fn label(self) -> &'static str {
        match self {
            UndoOrRedo::Undo => "Undo",
            UndoOrRedo::Redo => "Redo",
        }
    }

    /// Result JSON key: `{"undone":bool}` / `{"redone":bool}`.
    fn key(self) -> &'static str {
        match self {
            UndoOrRedo::Undo => "undone",
            UndoOrRedo::Redo => "redone",
        }
    }
}

/// The bundled starter kit: (GM key, kit sample name) pairs in pad order.
/// Pads get sample `kit:<name>`; `assets/kit/generate` produces the WAVs.
const STARTER_KIT: &[(u8, &str)] = &[
    (36, "kick"),
    (35, "kick_808"),
    (38, "snare"),
    (39, "clap"),
    (37, "rim"),
    (42, "hat_closed"),
    (46, "hat_open"),
    (70, "shaker"),
    (45, "tom"),
    (60, "perc_1"),
    (61, "perc_2"),
    (49, "crash"),
];

/// base36 (`0-9a-z`) encoding of `v` — used to make short entity ids.
fn base36(mut v: u64) -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if v == 0 {
        return "0".to_string();
    }
    let mut buf = Vec::new();
    while v > 0 {
        buf.push(DIGITS[(v % 36) as usize]);
        v /= 36;
    }
    buf.reverse();
    String::from_utf8(buf).expect("base36 is ASCII")
}

/// Validates an entity display name (track/pattern): non-empty after
/// trimming, at most [`NAME_MAX_CHARS`] characters.
fn check_name(name: &str, field: &str) -> Result<String, CoreError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(invalid_args(format!(
            "{field} must not be empty or whitespace. Example: {{\"{field}\":\"Drums\"}}"
        )));
    }
    let len = name.chars().count();
    if len > NAME_MAX_CHARS {
        return Err(invalid_args(format!(
            "{field} must be at most {NAME_MAX_CHARS} characters (got {len})"
        )));
    }
    Ok(name.to_string())
}

/// `base`, then `"base 2"`, `"base 3"`, … — the first name not in `existing`.
fn unique_name(existing: &HashSet<&str>, base: &str) -> String {
    if !existing.contains(base) {
        return base.to_string();
    }
    for n in 2.. {
        let candidate = format!("{base} {n}");
        if !existing.contains(candidate.as_str()) {
            return candidate;
        }
    }
    unreachable!()
}

/// `"prefix 1"`, `"prefix 2"`, … — the first name not in `existing`.
fn numbered_name(existing: &HashSet<&str>, prefix: &str) -> String {
    for n in 1.. {
        let candidate = format!("{prefix} {n}");
        if !existing.contains(candidate.as_str()) {
            return candidate;
        }
    }
    unreachable!()
}

/// `120` for whole tempos, `120.5` otherwise — for commit labels.
fn fmt_bpm(bpm: f64) -> String {
    if bpm.fract() == 0.0 {
        format!("{}", bpm as i64)
    } else {
        format!("{bpm}")
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::model::{DEFAULT_NAME, DEFAULT_TEMPO};

    fn user() -> Origin {
        Origin::User("test-user".to_string())
    }

    fn agent() -> Origin {
        Origin::Agent("bot-1".to_string())
    }

    fn dispatch(core: &mut Core, cmd: Command) -> Result<DispatchOk, CoreError> {
        core.dispatch(cmd, user())
    }

    fn tempo(core: &Core) -> f64 {
        core.project().tempo_bpm
    }

    fn dir_str(dir: &Path) -> String {
        dir.to_string_lossy().into_owned()
    }

    #[test]
    fn set_tempo_validates_range() {
        let mut core = Core::new();
        for bad in [
            0.0,
            39.9,
            300.1,
            500.0,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ] {
            let e = dispatch(&mut core, Command::SetTempo { bpm: bad }).unwrap_err();
            assert_eq!(e.code, "invalid_args", "bpm={bad}");
            assert!(
                e.message.contains("between 40 and 300"),
                "bpm={bad}: {}",
                e.message
            );
        }
        // Failed commands write nothing.
        assert_eq!(tempo(&core), DEFAULT_TEMPO);
        assert_eq!(core.doc.history().len(), 1);

        let ok = dispatch(&mut core, Command::SetTempo { bpm: 150.0 }).unwrap();
        assert!(ok.changed);
        assert_eq!(ok.value, json!({ "tempo_bpm": 150.0 }));
        assert_eq!(tempo(&core), 150.0);
    }

    #[test]
    fn set_tempo_undo_redo() {
        let mut core = Core::new();
        dispatch(&mut core, Command::SetTempo { bpm: 90.0 }).unwrap();
        dispatch(&mut core, Command::SetTempo { bpm: 120.0 }).unwrap();

        let r = dispatch(&mut core, Command::Undo {}).unwrap();
        assert_eq!(r.value, json!({ "undone": true }));
        assert!(r.changed);
        assert_eq!(tempo(&core), 90.0);

        let r = dispatch(&mut core, Command::Redo {}).unwrap();
        assert_eq!(r.value, json!({ "redone": true }));
        assert_eq!(tempo(&core), 120.0);

        // Undo both changes, then the empty stack reports undone:false.
        dispatch(&mut core, Command::Undo {}).unwrap();
        dispatch(&mut core, Command::Undo {}).unwrap();
        assert_eq!(tempo(&core), DEFAULT_TEMPO);
        let r = dispatch(&mut core, Command::Undo {}).unwrap();
        assert_eq!(r.value, json!({ "undone": false }));
        assert!(!r.changed);
        assert_eq!(tempo(&core), DEFAULT_TEMPO);
    }

    #[test]
    fn rename_project_validates() {
        let mut core = Core::new();
        for bad in ["".to_string(), "   ".to_string(), "x".repeat(101)] {
            let e = dispatch(&mut core, Command::RenameProject { name: bad }).unwrap_err();
            assert_eq!(e.code, "invalid_args");
        }
        // Failed commands write nothing.
        assert_eq!(core.project().name, DEFAULT_NAME);
        assert_eq!(core.doc.history().len(), 1);

        let ok = dispatch(
            &mut core,
            Command::RenameProject {
                name: "  My Song  ".to_string(),
            },
        )
        .unwrap();
        assert!(ok.changed);
        assert_eq!(core.project().name, "My Song");
    }

    #[test]
    fn tx_groups_into_one_undo() {
        let mut core = Core::new();
        dispatch(
            &mut core,
            Command::BeginTx {
                label: "Agent: test".to_string(),
            },
        )
        .unwrap();
        dispatch(&mut core, Command::SetTempo { bpm: 150.0 }).unwrap();
        dispatch(
            &mut core,
            Command::RenameProject {
                name: "X".to_string(),
            },
        )
        .unwrap();
        dispatch(&mut core, Command::EndTx {}).unwrap();
        assert_eq!(tempo(&core), 150.0);
        assert_eq!(core.project().name, "X");

        // ONE undo reverts the whole transaction.
        let r = dispatch(&mut core, Command::Undo {}).unwrap();
        assert_eq!(r.value, json!({ "undone": true }));
        assert_eq!(tempo(&core), DEFAULT_TEMPO);
        assert_eq!(core.project().name, DEFAULT_NAME);

        // The initial "New project" commit is not on the undo stack.
        let r = dispatch(&mut core, Command::Undo {}).unwrap();
        assert_eq!(r.value, json!({ "undone": false }));

        // Redo restores both changes.
        let r = dispatch(&mut core, Command::Redo {}).unwrap();
        assert_eq!(r.value, json!({ "redone": true }));
        assert_eq!(tempo(&core), 150.0);
        assert_eq!(core.project().name, "X");
    }

    #[test]
    fn tx_errors_explain_fix() {
        let mut core = Core::new();

        let e = dispatch(&mut core, Command::EndTx {}).unwrap_err();
        assert_eq!(e.code, "no_tx");
        assert!(e.message.contains("begin_tx"), "{}", e.message);

        dispatch(
            &mut core,
            Command::BeginTx {
                label: "Agent: painting".to_string(),
            },
        )
        .unwrap();

        let e = dispatch(
            &mut core,
            Command::BeginTx {
                label: "second".to_string(),
            },
        )
        .unwrap_err();
        assert_eq!(e.code, "tx_open");
        assert!(e.message.contains("Agent: painting"), "{}", e.message);
        assert!(e.message.contains("end_tx"), "{}", e.message);

        // undo/redo/new/open are refused while a tx is open, naming the fix.
        let e = dispatch(&mut core, Command::Undo {}).unwrap_err();
        assert_eq!(e.code, "tx_open");
        assert!(e.message.contains("end_tx"), "{}", e.message);
        let e = dispatch(&mut core, Command::NewProject {}).unwrap_err();
        assert_eq!(e.code, "tx_open");

        dispatch(&mut core, Command::EndTx {}).unwrap();
        let e = dispatch(&mut core, Command::EndTx {}).unwrap_err();
        assert_eq!(e.code, "no_tx");
    }

    #[test]
    fn save_open_round_trip() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("song1");

        // No remembered path -> the error says to pass one.
        let mut fresh = Core::new();
        let e = dispatch(&mut fresh, Command::SaveProject { path: None }).unwrap_err();
        assert_eq!(e.code, "no_project_path");
        assert!(e.message.contains("path"), "{}", e.message);

        let mut core = Core::new();
        dispatch(&mut core, Command::SetTempo { bpm: 150.0 }).unwrap();
        dispatch(
            &mut core,
            Command::RenameProject {
                name: "Round Trip".to_string(),
            },
        )
        .unwrap();

        // Save creates the directory and writes project.loro atomically.
        let r = dispatch(
            &mut core,
            Command::SaveProject {
                path: Some(dir_str(&dir)),
            },
        )
        .unwrap();
        assert_eq!(r.value["path"], json!(dir_str(&dir)));
        assert!(dir.join(PROJECT_FILE).is_file());
        assert!(!dir.join(".project.loro.tmp").exists());

        // Bare save reuses the remembered path.
        dispatch(&mut core, Command::SetTempo { bpm: 140.0 }).unwrap();
        dispatch(&mut core, Command::SaveProject { path: None }).unwrap();

        let mut core2 = Core::new();
        let r = dispatch(
            &mut core2,
            Command::OpenProject {
                path: dir_str(&dir),
            },
        )
        .unwrap();
        assert!(r.changed);
        assert_eq!(tempo(&core2), 140.0);
        assert_eq!(core2.project().name, "Round Trip");

        // The opened path is remembered for later bare saves.
        dispatch(&mut core2, Command::SetTempo { bpm: 133.0 }).unwrap();
        dispatch(&mut core2, Command::SaveProject { path: None }).unwrap();
        let mut core3 = Core::new();
        dispatch(
            &mut core3,
            Command::OpenProject {
                path: dir_str(&dir),
            },
        )
        .unwrap();
        assert_eq!(tempo(&core3), 133.0);
    }

    #[test]
    fn open_missing_path_errors() {
        let mut core = Core::new();
        let tmp = TempDir::new().unwrap();

        // Directory does not exist.
        let missing = tmp.path().join("nope");
        let e = dispatch(
            &mut core,
            Command::OpenProject {
                path: dir_str(&missing),
            },
        )
        .unwrap_err();
        assert_eq!(e.code, "io");
        assert!(
            e.message
                .contains(&missing.join(PROJECT_FILE).display().to_string()),
            "error must name the exact path tried: {}",
            e.message
        );

        // Directory exists but has no project.loro.
        let empty = tmp.path().join("empty");
        fs::create_dir_all(&empty).unwrap();
        let e = dispatch(
            &mut core,
            Command::OpenProject {
                path: dir_str(&empty),
            },
        )
        .unwrap_err();
        assert!(
            e.message
                .contains(&empty.join(PROJECT_FILE).display().to_string()),
            "error must name the exact path tried: {}",
            e.message
        );

        // File exists but is not a Loro snapshot.
        let garbage = tmp.path().join("garbage");
        fs::create_dir_all(&garbage).unwrap();
        fs::write(garbage.join(PROJECT_FILE), b"not a loro snapshot").unwrap();
        let e = dispatch(
            &mut core,
            Command::OpenProject {
                path: dir_str(&garbage),
            },
        )
        .unwrap_err();
        assert_eq!(e.code, "invalid_snapshot");
        assert!(
            e.message.contains(&garbage.display().to_string()),
            "{}",
            e.message
        );

        // A failed open leaves the current project untouched.
        assert_eq!(core.project().name, DEFAULT_NAME);
        assert_eq!(tempo(&core), DEFAULT_TEMPO);
    }

    #[test]
    fn list_history_newest_first_with_origin() {
        let mut core = Core::new();
        core.dispatch(
            Command::SetTempo { bpm: 90.0 },
            Origin::User("alice".to_string()),
        )
        .unwrap();
        core.dispatch(
            Command::RenameProject {
                name: "Song".to_string(),
            },
            Origin::Agent("bot-1".to_string()),
        )
        .unwrap();
        // begin_tx/end_tx produce no history entries themselves.
        core.dispatch(
            Command::BeginTx {
                label: "Agent: fix".to_string(),
            },
            agent(),
        )
        .unwrap();
        core.dispatch(Command::EndTx {}, agent()).unwrap();

        let r = dispatch(&mut core, Command::ListHistory { limit: None }).unwrap();
        let entries = r.value["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 3, "{entries:?}");
        assert_eq!(entries[0]["message"], json!("Rename project to \"Song\""));
        assert_eq!(entries[0]["origin"], json!("agent:bot-1"));
        assert_eq!(entries[1]["message"], json!("Set tempo to 90 BPM"));
        assert_eq!(entries[1]["origin"], json!("user:alice"));
        assert_eq!(entries[2]["message"], json!("New project"));
        for e in entries {
            assert!(e["id"].is_string(), "{e:?}");
            assert!(e["timestamp"].is_i64(), "{e:?}");
            assert!(e["peer"].is_u64(), "{e:?}");
        }

        // limit is honoured.
        let r = dispatch(&mut core, Command::ListHistory { limit: Some(1) }).unwrap();
        assert_eq!(r.value["entries"].as_array().unwrap().len(), 1);
        assert_eq!(
            r.value["entries"][0]["message"],
            json!("Rename project to \"Song\"")
        );

        // Out-of-range limits error with the valid range.
        let e = dispatch(&mut core, Command::ListHistory { limit: Some(1001) }).unwrap_err();
        assert_eq!(e.code, "invalid_args");
        assert!(e.message.contains("1000"), "{}", e.message);
        let e = dispatch(&mut core, Command::ListHistory { limit: Some(0) }).unwrap_err();
        assert_eq!(e.code, "invalid_args");
    }

    #[test]
    fn get_context_reflects_state() {
        let mut core = Core::new();
        let ctx = core.query(Query::GetContext {}).unwrap();
        assert_eq!(ctx["project"]["name"], json!(DEFAULT_NAME));
        assert_eq!(ctx["project"]["tempo_bpm"], json!(DEFAULT_TEMPO));
        assert_eq!(ctx["project"]["schema_version"], json!(1));
        assert_eq!(ctx["can_undo"], json!(false));
        assert_eq!(ctx["can_redo"], json!(false));
        assert!(ctx["project_path"].is_null());
        assert!(ctx["open_tx_label"].is_null());
        assert_eq!(ctx["warnings"], json!([]));

        dispatch(&mut core, Command::SetTempo { bpm: 150.0 }).unwrap();
        dispatch(
            &mut core,
            Command::BeginTx {
                label: "Agent: jam".to_string(),
            },
        )
        .unwrap();
        let ctx = core.query(Query::GetContext {}).unwrap();
        assert_eq!(ctx["project"]["tempo_bpm"], json!(150.0));
        assert_eq!(ctx["can_undo"], json!(true));
        assert_eq!(ctx["open_tx_label"], json!("Agent: jam"));
        dispatch(&mut core, Command::EndTx {}).unwrap();

        // After a save the project path is reported.
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("song");
        dispatch(
            &mut core,
            Command::SaveProject {
                path: Some(dir_str(&dir)),
            },
        )
        .unwrap();
        let ctx = core.query(Query::GetContext {}).unwrap();
        assert_eq!(ctx["project_path"], json!(dir_str(&dir)));

        dispatch(&mut core, Command::Undo {}).unwrap();
        let ctx = core.query(Query::GetContext {}).unwrap();
        assert_eq!(ctx["can_redo"], json!(true));
        assert_eq!(ctx["project"]["tempo_bpm"], json!(DEFAULT_TEMPO));
    }
}
