//! The Loro document schema and the materialize trust boundary.
//!
//! # Document layout
//!
//! The whole project is one [`LoroDoc`]. At the root there is a single
//! `LoroMap` container named `"project"` holding header fields:
//!
//! - `"schema_version"`: `i64`, see [`SCHEMA_VERSION`]
//! - `"name"`: string
//! - `"tempo_bpm"`: `f64`, clamped to [`TEMPO_MIN`]..=[`TEMPO_MAX`] at materialize
//!
//! Later milestones extend the same doc the same way: entity collections are
//! nested maps keyed by ID (e.g. `"patterns"`, `"audio"`), ordered things are
//! `LoroMovableList` (e.g. `"tracks"`, FX chains), and notes/points are plain
//! lists inside their pattern/lane map.
//!
//! # Origins and commit messages
//!
//! Every local mutation goes through [`ProjectDoc::commit`], which writes ops
//! in ONE Loro transaction and commits it with both a Loro commit origin
//! (event-only, not persisted) and a persisted commit message. The persisted
//! message is a JSON envelope `{"origin":"user:<peer>","msg":"<text>","c":<counter>}`
//! so the origin survives snapshot/export; [`ProjectDoc::history`] unwraps it.
//! `c` makes every envelope distinct — without it, contiguous same-label
//! changes merge into one change when pushed onto another doc's store.
//! Foreign commit messages that are not this envelope are passed through as
//! the label with `origin: None`.
//!
//! # Materialize is the trust boundary
//!
//! Remote ops and imported snapshots are untrusted. [`ProjectDoc::materialize`]
//! never panics on doc data: missing keys fall back to defaults silently,
//! wrong-typed values fall back to defaults with a warning, and
//! non-finite/out-of-range tempos are clamped with a warning.

use std::fmt;
use std::ops::ControlFlow;
use std::str::FromStr;

use loro::{
    ChangeMeta, CommitOptions, Container, ExportMode, LoroDoc, LoroEncodeError, LoroError, LoroMap,
    LoroResult, LoroValue, ValueOrContainer, VersionVector,
};
use serde::Deserialize;

use crate::model::{
    Project, DEFAULT_NAME, DEFAULT_TEMPO, NAME_MAX_CHARS, SCHEMA_VERSION, TEMPO_MAX, TEMPO_MIN,
};

/// Name of the root `LoroMap` holding project header fields.
const ROOT_PROJECT: &str = "project";

/// Who wrote a change: a human (`user:<peer>`) or an agent (`agent:<peer>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// A human user; payload is their stable peer/device ID.
    User(String),
    /// An automated agent; payload is the peer/device ID it ran on.
    Agent(String),
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Origin::User(peer) => write!(f, "user:{peer}"),
            Origin::Agent(peer) => write!(f, "agent:{peer}"),
        }
    }
}

/// Error returned when parsing an [`Origin`] string fails.
///
/// Expected format is `user:<peer>` or `agent:<peer>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OriginParseError;

impl fmt::Display for OriginParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid origin: expected \"user:<peer>\" or \"agent:<peer>\"")
    }
}

impl std::error::Error for OriginParseError {}

impl FromStr for Origin {
    type Err = OriginParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let Some((kind, peer)) = s.split_once(':') else {
            return Err(OriginParseError);
        };
        match kind {
            "user" => Ok(Origin::User(peer.to_string())),
            "agent" => Ok(Origin::Agent(peer.to_string())),
            _ => Err(OriginParseError),
        }
    }
}

/// Errors from document I/O (snapshot import/export and Loro writes).
#[derive(Debug)]
pub enum DocError {
    /// A Loro operation or import failed.
    Loro(LoroError),
    /// A snapshot export failed.
    Encode(LoroEncodeError),
    /// `since` was not an encoded version vector. Valid input comes only
    /// from [`ProjectDoc::version`] (or `Core::version`).
    BadVersion(LoroError),
    /// The blob was not a decodable update/snapshot. Valid input comes only
    /// from [`ProjectDoc::export_updates`] or [`ProjectDoc::snapshot`].
    BadUpdates(LoroError),
}

impl fmt::Display for DocError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DocError::Loro(e) => write!(f, "loro error: {e}"),
            DocError::Encode(e) => write!(f, "loro encode error: {e}"),
            DocError::BadVersion(e) => write!(
                f,
                "invalid version vector ({e}); pass bytes returned by version()/Core::version() or an empty slice for \"everything\""
            ),
            DocError::BadUpdates(e) => write!(
                f,
                "invalid update/snapshot blob ({e}); pass bytes returned by export_updates()/snapshot() or a project.loro file"
            ),
        }
    }
}

impl std::error::Error for DocError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            DocError::Loro(e) => Some(e),
            DocError::Encode(e) => Some(e),
            DocError::BadVersion(e) => Some(e),
            DocError::BadUpdates(e) => Some(e),
        }
    }
}

impl From<LoroError> for DocError {
    fn from(e: LoroError) -> Self {
        DocError::Loro(e)
    }
}

impl From<LoroEncodeError> for DocError {
    fn from(e: LoroEncodeError) -> Self {
        DocError::Encode(e)
    }
}

/// Result of [`ProjectDoc::materialize`]: a valid typed [`Project`] plus a
/// warning for every doc value that had to be defaulted, clamped, or dropped.
#[derive(Debug, Clone, PartialEq)]
pub struct Materialized {
    /// The materialized project. Always valid; never partially populated.
    pub project: Project,
    /// Human/LLM-readable descriptions of doc data that did not match the schema.
    pub warnings: Vec<String>,
}

/// One entry in the change history, as returned by [`ProjectDoc::history`].
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryEntry {
    /// The change's first op ID, formatted as `"<counter>@<peer>"`.
    pub id: String,
    /// Parsed origin (`user:<peer>` / `agent:<peer>`), or `None` for changes
    /// committed without a RamiWebDAW origin envelope (e.g. foreign tools).
    pub origin: Option<Origin>,
    /// The human-readable commit label, or the raw commit message when it was
    /// not stored in the RamiWebDAW envelope format.
    pub message: String,
    /// Unix timestamp (seconds) recorded at commit time.
    pub timestamp: i64,
    /// Peer ID that authored the change.
    pub peer: u64,
}

/// A RamiWebDAW project document backed by a single [`LoroDoc`].
///
/// All mutations go through [`ProjectDoc::commit`] so every change carries an
/// origin and a persisted commit message. Read the typed model with
/// [`ProjectDoc::materialize`].
#[derive(Debug)]
pub struct ProjectDoc {
    doc: LoroDoc,
}

impl Default for ProjectDoc {
    fn default() -> Self {
        Self::new()
    }
}

impl ProjectDoc {
    /// Creates a fresh document with all defaults written as the first change
    /// (commit message `"New project"`, origin `user:<this doc's peer ID>`).
    pub fn new() -> Self {
        let doc = LoroDoc::new();
        doc.set_record_timestamp(true);
        // Never merge back-to-back commits: one command must stay one change,
        // even when the same command runs twice within the same second.
        doc.set_change_merge_interval(-1);
        let root = doc.get_map(ROOT_PROJECT);
        // These writes target a fresh attached map and cannot fail in practice;
        // if they ever did, the map just stays empty and materialize yields defaults.
        let _ = root.insert("schema_version", i64::from(SCHEMA_VERSION));
        let _ = root.insert("name", DEFAULT_NAME);
        let _ = root.insert("tempo_bpm", DEFAULT_TEMPO);
        let origin = Origin::User(doc.peer_id().to_string());
        let first_counter = doc
            .oplog_vv()
            .get_last(doc.peer_id())
            .map(|c| c + 1)
            .unwrap_or(0);
        doc.commit_with(
            CommitOptions::new()
                .origin(&origin.to_string())
                .commit_msg(&commit_envelope(&origin, "New project", first_counter)),
        );
        Self { doc }
    }

    /// Loads a document from a snapshot produced by [`ProjectDoc::snapshot`].
    ///
    /// Returns `Err` for bytes that are not a valid Loro snapshot — this
    /// never panics on arbitrary input.
    pub fn from_snapshot(bytes: &[u8]) -> Result<Self, DocError> {
        let doc = LoroDoc::from_snapshot(bytes)?;
        doc.set_record_timestamp(true);
        doc.set_change_merge_interval(-1);
        Ok(Self { doc })
    }

    /// Exports the full document (history included) as snapshot bytes.
    ///
    /// Returns `Err` when the Loro export fails, so callers never write an
    /// empty or truncated snapshot to disk.
    pub fn snapshot(&self) -> Result<Vec<u8>, DocError> {
        Ok(self.doc.export(ExportMode::snapshot())?)
    }

    /// This document's Loro peer ID.
    pub fn peer_id(&self) -> u64 {
        self.doc.peer_id()
    }

    /// The oplog version vector, encoded as opaque bytes — "what this doc
    /// already knows".
    ///
    /// This is the sync token peers exchange: pass a peer's `version()` bytes
    /// to this doc's [`ProjectDoc::export_updates`] to get exactly the ops
    /// that peer is missing. Persist it, don't parse it.
    pub fn version(&self) -> Vec<u8> {
        self.doc.oplog_vv().encode()
    }

    /// Exports the ops `since` does not cover as a Loro update blob.
    ///
    /// `since` is an encoded version vector from a peer's
    /// [`ProjectDoc::version`]; an empty slice exports the whole history.
    /// Returns `Err` for `since` bytes that are not a valid version vector —
    /// nothing is partially written. Pass the blob to a peer's
    /// [`ProjectDoc::import_updates`].
    pub fn export_updates(&self, since: &[u8]) -> Result<Vec<u8>, DocError> {
        let vv = if since.is_empty() {
            VersionVector::default()
        } else {
            VersionVector::decode(since).map_err(DocError::BadVersion)?
        };
        Ok(self.doc.export(ExportMode::updates(&vv))?)
    }

    /// Merges a remote update/snapshot blob (from a peer's
    /// [`ProjectDoc::export_updates`] or [`ProjectDoc::snapshot`]) into this
    /// document.
    ///
    /// Garbage bytes return `Err` and change nothing: Loro validates the blob
    /// before applying any op, and a failed import rolls back atomically.
    /// The *content* stays untrusted — always read state through
    /// [`ProjectDoc::materialize`], which clamps and warns.
    pub fn import_updates(&self, bytes: &[u8]) -> Result<(), DocError> {
        self.doc.import(bytes).map_err(DocError::BadUpdates)?;
        Ok(())
    }

    /// Duplicates this document: same content and history, but a NEW random
    /// Loro peer id, so ops the fork writes never collide with the source
    /// doc's. This is how branches diverge (see architecture §3.2); merge
    /// back later with [`ProjectDoc::export_updates`] +
    /// [`ProjectDoc::import_updates`].
    pub fn fork(&self) -> ProjectDoc {
        let doc = self.doc.fork();
        doc.set_record_timestamp(true);
        doc.set_change_merge_interval(-1);
        Self { doc }
    }

    /// Runs `write` against the root `"project"` map inside ONE Loro
    /// transaction, then commits it with `origin` (both as the Loro commit
    /// origin and embedded in the persisted commit message envelope) and
    /// `message` as the human-readable label.
    ///
    /// This is the only way commands write state: one command = one change =
    /// one history entry / one undo step.
    pub fn commit<F>(&self, origin: Origin, message: &str, write: F) -> Result<(), DocError>
    where
        F: FnOnce(&LoroMap) -> LoroResult<()>,
    {
        let root = self.doc.get_map(ROOT_PROJECT);
        write(&root)?;
        self.doc.commit_with(
            CommitOptions::new()
                .origin(&origin.to_string())
                .commit_msg(&commit_envelope(&origin, message, self.next_op_counter())),
        );
        Ok(())
    }

    /// The change history of this document, oldest first, newest last.
    ///
    /// Powers the `list_history` command / history scrubber: each entry has a
    /// stable change ID, the persisted origin + label, a commit timestamp, and
    /// the authoring peer.
    pub fn history(&self) -> Vec<HistoryEntry> {
        let ids: Vec<loro::ID> = self.doc.oplog_frontiers().iter().collect();
        let mut entries = Vec::new();
        let mut visit = |meta: ChangeMeta| {
            entries.push(history_entry(&meta));
            ControlFlow::Continue(())
        };
        // Traversal order is newest→oldest; reverse for newest-last.
        let _ = self.doc.travel_change_ancestors(&ids, &mut visit);
        entries.reverse();
        entries
    }

    /// Materializes the doc into a typed [`Project`].
    ///
    /// This is the trust boundary for remote ops and loaded snapshots: it
    /// never panics on doc data. Missing keys become defaults, wrong-typed
    /// values become defaults + a warning, tempo is clamped to
    /// [`TEMPO_MIN`]..=[`TEMPO_MAX`] (NaN → [`DEFAULT_TEMPO`]) with a warning,
    /// and a name that is empty/whitespace or longer than [`NAME_MAX_CHARS`]
    /// is defaulted/truncated with a warning. The returned [`Project`]
    /// always satisfies the command-side validity invariants.
    pub fn materialize(&self) -> Materialized {
        let mut warnings = Vec::new();
        let mut project = Project::default();

        let root = match self.doc.get_by_str_path(ROOT_PROJECT) {
            Some(ValueOrContainer::Container(Container::Map(m))) => Some(m),
            Some(other) => {
                warnings.push(format!(
                    "root \"{ROOT_PROJECT}\" is {}, expected a map; using default project",
                    describe(&other)
                ));
                None
            }
            // Root map absent (never written): every key defaults below.
            None => Some(self.doc.get_map(ROOT_PROJECT)),
        };

        let Some(root) = root else {
            return Materialized { project, warnings };
        };

        project.schema_version = read_schema_version(&root, &mut warnings);
        project.name = read_name(&root, &mut warnings);
        project.tempo_bpm = read_tempo(&root, &mut warnings);

        if project.schema_version > SCHEMA_VERSION {
            warnings.push(format!(
                "project.schema_version is {}, newer than supported {SCHEMA_VERSION}",
                project.schema_version
            ));
        }

        Materialized { project, warnings }
    }

    /// Commit options carrying `origin` plus the persisted message envelope.
    ///
    /// For writes that cannot go through [`ProjectDoc::commit`] because the
    /// ops are generated elsewhere (undo/redo), stage these on the doc with
    /// `raw_doc().set_next_commit_options(...)` before the change lands so the
    /// history entry keeps its origin and label.
    pub(crate) fn commit_options(&self, origin: &Origin, message: &str) -> CommitOptions {
        CommitOptions::new()
            .origin(&origin.to_string())
            .commit_msg(&commit_envelope(origin, message, self.next_op_counter()))
    }

    /// The counter this peer's next op will take — unique per commit, used
    /// to make every persisted envelope distinct.
    fn next_op_counter(&self) -> i32 {
        self.doc
            .oplog_vv()
            .get_last(self.doc.peer_id())
            .map(|c| c + 1)
            .unwrap_or(0)
    }

    /// Escape hatch to the underlying [`LoroDoc`].
    ///
    /// For tests (writing invalid data to exercise materialize) and the sync
    /// layer only. Commands must use [`ProjectDoc::commit`], never this.
    pub fn raw_doc(&self) -> &LoroDoc {
        &self.doc
    }
}

/// Builds the persisted commit message envelope `{"origin":"…","msg":"…","c":<counter>}`.
///
/// `c` is the counter the peer's next op takes, making every commit's
/// envelope distinct: Loro merges contiguous same-message changes within
/// its timestamp window when ops are PUSHED onto another doc's store
/// (merge_interval is 0 there), which would partition history differently
/// on each peer and break convergence. `history` parses only
/// `origin`/`msg`, so `c` is invisible in labels.
fn commit_envelope(origin: &Origin, message: &str, counter: i32) -> String {
    serde_json::json!({ "origin": origin.to_string(), "msg": message, "c": counter }).to_string()
}

/// Sets `key = value` guaranteeing the change contains at least one op even
/// when the value is unchanged: Loro skips an `insert` whose value equals the
/// current one, and a change with no ops leaves no history entry — one
/// command must stay one change even when the same command repeats
/// back-to-back. `delete` always emits an op.
pub(crate) fn insert_forcing_op(
    root: &LoroMap,
    key: &str,
    value: impl Into<LoroValue>,
) -> LoroResult<()> {
    root.delete(key)?;
    root.insert(key, value)
}

/// Splits a persisted commit message into `(origin, label)`. Messages that
/// are not RamiWebDAW envelopes pass through with `origin: None`.
fn parse_commit_envelope(raw: &str) -> (Option<Origin>, String) {
    #[derive(Deserialize)]
    struct Envelope {
        origin: Option<String>,
        msg: Option<String>,
    }

    match serde_json::from_str::<Envelope>(raw) {
        Ok(e) if e.origin.is_some() || e.msg.is_some() => (
            e.origin.and_then(|s| s.parse().ok()),
            e.msg.unwrap_or_default(),
        ),
        _ => (None, raw.to_string()),
    }
}

fn history_entry(meta: &ChangeMeta) -> HistoryEntry {
    let (origin, message) = parse_commit_envelope(meta.message.as_deref().unwrap_or(""));
    HistoryEntry {
        id: meta.id.to_string(),
        origin,
        message,
        timestamp: meta.timestamp,
        peer: meta.id.peer,
    }
}

fn describe(voc: &ValueOrContainer) -> String {
    match voc {
        ValueOrContainer::Value(LoroValue::Null) => "null".to_string(),
        ValueOrContainer::Value(LoroValue::Bool(_)) => "a bool".to_string(),
        ValueOrContainer::Value(LoroValue::I64(_) | LoroValue::Double(_)) => "a number".to_string(),
        ValueOrContainer::Value(LoroValue::String(_)) => "a string".to_string(),
        ValueOrContainer::Value(LoroValue::Binary(_)) => "binary data".to_string(),
        ValueOrContainer::Value(LoroValue::List(_)) => "a list".to_string(),
        ValueOrContainer::Value(LoroValue::Map(_)) => "a map".to_string(),
        ValueOrContainer::Value(LoroValue::Container(id)) => {
            format!("a container reference ({id:?})")
        }
        ValueOrContainer::Container(c) => format!("a {:?} container", c.get_type()),
    }
}

fn read_schema_version(root: &LoroMap, warnings: &mut Vec<String>) -> u32 {
    match root.get("schema_version") {
        None => SCHEMA_VERSION,
        Some(ValueOrContainer::Value(LoroValue::I64(v))) if (0..=u32::MAX as i64).contains(&v) => {
            v as u32
        }
        Some(other) => {
            warnings.push(format!(
                "project.schema_version is {}, expected an integer 0..={}; using {SCHEMA_VERSION}",
                describe(&other),
                u32::MAX
            ));
            SCHEMA_VERSION
        }
    }
}

fn read_name(root: &LoroMap, warnings: &mut Vec<String>) -> String {
    let raw = match root.get("name") {
        None => return DEFAULT_NAME.to_string(),
        Some(ValueOrContainer::Value(LoroValue::String(s))) => s.to_string(),
        Some(other) => {
            warnings.push(format!(
                "project.name is {}, expected a string; using \"{DEFAULT_NAME}\"",
                describe(&other)
            ));
            return DEFAULT_NAME.to_string();
        }
    };

    if raw.trim().is_empty() {
        warnings.push(format!(
            "project.name is empty or whitespace; using \"{DEFAULT_NAME}\""
        ));
        return DEFAULT_NAME.to_string();
    }
    let len = raw.chars().count();
    if len > NAME_MAX_CHARS {
        warnings.push(format!(
            "project.name is {len} characters, above {NAME_MAX_CHARS}; truncated"
        ));
        return raw.chars().take(NAME_MAX_CHARS).collect();
    }
    raw
}

fn read_tempo(root: &LoroMap, warnings: &mut Vec<String>) -> f64 {
    let raw = match root.get("tempo_bpm") {
        None => return DEFAULT_TEMPO,
        Some(ValueOrContainer::Value(LoroValue::Double(v))) => v,
        Some(ValueOrContainer::Value(LoroValue::I64(v))) => v as f64,
        Some(other) => {
            warnings.push(format!(
                "project.tempo_bpm is {}, expected a number; using {DEFAULT_TEMPO}",
                describe(&other)
            ));
            return DEFAULT_TEMPO;
        }
    };

    if raw.is_nan() {
        warnings.push(format!("project.tempo_bpm is NaN; using {DEFAULT_TEMPO}"));
        DEFAULT_TEMPO
    } else if raw < TEMPO_MIN {
        warnings.push(format!(
            "project.tempo_bpm is {raw}, below {TEMPO_MIN}; clamped to {TEMPO_MIN}"
        ));
        TEMPO_MIN
    } else if raw > TEMPO_MAX {
        warnings.push(format!(
            "project.tempo_bpm is {raw}, above {TEMPO_MAX}; clamped to {TEMPO_MAX}"
        ));
        TEMPO_MAX
    } else {
        raw
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::DEFAULT_NAME;

    fn garbage_project_doc() -> (ProjectDoc, Project) {
        let raw = LoroDoc::new();
        raw.get_list(ROOT_PROJECT)
            .insert(0, "not a project")
            .expect("write garbage");
        raw.commit();
        let bytes = raw.export(ExportMode::snapshot()).expect("export");
        (
            ProjectDoc::from_snapshot(&bytes).expect("import"),
            Project::default(),
        )
    }

    #[test]
    fn materialize_defaults_on_new() {
        let doc = ProjectDoc::new();
        let m = doc.materialize();
        assert_eq!(m.project, Project::default());
        assert!(
            m.warnings.is_empty(),
            "unexpected warnings: {:?}",
            m.warnings
        );
    }

    #[test]
    fn commit_persists_origin_and_message() {
        let doc = ProjectDoc::new();
        let peer = doc.peer_id();

        doc.commit(
            Origin::Agent("bot-1".to_string()),
            "Set tempo to 99",
            |root| root.insert("tempo_bpm", 99.0_f64),
        )
        .expect("commit");

        let doc = ProjectDoc::from_snapshot(&doc.snapshot().expect("export")).expect("round-trip");
        let history = doc.history();

        assert_eq!(history.len(), 2, "history: {history:?}");
        assert_eq!(history[0].message, "New project");
        assert_eq!(history[0].origin, Some(Origin::User(peer.to_string())));
        assert_eq!(history[0].peer, peer);
        assert_eq!(history[1].message, "Set tempo to 99");
        assert_eq!(history[1].origin, Some(Origin::Agent("bot-1".to_string())));
        assert_eq!(history[1].peer, peer);
        assert!(history[0].timestamp > 0);
    }

    #[test]
    fn materialize_clamps_tempo() {
        for (raw, want) in [
            (10.0, TEMPO_MIN),
            (500.0, TEMPO_MAX),
            (f64::INFINITY, TEMPO_MAX),
            (f64::NEG_INFINITY, TEMPO_MIN),
        ] {
            let doc = ProjectDoc::new();
            doc.raw_doc()
                .get_map(ROOT_PROJECT)
                .insert("tempo_bpm", raw)
                .expect("write garbage");
            doc.raw_doc().commit();
            let m = doc.materialize();
            assert_eq!(m.project.tempo_bpm, want, "raw={raw}");
            assert_eq!(m.warnings.len(), 1, "raw={raw}: {:?}", m.warnings);
        }

        let doc = ProjectDoc::new();
        doc.raw_doc()
            .get_map(ROOT_PROJECT)
            .insert("tempo_bpm", f64::NAN)
            .expect("write garbage");
        doc.raw_doc().commit();
        let m = doc.materialize();
        assert_eq!(m.project.tempo_bpm, DEFAULT_TEMPO);
        assert!(!m.warnings.is_empty());
    }

    #[test]
    fn materialize_survives_wrong_types() {
        // tempo_bpm as string / bool / null / map / list
        for (bad, tag) in [
            (LoroValue::String("fast".into()), "string"),
            (LoroValue::Bool(true), "bool"),
            (LoroValue::Null, "null"),
            (LoroValue::List(vec![1.0_f64.into()].into()), "list"),
            (LoroValue::Map(Default::default()), "map"),
        ] {
            let doc = ProjectDoc::new();
            doc.raw_doc()
                .get_map(ROOT_PROJECT)
                .insert("tempo_bpm", bad)
                .expect("write garbage");
            doc.raw_doc().commit();
            let m = doc.materialize();
            assert_eq!(m.project.tempo_bpm, DEFAULT_TEMPO, "tag={tag}");
            assert_eq!(m.warnings.len(), 1, "tag={tag}: {:?}", m.warnings);
        }

        // tempo_bpm as a container
        let doc = ProjectDoc::new();
        doc.raw_doc()
            .get_map(ROOT_PROJECT)
            .insert_container("tempo_bpm", LoroMap::new())
            .expect("write garbage");
        doc.raw_doc().commit();
        let m = doc.materialize();
        assert_eq!(m.project.tempo_bpm, DEFAULT_TEMPO);
        assert_eq!(m.warnings.len(), 1);

        // name not a string
        let doc = ProjectDoc::new();
        doc.raw_doc()
            .get_map(ROOT_PROJECT)
            .insert("name", 42_i64)
            .expect("write garbage");
        doc.raw_doc().commit();
        let m = doc.materialize();
        assert_eq!(m.project.name, DEFAULT_NAME);
        assert_eq!(m.warnings.len(), 1);

        // schema_version not a valid u32
        for bad in [
            LoroValue::String("one".into()),
            LoroValue::I64(-1),
            LoroValue::Bool(true),
        ] {
            let doc = ProjectDoc::new();
            doc.raw_doc()
                .get_map(ROOT_PROJECT)
                .insert("schema_version", bad)
                .expect("write garbage");
            doc.raw_doc().commit();
            let m = doc.materialize();
            assert_eq!(m.project.schema_version, SCHEMA_VERSION);
            assert_eq!(m.warnings.len(), 1);
        }

        // "project" itself is not a map
        let (doc, want) = garbage_project_doc();
        let m = doc.materialize();
        assert_eq!(m.project, want);
        assert!(
            m.warnings.iter().any(|w| w.contains(ROOT_PROJECT)),
            "warnings: {:?}",
            m.warnings
        );

        // random bytes fail to load without panic
        assert!(ProjectDoc::from_snapshot(&[0xde, 0xad, 0xbe, 0xef]).is_err());
        assert!(ProjectDoc::from_snapshot(&[]).is_err());
    }

    #[test]
    fn origin_display_and_parse() {
        for (origin, s) in [
            (Origin::User("p1".to_string()), "user:p1"),
            (Origin::Agent("a b".to_string()), "agent:a b"),
        ] {
            assert_eq!(origin.to_string(), s);
            assert_eq!(s.parse::<Origin>(), Ok(origin));
        }
        for bad in ["user", ":x", "system:x", "userx", "agent"] {
            assert!(bad.parse::<Origin>().is_err(), "bad={bad}");
        }
    }

    #[test]
    fn history_passes_through_foreign_messages() {
        let doc = ProjectDoc::new();
        doc.raw_doc()
            .get_map(ROOT_PROJECT)
            .insert("name", "X")
            .expect("write");
        doc.raw_doc()
            .commit_with(CommitOptions::new().commit_msg("plain label"));
        let last = doc.history().last().expect("entry").clone();
        assert_eq!(last.origin, None);
        assert_eq!(last.message, "plain label");
    }
}
