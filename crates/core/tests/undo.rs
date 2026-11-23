//! C-98 regression tests: a `begin_tx`/`end_tx` group whose ops end where
//! they began still records one grouped undo item whose inverse is empty —
//! popping it consumes the item but generates no ops. `undo`/`redo` must
//! keep popping past such "phantom" steps instead of reporting
//! `undone:false` while a real step remains (proptest regression:
//! `Tx([SetKey{root:"C",scale:"dorian"}, SetKey{root:"C",scale:"minor"}])`,
//! C minor being the default key).

use rdaw_core::{Command, Core, NewNote, Origin, Query, DEFAULT_TEMPO};
use serde_json::json;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

fn user_a() -> Origin {
    Origin::User("peer-a".to_string())
}

fn user_b() -> Origin {
    Origin::User("peer-b".to_string())
}

/// One full exchange: `x` sends what `y` is missing, then `y` sends
/// what `x` is missing — both peers converge.
fn sync(x: &mut Core, y: &mut Core) {
    let for_y = x.export_updates(&y.version()).expect("export x");
    y.import_remote(&for_y).expect("import into y");
    let for_x = y.export_updates(&x.version()).expect("export y");
    x.import_remote(&for_x).expect("import into x");
}

fn set_key(core: &mut Core, root: &str, scale: &str) {
    core.dispatch(
        Command::SetKey {
            root: root.to_string(),
            scale: scale.to_string(),
        },
        user(),
    )
    .expect("set_key");
}

/// The proptest-found sequence verbatim: a net-zero tx sits between two
/// real steps, so one Ctrl+Z must cross the phantom and still land on a
/// real undo.
#[test]
fn undo_skips_net_zero_tx() {
    let mut core = Core::new_empty();
    let start = core.project();

    core.dispatch(Command::SetTempo { bpm: 100.0 }, user())
        .expect("set_tempo 100");
    core.dispatch(
        Command::BeginTx {
            label: "key wander".to_string(),
        },
        user(),
    )
    .expect("begin_tx");
    set_key(&mut core, "C", "dorian");
    set_key(&mut core, "C", "minor");
    core.dispatch(Command::EndTx {}, user()).expect("end_tx");
    core.dispatch(Command::SetTempo { bpm: 120.0 }, user())
        .expect("set_tempo 120");

    // First undo: the real `set_tempo 120` step.
    let r = core.dispatch(Command::Undo {}, user()).expect("undo");
    assert_eq!(r.value["undone"], json!(true));
    assert_eq!(core.project().tempo_bpm, 100.0);

    // Second undo: the phantom tx item is consumed silently and the
    // `set_tempo 100` step beneath it is undone in the same call.
    let r = core.dispatch(Command::Undo {}, user()).expect("undo");
    assert_eq!(r.value["undone"], json!(true));
    assert_eq!(core.project().tempo_bpm, DEFAULT_TEMPO);
    assert_eq!(core.project(), start, "all real steps undone");

    // Stack is drained exactly.
    let r = core.dispatch(Command::Undo {}, user()).expect("undo");
    assert_eq!(r.value["undone"], json!(false));

    // The phantom never lands on the redo stack: exactly the two real
    // steps come back, nothing more.
    let r = core.dispatch(Command::Redo {}, user()).expect("redo");
    assert_eq!(r.value["redone"], json!(true));
    assert_eq!(core.project().tempo_bpm, 100.0);
    let r = core.dispatch(Command::Redo {}, user()).expect("redo");
    assert_eq!(r.value["redone"], json!(true));
    assert_eq!(core.project().tempo_bpm, 120.0);
    let r = core.dispatch(Command::Redo {}, user()).expect("redo");
    assert_eq!(r.value["redone"], json!(false));
}

/// A lone net-zero tx is still one consumed item: `undo` reports
/// `undone:false` (nothing changed) and drains the phantom, so the stack
/// does not ping-pong or linger.
#[test]
fn net_zero_tx_alone_is_drained() {
    let mut core = Core::new_empty();
    let start = core.project();

    core.dispatch(
        Command::BeginTx {
            label: "key wander".to_string(),
        },
        user(),
    )
    .expect("begin_tx");
    set_key(&mut core, "C", "dorian");
    set_key(&mut core, "C", "minor");
    core.dispatch(Command::EndTx {}, user()).expect("end_tx");
    assert_eq!(core.project(), start, "net-zero tx changed nothing");

    let r = core.dispatch(Command::Undo {}, user()).expect("undo");
    assert_eq!(r.value["undone"], json!(false));
    assert_eq!(core.project(), start, "phantom undo changed nothing");

    // The item was consumed, not restored: the stack is empty now and
    // redo has nothing either.
    let r = core.dispatch(Command::Undo {}, user()).expect("undo");
    assert_eq!(r.value["undone"], json!(false));
    let r = core.dispatch(Command::Redo {}, user()).expect("redo");
    assert_eq!(r.value["redone"], json!(false));
}

// C-277 / M15-4: multiplayer undo — a peer's undo/redo reverts only its
// own ops. Synced remote edits are untouched and never enter the local
// undo stack. `b` is a fork of `a` (new Loro peer id, same history), so
// both start from the seeded default project.

/// A edits the tempo and B the key — different fields. A's undo must
/// revert only the tempo on both peers after resync; B's key stays.
#[test]
fn undo_reverts_only_local_ops_after_sync() {
    let mut a = Core::new();
    let mut b = a.fork();
    let start_tempo = a.project().tempo_bpm;

    a.dispatch(Command::SetTempo { bpm: 100.0 }, user_a())
        .expect("a set_tempo");
    b.dispatch(
        Command::SetKey {
            root: "A".to_string(),
            scale: "major".to_string(),
        },
        user_b(),
    )
    .expect("b set_key");

    sync(&mut a, &mut b);
    assert_eq!(a.project(), b.project(), "converged after first sync");
    assert_eq!(a.project().tempo_bpm, 100.0);
    assert_eq!(a.project().key.root, "A");
    assert_eq!(a.project().key.scale, "major");

    let r = a.dispatch(Command::Undo {}, user_a()).expect("a undo");
    assert_eq!(r.value["undone"], json!(true));
    // Locally already: tempo reverted, B's key untouched.
    assert_eq!(a.project().tempo_bpm, start_tempo);
    assert_eq!(a.project().key.root, "A");

    sync(&mut a, &mut b);
    for core in [&a, &b] {
        assert_eq!(core.project().tempo_bpm, start_tempo);
        assert_eq!(core.project().key.root, "A");
        assert_eq!(core.project().key.scale, "major");
    }
    assert_eq!(a.project(), b.project(), "converged after undo");

    // Redo is local-scoped the same way: tempo returns to 100 on both
    // peers, B's key still untouched.
    let r = a.dispatch(Command::Redo {}, user_a()).expect("a redo");
    assert_eq!(r.value["redone"], json!(true));
    sync(&mut a, &mut b);
    for core in [&a, &b] {
        assert_eq!(core.project().tempo_bpm, 100.0);
        assert_eq!(core.project().key.root, "A");
        assert_eq!(core.project().key.scale, "major");
    }
    assert_eq!(a.project(), b.project(), "converged after redo");
}

/// Ops that arrive over sync are remote: they must not join this peer's
/// undo stack. A peer that only imported edits has nothing to undo, and
/// `undo` is a no-op that leaves the remote edits in place.
#[test]
fn remote_ops_never_enter_local_undo_stack() {
    let mut a = Core::new();
    let mut b = a.fork();

    b.dispatch(Command::SetTempo { bpm: 120.0 }, user_b())
        .expect("b set_tempo");
    b.dispatch(
        Command::SetKey {
            root: "E".to_string(),
            scale: "dorian".to_string(),
        },
        user_b(),
    )
    .expect("b set_key");
    assert_eq!(b.undo_count(), 2, "b recorded its own edits");

    sync(&mut a, &mut b);

    // A never edited: importing B's ops pushed nothing onto A's stack.
    assert_eq!(a.undo_count(), 0, "remote ops must not be undoable locally");
    let h = a
        .query(Query::UndoHistory { limit: None })
        .expect("undo_history");
    assert_eq!(h["can_undo"], json!(false), "{h}");
    assert!(h["undo"].as_array().expect("undo labels").is_empty(), "{h}");

    // Empty-stack undo reports undone:false (existing behaviour) and
    // changes nothing — B's edits stay.
    let r = a.dispatch(Command::Undo {}, user_a()).expect("a undo");
    assert_eq!(r.value["undone"], json!(false));
    assert!(!r.changed);
    assert_eq!(a.project().tempo_bpm, 120.0);
    assert_eq!(a.project().key.root, "E");
    assert_eq!(a.project().key.scale, "dorian");
}

/// A and B append different notes to the SAME pattern. A's undo removes
/// only A's note — B's note survives on both peers after resync.
#[test]
fn undo_interleaved_with_remote_edit_same_track() {
    let mut a = Core::new();
    let mut b = a.fork();
    let pattern = a
        .project()
        .patterns
        .keys()
        .next()
        .expect("starter pattern")
        .clone();
    let notes = |core: &Core| core.project().patterns[&pattern].notes.clone();

    let note = |key: u64, start: u64| NewNote {
        key,
        start,
        len: 240,
        vel: None,
        detune: None,
    };
    a.dispatch(
        Command::AddNotes {
            pattern: pattern.clone(),
            notes: vec![note(36, 0)],
        },
        user_a(),
    )
    .expect("a add_notes");

    sync(&mut a, &mut b);

    b.dispatch(
        Command::AddNotes {
            pattern: pattern.clone(),
            notes: vec![note(38, 960)],
        },
        user_b(),
    )
    .expect("b add_notes");

    sync(&mut a, &mut b);
    assert_eq!(notes(&a).len(), 2);
    assert_eq!(notes(&a), notes(&b), "converged notes");

    let r = a.dispatch(Command::Undo {}, user_a()).expect("a undo");
    assert_eq!(r.value["undone"], json!(true));

    sync(&mut a, &mut b);
    for core in [&a, &b] {
        let ns = notes(core);
        assert_eq!(ns.len(), 1, "only b's note remains");
        assert_eq!(ns[0].key, 38);
        assert_eq!(ns[0].start, 960);
    }
    assert_eq!(a.project(), b.project(), "converged after undo");
}
