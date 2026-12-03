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
        slur: false,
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
            phrase: None,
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

/// Phrase gestures expand into per-note gestures: scoop on phrase starts,
/// fall on phrase ends (chords included), shift on all; earlier gestures
/// survive and one undo reverts the lot.
#[test]
fn phrase_gestures_expand_merge_and_undo() {
    let mut core = Core::new();
    core.dispatch(Command::SetTempo { bpm: 120.0 }, user())
        .unwrap();
    let track = core
        .dispatch(
            Command::AddTrack {
                kind: "instrument".into(),
                instrument_preset: Some("gm_056".into()),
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
    // Phrase 1: 0, 480. A 960-tick rest. Phrase 2: 1920, then a chord at 2400.
    let notes = [
        (0u64, 480u64),
        (480, 480),
        (1920, 480),
        (2400, 960),
        (2400, 960),
    ]
    .iter()
    .enumerate()
    .map(|(i, &(start, len))| NewNote {
        key: 60 + i as u64,
        start,
        len,
        vel: None,
        detune: None,
    })
    .collect();
    let ids: Vec<String> = serde_json::from_value(
        core.dispatch(
            Command::AddNotes {
                pattern: pat.clone(),
                notes,
            },
            user(),
        )
        .unwrap()
        .value["note_ids"]
            .clone(),
    )
    .unwrap();
    let vib = json!({ "vibrato": { "rate_hz": 6.0, "depth_cents": 30.0 } });
    set(
        &mut core,
        &pat,
        vec![serde_json::from_value(json!({ "id": ids[1], "gestures": vib })).unwrap()],
        None,
    );
    let before = core.doc().materialize().project.patterns[&pat]
        .performance
        .clone();

    let phrase = serde_json::from_value(json!({
        "gestures": [{ "type": "scoop" }, { "type": "fall" }, { "type": "shift", "ms": 18 }]
    }))
    .unwrap();
    let r = core
        .dispatch(
            Command::SetPerformance {
                pattern: pat.clone(),
                notes: vec![],
                on: None,
                phrase: Some(phrase),
            },
            user(),
        )
        .unwrap()
        .value;
    assert_eq!(r["phrase"]["phrases"], 2, "{r}");
    assert_eq!(r["phrase"]["touched"]["scoop"], json!([ids[0], ids[2]]));
    assert_eq!(
        r["phrase"]["touched"]["fall"],
        json!([ids[1], ids[3], ids[4]])
    );
    assert_eq!(r["phrase"]["touched"]["shift"].as_array().unwrap().len(), 5);
    assert!(r.get("warning").is_none(), "GM follows bends: {r}");

    let perf = core.doc().materialize().project.patterns[&pat]
        .performance
        .clone();
    let g1 = &perf.notes[&ids[1]];
    assert_eq!(
        g1.vibrato.map(|v| v.depth_cents),
        Some(30.0),
        "kept vibrato"
    );
    assert_eq!(g1.shift_ms, 18.0);
    // 960 ticks at 120 BPM = 500 ms: fall from 300 ms down 500 cents.
    assert_eq!(
        perf.notes[&ids[3]].bend,
        vec![[300.0, 0.0], [500.0, -500.0]]
    );
    assert_eq!(perf.notes[&ids[0]].bend, vec![[0.0, -80.0], [90.0, 0.0]]);

    core.dispatch(Command::Undo {}, user()).unwrap();
    let undone = core.doc().materialize().project.patterns[&pat]
        .performance
        .clone();
    assert_eq!(undone, before, "one undo reverts the whole phrase call");

    let mut err = |phrase: serde_json::Value| {
        core.dispatch(
            Command::SetPerformance {
                pattern: pat.clone(),
                notes: vec![],
                on: None,
                phrase: Some(serde_json::from_value(phrase).unwrap()),
            },
            user(),
        )
        .unwrap_err()
        .to_string()
    };
    let e = err(json!({ "note_ids": ["nope"], "gestures": [{ "type": "scoop" }] }));
    assert!(e.contains("Valid ids") && e.contains(&ids[0]), "{e}");
    let e =
        err(json!({ "range": { "start": 3000, "end": 3800 }, "gestures": [{ "type": "fall" }] }));
    assert!(e.contains("0, 480, 1920, 2400"), "{e}");
    let e = err(json!({ "gestures": [{ "type": "shift", "ms": 5000 }] }));
    assert!(e.contains("±2000"), "{e}");
}

#[test]
fn phrase_on_a_sampler_warns_bends_are_silent() {
    let (mut core, pat, _) = setup();
    let shift = core
        .dispatch(
            Command::SetPerformance {
                pattern: pat.clone(),
                notes: vec![],
                on: None,
                phrase: Some(
                    serde_json::from_value(json!({ "gestures": [{ "type": "shift", "ms": 20 }] }))
                        .unwrap(),
                ),
            },
            user(),
        )
        .unwrap()
        .value;
    assert!(
        shift.get("warning").is_none(),
        "timing is heard on a sampler: {shift}"
    );
    let r = core
        .dispatch(
            Command::SetPerformance {
                pattern: pat,
                notes: vec![],
                on: None,
                phrase: Some(
                    serde_json::from_value(json!({ "gestures": [{ "type": "fall" }] })).unwrap(),
                ),
            },
            user(),
        )
        .unwrap()
        .value;
    assert!(
        r["warning"].as_str().is_some_and(|w| w.contains("sampler")),
        "{r}"
    );
}

/// `slur` skips each phrase's first note; `slurs` joins a one-note line
/// into its head (bend steps to each pitch) and leaves chords alone.
#[test]
fn slurs_join_a_line_but_not_a_chord() {
    use rdaw_core::phrase::{slurs, Slurred};
    let (mut core, pat, ids) = setup();
    let r = core
        .dispatch(
            Command::SetPerformance {
                pattern: pat.clone(),
                notes: vec![],
                on: Some(true),
                phrase: Some(
                    serde_json::from_value(json!({"gestures":[{"type":"slur"}]})).unwrap(),
                ),
            },
            user(),
        )
        .unwrap()
        .value;
    assert_eq!(
        r["phrase"]["touched"]["slur"],
        json!([ids[1], ids[2]]),
        "{r}"
    );
    let p = core.doc().materialize().project.patterns[&pat].clone();
    let m = slurs(&p, 0.5);
    assert_eq!(m.get(&ids[1]), Some(&Slurred::Absorbed));
    assert_eq!(m.get(&ids[2]), Some(&Slurred::Absorbed));
    let Some(Slurred::Head { len, perf }) = m.get(&ids[0]) else {
        panic!("head missing: {m:?}");
    };
    assert_eq!(*len, 2880);
    assert!(
        perf.bend.contains(&[480.0, 100.0]) && perf.bend.contains(&[960.0, 200.0]),
        "{:?}",
        perf.bend
    );

    let mut flat = p.clone();
    flat.performance.on = false;
    assert!(slurs(&flat, 0.5).is_empty(), "performance off: no slurs");

    core.dispatch(
        Command::AddNotes {
            pattern: pat.clone(),
            notes: vec![NewNote {
                key: 64,
                start: 960,
                len: 960,
                vel: None,
                detune: None,
            }],
        },
        user(),
    )
    .unwrap();
    let chord = core.doc().materialize().project.patterns[&pat].clone();
    assert!(slurs(&chord, 0.5).is_empty(), "a chord breaks the line");
}

/// A style expands into its preset gestures; an empty phrase names the styles.
#[test]
fn phrase_style_expands_into_gestures() {
    let (mut core, pat, ids) = setup();
    let mut call = |phrase: serde_json::Value| {
        core.dispatch(
            Command::SetPerformance {
                pattern: pat.clone(),
                notes: vec![],
                on: None,
                phrase: Some(serde_json::from_value(phrase).unwrap()),
            },
            user(),
        )
        .map(|r| r.value)
        .map_err(|e| e.to_string())
    };
    let r = call(json!({"style": "balkan_clarinet"})).unwrap();
    let t = &r["phrase"]["touched"];
    assert_eq!(t["slur"], json!([ids[1], ids[2]]), "{r}");
    assert_eq!(t["scoop"], json!([ids[0]]));
    assert_eq!(t["fall"], json!([ids[2]]));
    assert_eq!(t["vibrato"].as_array().unwrap().len(), 3);
    let err = call(json!({})).unwrap_err();
    assert!(err.contains("balkan_clarinet"), "{err}");
}
