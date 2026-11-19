//! M0 data-safety property tests (docs/milestones.md, M0 done-when).
//!
//! Everything here goes through the public API only — `Core`, `Command`,
//! `Query`, `ProjectDoc`. `ProjectDoc::raw_doc()` is used solely to build
//! the "garbage ops" peer doc that a malicious/buggy remote could send.

use std::collections::BTreeMap;

use loro::{ExportMode, LoroDoc, LoroMap};
use proptest::prelude::*;
use rdaw_core::{
    Command, Core, Origin, Project, ProjectDoc, Query, NAME_MAX_CHARS, TEMPO_MAX, TEMPO_MIN,
};
use serde_json::Value;
use tempfile::TempDir;

fn cfg() -> ProptestConfig {
    ProptestConfig {
        cases: 64,
        ..ProptestConfig::default()
    }
}

fn user() -> Origin {
    Origin::User("prop".to_string())
}

/// One step in a random command sequence: either a single command, or a
/// `begin_tx` … commands … `end_tx` block (the "pair" the brief asks for).
#[derive(Debug, Clone)]
enum Step {
    Cmd(Command),
    Tx(Vec<Command>),
}

/// `set_tempo` with ANY f64 (incl. NaN/inf/out-of-range) or `rename_project`
/// with ANY string (incl. empty/whitespace/long/unicode). Invalid inputs just
/// make `dispatch` return `Err`; the caller ignores failures.
fn arb_mutation() -> impl Strategy<Value = Command> {
    prop_oneof![
        any::<f64>().prop_map(|bpm| Command::SetTempo { bpm }),
        any::<String>().prop_map(|name| Command::RenameProject { name }),
    ]
}

/// Full sequence space: mutations, undo, redo, and tx pairs.
fn arb_step() -> impl Strategy<Value = Step> {
    prop_oneof![
        5 => arb_mutation().prop_map(Step::Cmd),
        1 => Just(Step::Cmd(Command::Undo {})),
        1 => Just(Step::Cmd(Command::Redo {})),
        2 => prop::collection::vec(arb_mutation(), 0..6).prop_map(Step::Tx),
    ]
}

/// Mutations and tx pairs only — no bare undo/redo, so the number of undo
/// steps applied is exact (needed by `undo_round_trip`).
fn arb_undoable_step() -> impl Strategy<Value = Step> {
    prop_oneof![
        4 => arb_mutation().prop_map(Step::Cmd),
        1 => prop::collection::vec(arb_mutation(), 0..4).prop_map(Step::Tx),
    ]
}

/// Applies `steps` to `core`, ignoring `Err` results (invalid commands write
/// nothing). Returns the number of undo steps consumed: one per successful
/// undoable command, and one per tx that produced at least one commit.
fn apply(core: &mut Core, steps: &[Step]) -> usize {
    let mut undo_steps = 0;
    for step in steps {
        match step {
            Step::Cmd(cmd) => {
                if core.dispatch(cmd.clone(), user()).is_ok() && cmd.undoable() {
                    undo_steps += 1;
                }
            }
            Step::Tx(inner) => {
                if core
                    .dispatch(
                        Command::BeginTx {
                            label: "prop tx".to_string(),
                        },
                        user(),
                    )
                    .is_err()
                {
                    continue;
                }
                let mut any = false;
                for cmd in inner {
                    if core.dispatch(cmd.clone(), user()).is_ok() && cmd.undoable() {
                        any = true;
                    }
                }
                core.dispatch(Command::EndTx {}, user()).ok();
                if any {
                    undo_steps += 1;
                }
            }
        }
    }
    undo_steps
}

/// `list_history` output as an id→entry map: a *set* of changes, so peers
/// can be compared regardless of merge order.
fn history_set(core: &mut Core) -> BTreeMap<String, Value> {
    let r = core
        .dispatch(Command::ListHistory { limit: Some(1000) }, user())
        .expect("list_history");
    r.value["entries"]
        .as_array()
        .expect("entries array")
        .iter()
        .map(|e| (e["id"].as_str().expect("id").to_string(), e.clone()))
        .collect()
}

fn fresh_peer(other: &Core) -> Core {
    let mut core = Core::new();
    // Random u64 peer ids; collision is ~impossible, but never rely on it.
    while core.peer_id() == other.peer_id() {
        core = Core::new();
    }
    core
}

fn assert_valid_project(p: &Project) {
    assert!(
        (TEMPO_MIN..=TEMPO_MAX).contains(&p.tempo_bpm),
        "tempo out of range: {}",
        p.tempo_bpm
    );
    assert!(!p.name.trim().is_empty(), "name must be non-empty");
    assert!(
        p.name.chars().count() <= NAME_MAX_CHARS,
        "name too long: {} chars",
        p.name.chars().count()
    );
}

/// Kinds of garbage a remote peer can write into the project schema.
#[derive(Debug, Clone)]
enum Garbage {
    TempoString,
    TempoNan,
    TempoNeg,
    TempoHuge,
    TempoMissing,
    NameNumber,
    NameEmpty,
    NameHuge,
    TempoContainer,
    SchemaBad,
    UnknownKey,
    NoProject,
    ProjectNotMap,
}

fn arb_garbage() -> impl Strategy<Value = Garbage> {
    prop_oneof![
        Just(Garbage::TempoString),
        Just(Garbage::TempoNan),
        Just(Garbage::TempoNeg),
        Just(Garbage::TempoHuge),
        Just(Garbage::TempoMissing),
        Just(Garbage::NameNumber),
        Just(Garbage::NameEmpty),
        Just(Garbage::NameHuge),
        Just(Garbage::TempoContainer),
        Just(Garbage::SchemaBad),
        Just(Garbage::UnknownKey),
        Just(Garbage::NoProject),
        Just(Garbage::ProjectNotMap),
    ]
}

/// Whether this garbage kind must produce at least one materialize warning.
/// (Missing keys fall back silently and unknown keys are ignored by design.)
fn warns(g: &Garbage) -> bool {
    !matches!(
        g,
        Garbage::TempoMissing | Garbage::UnknownKey | Garbage::NoProject | Garbage::ProjectNotMap
    )
}

/// Builds a Loro update blob containing ops a hostile peer could send.
///
/// For value-level garbage we make the peer *import the target doc first* so
/// its bad writes causally follow ours and deterministically win the map
/// merge, whatever the random peer ids are.
fn garbage_updates(core: &Core, g: &Garbage) -> Vec<u8> {
    match g {
        Garbage::ProjectNotMap => {
            // A doc whose "project" root is a LIST, not a map.
            let peer = LoroDoc::new();
            peer.get_list("project")
                .insert(0, "not a project")
                .expect("write garbage");
            peer.commit();
            peer.export(ExportMode::all_updates())
                .expect("export garbage")
        }
        Garbage::NoProject => {
            // A doc that only writes to an unrelated root container.
            let peer = LoroDoc::new();
            peer.get_text("notes").insert(0, "hi").expect("write");
            peer.commit();
            peer.export(ExportMode::all_updates())
                .expect("export garbage")
        }
        _ => {
            let peer = ProjectDoc::new();
            peer.import_updates(&core.export_updates(&[]).expect("export"))
                .expect("peer imports target doc");
            let root = peer.raw_doc().get_map("project");
            match g {
                Garbage::TempoString => root.insert("tempo_bpm", "fast").unwrap(),
                Garbage::TempoNan => root.insert("tempo_bpm", f64::NAN).unwrap(),
                Garbage::TempoNeg => root.insert("tempo_bpm", -5.0).unwrap(),
                Garbage::TempoHuge => root.insert("tempo_bpm", 1e9).unwrap(),
                Garbage::TempoMissing => root.delete("tempo_bpm").unwrap(),
                Garbage::NameNumber => root.insert("name", 42_i64).unwrap(),
                Garbage::NameEmpty => root.insert("name", "").unwrap(),
                Garbage::NameHuge => root.insert("name", "x".repeat(10 * 1024)).unwrap(),
                Garbage::TempoContainer => {
                    root.insert_container("tempo_bpm", LoroMap::new()).unwrap();
                }
                Garbage::SchemaBad => root.insert("schema_version", "one").unwrap(),
                Garbage::UnknownKey => root.insert("mystery_field", "???").unwrap(),
                Garbage::NoProject | Garbage::ProjectNotMap => unreachable!(),
            }
            peer.raw_doc().commit();
            peer.export_updates(&core.version())
                .expect("export garbage")
        }
    }
}

proptest! {
    #![proptest_config(cfg())]

    /// N applied commands, undo N times → starting project; redo N times →
    /// the end project. Undo/redo leave history append-only.
    #[test]
    fn undo_round_trip(seq in prop::collection::vec(arb_undoable_step(), 0..15)) {
        let mut core = Core::new();
        let start = core.project();
        let steps = apply(&mut core, &seq);
        let end = core.project();

        for i in 0..steps {
            let r = core.dispatch(Command::Undo {}, user()).expect("undo");
            prop_assert!(r.value["undone"] == serde_json::json!(true), "undo #{} of {}", i, steps);
        }
        prop_assert_eq!(core.project(), start, "undoing all steps must restore the start");
        // The undo stack is drained exactly: the next undo is a no-op.
        let r = core.dispatch(Command::Undo {}, user()).expect("undo");
        prop_assert!(r.value["undone"] == serde_json::json!(false));

        for i in 0..steps {
            let r = core.dispatch(Command::Redo {}, user()).expect("redo");
            prop_assert!(r.value["redone"] == serde_json::json!(true), "redo #{} of {}", i, steps);
        }
        prop_assert_eq!(core.project(), end, "redoing all steps must restore the end");
    }

    /// save_project → open_project in a new Core preserves both the
    /// materialized project and the full change history.
    #[test]
    fn save_load_round_trip(seq in prop::collection::vec(arb_step(), 0..15)) {
        let mut core = Core::new();
        apply(&mut core, &seq);

        let tmp = TempDir::new().expect("tempdir");
        let dir = tmp.path().join("song");
        let dir_s = dir.to_string_lossy().into_owned();
        core.dispatch(
            Command::SaveProject {
                path: Some(dir_s.clone()),
            },
            user(),
        )
        .expect("save_project");

        let mut loaded = Core::new();
        loaded
            .dispatch(Command::OpenProject { path: dir_s }, user())
            .expect("open_project");

        prop_assert_eq!(loaded.project(), core.project());
        prop_assert_eq!(history_set(&mut loaded), history_set(&mut core));
    }

    /// Two peers (distinct peer ids) edit concurrently, then exchange
    /// version vectors + update blobs both ways → identical projects and
    /// identical history sets. The import order must not matter: a forked
    /// copy of the same pair replays the exchange in the opposite order.
    #[test]
    fn two_peers_converge(
        seq_a in prop::collection::vec(arb_step(), 0..15),
        seq_b in prop::collection::vec(arb_step(), 0..15),
    ) {
        let mut a = Core::new();
        let mut b = fresh_peer(&a);
        apply(&mut a, &seq_a);
        apply(&mut b, &seq_b);

        let va = a.version();
        let vb = b.version();
        let to_b = a.export_updates(&vb).expect("export a->b");
        let to_a = b.export_updates(&va).expect("export b->a");

        // Forks replay the same pre-exchange state in the opposite order.
        let mut a2 = a.fork();
        let mut b2 = b.fork();

        // Order 1: a receives b's ops first.
        prop_assert!(a.import_remote(&to_a).expect("a imports"));
        prop_assert!(b.import_remote(&to_b).expect("b imports"));
        // Order 2: b receives a's ops first.
        prop_assert!(b2.import_remote(&to_b).expect("b2 imports"));
        prop_assert!(a2.import_remote(&to_a).expect("a2 imports"));

        let p = a.project();
        prop_assert_eq!(b.project(), p.clone());
        prop_assert_eq!(a2.project(), p.clone());
        prop_assert_eq!(b2.project(), p.clone());

        let h = history_set(&mut a);
        prop_assert_eq!(history_set(&mut b), h.clone());
        prop_assert_eq!(history_set(&mut a2), h.clone());
        prop_assert_eq!(history_set(&mut b2), h);
    }

    /// Fork a Core, edit both sides, merge fork→orig then orig→fork: the
    /// merged project stays valid and both sides converge to it.
    #[test]
    fn fork_edit_both_merge_valid(
        seq_orig in prop::collection::vec(arb_step(), 0..15),
        seq_fork in prop::collection::vec(arb_step(), 0..15),
    ) {
        let mut orig = Core::new();
        let mut f = orig.fork();
        while f.peer_id() == orig.peer_id() {
            f = orig.fork();
        }
        prop_assert_ne!(orig.peer_id(), f.peer_id(), "fork must get a new peer id");

        // The oplog both sides share at fork time (each side's own base).
        let v_base_orig = orig.version();
        let v_base_f = f.version();
        apply(&mut orig, &seq_orig);
        let orig_added = orig.version() != v_base_orig;
        apply(&mut f, &seq_fork);
        let fork_added = f.version() != v_base_f;

        let v_orig = orig.version();
        let v_f = f.version();

        // Merge the fork's edits into the original — `changed` iff the fork
        // actually wrote ops beyond the base (empty sequences legitimately
        // export an empty update blob).
        let fork_ops = f.export_updates(&v_orig).expect("export fork");
        prop_assert_eq!(
            orig.import_remote(&fork_ops).expect("orig imports fork"),
            fork_added,
            "import must report changed iff the fork had new ops"
        );
        let merged = orig.project();
        assert_valid_project(&merged);

        // Merge back the other way: both sides end up identical.
        let orig_ops = orig.export_updates(&v_f).expect("export orig");
        prop_assert_eq!(
            f.import_remote(&orig_ops).expect("fork imports orig"),
            orig_added,
            "import must report changed iff orig had new ops"
        );
        prop_assert_eq!(f.project(), merged);
        prop_assert_eq!(history_set(&mut f), history_set(&mut orig));
    }

    /// (a) Random bytes into import_remote → Err, no panic, project
    /// untouched. (b) Real Loro ops carrying schema-breaking values → Ok,
    /// and materialize still yields a valid project (with warnings where
    /// the bad value is observable).
    #[test]
    fn garbage_ops_survive(
        bytes in prop::collection::vec(any::<u8>(), 0..512),
        g in arb_garbage(),
    ) {
        let mut core = Core::new();
        core.dispatch(Command::SetTempo { bpm: 150.0 }, user()).unwrap();
        core.dispatch(
            Command::RenameProject {
                name: "Base".to_string(),
            },
            user(),
        )
        .unwrap();
        let before = core.project();
        let v_before = core.version();

        prop_assert!(core.import_remote(&bytes).is_err(), "random bytes must be rejected");
        prop_assert_eq!(core.project(), before, "rejected blob must not change the project");
        prop_assert_eq!(core.version(), v_before, "rejected blob must not change the oplog");

        let blob = garbage_updates(&core, &g);
        prop_assert!(core.import_remote(&blob).expect("import garbage ops"), "blob must add ops");
        let p = core.project();
        assert_valid_project(&p);

        if warns(&g) {
            let ctx = core.query(Query::GetContext {}).expect("get_context");
            let w = ctx["warnings"].as_array().expect("warnings array");
            prop_assert!(!w.is_empty(), "garbage {:?} must produce materialize warnings", g);
        }
    }

    /// Every successful undoable command adds exactly one history entry —
    /// including the identical command twice in a row (Loro must not merge
    /// back-to-back commits into one change).
    #[test]
    fn history_counts_each_command(
        seq in prop::collection::vec(arb_mutation(), 0..20),
    ) {
        let mut core = Core::new();
        let mut ok = 0usize;
        for cmd in &seq {
            if core.dispatch(cmd.clone(), user()).is_ok() {
                ok += 1;
            }
        }
        // Same command back-to-back still counts as two entries.
        core.dispatch(Command::SetTempo { bpm: 100.0 }, user())
            .expect("set_tempo");
        core.dispatch(Command::SetTempo { bpm: 100.0 }, user())
            .expect("set_tempo again");
        ok += 2;

        let entries = history_set(&mut core);
        prop_assert_eq!(entries.len(), 1 + ok, "history = \"New project\" + one entry per command");
    }
}
