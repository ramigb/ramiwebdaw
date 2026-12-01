//! The performance layer (docs/ideas/player-plan.md): `set_performance`
//! stores per-note gestures over the written notes, validates like every
//! command, and materialize treats stored gestures as untrusted.

use loro::{LoroMap, ValueOrContainer};
use rdaw_core::{Command, Core, NewNote, NoteGestures, NotePerformance, Origin, Vibrato};
use serde_json::json;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

/// A core with one instrument track, one pattern and three notes.
fn setup() -> (Core, String, Vec<String>) {
    let mut core = Core::new();
    let track = core
        .dispatch(
            Command::AddTrack {
                kind: "instrument".into(),
                instrument_preset: None,
                name: None,
                index: None,
            },
            user(),
        )
        .unwrap()
        .value["track_id"]
        .as_str()
        .unwrap()
        .to_string();
    let pat = core
        .dispatch(
            Command::CreatePattern {
                track,
                name: None,
                length_ticks: None,
            },
            user(),
        )
        .unwrap()
        .value["pattern_id"]
        .as_str()
        .unwrap()
        .to_string();
    let notes = (0..3)
        .map(|i| NewNote {
            key: 60 + i,
            start: i * 960,
            len: 960,
            vel: None,
            detune: None,
        })
        .collect();
    let ids = core
        .dispatch(
            Command::AddNotes {
                pattern: pat.clone(),
                notes,
            },
            user(),
        )
        .unwrap()
        .value["note_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    (core, pat, ids)
}

fn scoop() -> NotePerformance {
    NotePerformance {
        shift_ms: 12.0,
        gate: Some(0.9),
        bend: vec![[0.0, -80.0], [90.0, 0.0]],
        vibrato: Some(Vibrato {
            delay_ms: 200.0,
            ramp_ms: 300.0,
            rate_hz: 5.5,
            depth_cents: 20.0,
            rate_end_hz: None,
        }),
        expr: vec![[0.0, 0.6], [500.0, 1.0]],
    }
}

fn set(
    core: &mut Core,
    pat: &str,
    notes: Vec<NoteGestures>,
    on: Option<bool>,
) -> serde_json::Value {
    core.dispatch(
        Command::SetPerformance {
            pattern: pat.into(),
            notes,
            on,
        },
        user(),
    )
    .map(|r| r.value)
    .unwrap_or_else(|e| json!({ "error": e.to_string() }))
}

#[test]
fn set_performance_stores_gestures_without_touching_notes() {
    let (mut core, pat, ids) = setup();
    let before = core.doc().materialize().project.patterns[&pat]
        .notes
        .clone();
    let r = set(
        &mut core,
        &pat,
        vec![NoteGestures {
            id: ids[1].clone(),
            gestures: Some(scoop()),
        }],
        None,
    );
    assert_eq!(r, json!({ "performed": 1, "on": true }));
    let p = &core.doc().materialize().project.patterns[&pat];
    assert_eq!(p.notes, before, "written notes never change");
    assert!(p.performance.on);
    assert_eq!(p.performance.notes[&ids[1]], scoop());

    // A/B switch, then clear, both undoable.
    assert_eq!(set(&mut core, &pat, vec![], Some(false))["on"], false);
    assert!(
        !core.doc().materialize().project.patterns[&pat]
            .performance
            .on
    );
    let r = set(
        &mut core,
        &pat,
        vec![NoteGestures {
            id: ids[1].clone(),
            gestures: None,
        }],
        None,
    );
    assert_eq!(r["performed"], 0);
    core.dispatch(Command::Undo {}, user()).unwrap();
    let p = &core.doc().materialize().project.patterns[&pat];
    assert_eq!(
        p.performance.notes.len(),
        1,
        "undo restores the cleared gestures"
    );
}

#[test]
fn set_performance_errors_teach_the_fix() {
    let (mut core, pat, ids) = setup();
    let e = set(
        &mut core,
        &pat,
        vec![NoteGestures {
            id: "nope".into(),
            gestures: Some(scoop()),
        }],
        None,
    );
    let msg = e["error"].as_str().unwrap();
    assert!(msg.contains(&ids[0]), "lists valid ids: {msg}");

    let mut bad = scoop();
    bad.shift_ms = 2500.0;
    bad.bend.push([50.0, 9000.0]);
    let e = set(
        &mut core,
        &pat,
        vec![NoteGestures {
            id: ids[0].clone(),
            gestures: Some(bad),
        }],
        None,
    );
    let msg = e["error"].as_str().unwrap();
    assert!(
        msg.contains("−2000–2000") && msg.contains("bend[2]"),
        "{msg}"
    );
    assert!(set(&mut core, &pat, vec![], None)["error"].is_string());
}

#[test]
fn stored_gestures_are_untrusted() {
    let (mut core, pat, ids) = setup();
    set(
        &mut core,
        &pat,
        vec![NoteGestures {
            id: ids[0].clone(),
            gestures: Some(scoop()),
        }],
        None,
    );
    let root = core.doc().raw_doc().get_map("project");
    let Some(ValueOrContainer::Container(loro::Container::Map(pats))) = root.get("patterns") else {
        panic!("patterns map");
    };
    let Some(ValueOrContainer::Container(loro::Container::Map(pm))) = pats.get(&pat) else {
        panic!("pattern map");
    };
    let Some(ValueOrContainer::Container(loro::Container::Map(perf))) = pm.get("perf") else {
        panic!("perf map");
    };
    perf.insert(&ids[1], "{not json").unwrap();
    perf.insert(&ids[2], r#"{"shift_ms":1e9,"bend":[[0,99999]],"gate":-3}"#)
        .unwrap();
    perf.insert("ghost-note", r#"{"shift_ms":5}"#).unwrap();
    let nested = perf.insert_container("x", LoroMap::new()).unwrap();
    nested.insert("a", 1).unwrap();
    core.doc().raw_doc().commit();

    let m = core.doc().materialize();
    let p = &m.project.patterns[&pat].performance;
    assert_eq!(p.notes[&ids[0]], scoop(), "good entries survive");
    assert!(!p.notes.contains_key(&ids[1]), "bad JSON dropped");
    let clamped = &p.notes[&ids[2]];
    assert_eq!(
        (clamped.shift_ms, clamped.gate, clamped.bend[0][1]),
        (2000.0, Some(0.05), 2400.0)
    );
    assert!(
        !p.notes.contains_key("ghost-note"),
        "deleted notes lose their gestures"
    );
    assert!(
        m.warnings.iter().any(|w| w.contains(&ids[1])),
        "{:?}",
        m.warnings
    );
}
