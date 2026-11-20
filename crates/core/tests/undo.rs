//! C-98 regression tests: a `begin_tx`/`end_tx` group whose ops end where
//! they began still records one grouped undo item whose inverse is empty —
//! popping it consumes the item but generates no ops. `undo`/`redo` must
//! keep popping past such "phantom" steps instead of reporting
//! `undone:false` while a real step remains (proptest regression:
//! `Tx([SetKey{root:"C",scale:"dorian"}, SetKey{root:"C",scale:"minor"}])`,
//! C minor being the default key).

use rdaw_core::{Command, Core, Origin, DEFAULT_TEMPO};
use serde_json::json;

fn user() -> Origin {
    Origin::User("test-user".to_string())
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
