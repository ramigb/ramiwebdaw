//! M3-2 tests: `set_key`, `scale_notes`, `chord_notes`, `undo_history`
//! and the project key in the doc (docs/milestones.md M3, card C-71).
//!
//! Everything goes through the public API — `Core`, `Command`, `Query`,
//! `ProjectDoc`. Garbage keys are written straight into a doc via
//! `ProjectDoc::raw_doc()` like a buggy/malicious remote would.

use loro::{LoroMap, LoroValue};
use rdaw_core::{
    Command, Core, KeySignature, Origin, ProjectDoc, Query, DEFAULT_KEY_ROOT, DEFAULT_KEY_SCALE,
};
use serde_json::{json, Value};

fn user() -> Origin {
    Origin::User("test".to_string())
}

fn dispatch(core: &mut Core, cmd: Command) -> Result<rdaw_core::DispatchOk, rdaw_core::CoreError> {
    core.dispatch(cmd, user())
}

fn note_keys(v: &Value) -> Vec<u64> {
    v["notes"]
        .as_array()
        .expect("notes array")
        .iter()
        .map(|n| n["key"].as_u64().expect("key"))
        .collect()
}

fn default_key() -> Value {
    json!({ "root": DEFAULT_KEY_ROOT, "scale": DEFAULT_KEY_SCALE })
}

#[test]
fn default_project_is_c_minor() {
    let core = Core::new();
    assert_eq!(core.project().key.root, "C");
    assert_eq!(core.project().key.scale, "minor");
    let ctx = core.query(Query::GetContext { full: None }).unwrap();
    assert_eq!(ctx["project"]["key"], default_key());
}

#[test]
fn set_key_canonicalizes_and_errors_teach() {
    let mut core = Core::new();

    // Flats and lowercase are accepted; stored canonical sharps.
    let ok = dispatch(
        &mut core,
        Command::SetKey {
            root: "db".to_string(),
            scale: "DORIAN".to_string(),
        },
    )
    .unwrap();
    assert_eq!(ok.value["key"], json!({ "root": "C#", "scale": "dorian" }));
    let k = &core.project().key;
    assert_eq!((k.root.as_str(), k.scale.as_str()), ("C#", "dorian"));

    // Every valid root spelling round-trips through the table.
    for root in [
        "C", "C#", "Db", "D", "D#", "Eb", "E", "F", "F#", "Gb", "G", "G#", "Ab", "A", "A#", "Bb",
        "B",
    ] {
        dispatch(
            &mut core,
            Command::SetKey {
                root: root.to_string(),
                scale: "major".to_string(),
            },
        )
        .unwrap_or_else(|e| panic!("root {root} rejected: {}", e.message));
    }

    // Errors list the valid values.
    let e = dispatch(
        &mut core,
        Command::SetKey {
            root: "H".to_string(),
            scale: "minor".to_string(),
        },
    )
    .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(
        e.message.contains("C#") && e.message.contains("Bb"),
        "{}",
        e.message
    );

    let e = dispatch(
        &mut core,
        Command::SetKey {
            root: "A".to_string(),
            scale: "ionian".to_string(),
        },
    )
    .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("dorian"), "{}", e.message);
    assert!(e.message.contains("harmonic_minor"), "{}", e.message);

    // A failed set_key writes nothing.
    assert_eq!(core.project().key.scale, "major");
}

#[test]
fn set_key_undo_redo_restores() {
    let mut core = Core::new();
    dispatch(
        &mut core,
        Command::SetKey {
            root: "A".to_string(),
            scale: "minor".to_string(),
        },
    )
    .unwrap();
    assert_eq!(core.project().key.root, "A");

    dispatch(&mut core, Command::Undo {}).unwrap();
    assert_eq!(core.project().key.root, "C");
    assert_eq!(core.project().key.scale, "minor");

    dispatch(&mut core, Command::Redo {}).unwrap();
    assert_eq!(core.project().key.root, "A");
    assert_eq!(core.project().key.scale, "minor");
}

#[test]
fn set_key_survives_save_load() {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = tmp.path().join("keyed");
    let dir_s = dir.to_string_lossy().into_owned();

    let mut core = Core::new();
    dispatch(
        &mut core,
        Command::SetKey {
            root: "F#".to_string(),
            scale: "blues".to_string(),
        },
    )
    .unwrap();
    dispatch(
        &mut core,
        Command::SaveProject {
            path: Some(dir_s.clone()),
        },
    )
    .unwrap();

    let mut loaded = Core::new();
    dispatch(&mut loaded, Command::OpenProject { path: dir_s }).unwrap();
    assert_eq!(loaded.project().key.root, "F#");
    assert_eq!(loaded.project().key.scale, "blues");
}

#[test]
fn garbage_key_materializes_to_default() {
    // A remote wrote a garbage "key" — materialize must not panic and
    // must report a warning.
    let doc = ProjectDoc::new();
    let root = doc.raw_doc().get_map("project");
    root.insert("key", 42_i64).unwrap();
    let m = doc.materialize();
    assert_eq!(m.project.key, KeySignature::default());
    assert!(!m.warnings.is_empty());

    // Unknown root inside an otherwise well-formed map.
    let doc = ProjectDoc::new();
    let root = doc.raw_doc().get_map("project");
    root.insert(
        "key",
        LoroValue::Map(
            vec![
                ("root".to_string(), LoroValue::String("Xyz".into())),
                ("scale".to_string(), LoroValue::String("dorian".into())),
            ]
            .into(),
        ),
    )
    .unwrap();
    let m = doc.materialize();
    assert_eq!(m.project.key.root, "C");
    assert_eq!(m.project.key.scale, "dorian");
    assert!(!m.warnings.is_empty());

    // Unknown scale; non-canonical-but-valid root canonicalizes.
    let doc = ProjectDoc::new();
    let root = doc.raw_doc().get_map("project");
    root.insert(
        "key",
        LoroValue::Map(
            vec![
                ("root".to_string(), LoroValue::String("db".into())),
                ("scale".to_string(), LoroValue::String("ionian".into())),
            ]
            .into(),
        ),
    )
    .unwrap();
    let m = doc.materialize();
    assert_eq!(m.project.key.root, "C#");
    assert_eq!(m.project.key.scale, "minor");
    assert!(!m.warnings.is_empty());

    // A container where a value is expected also falls back.
    let doc = ProjectDoc::new();
    doc.raw_doc()
        .get_map("project")
        .insert_container("key", LoroMap::new())
        .unwrap();
    let m = doc.materialize();
    assert_eq!(m.project.key, KeySignature::default());
    assert!(!m.warnings.is_empty());
}

#[test]
fn scale_notes_spells_in_key() {
    let mut core = Core::new();
    dispatch(
        &mut core,
        Command::SetKey {
            root: "A".to_string(),
            scale: "minor".to_string(),
        },
    )
    .unwrap();

    // Defaults to the project key.
    let v = core
        .query(Query::ScaleNotes {
            root: None,
            scale: None,
            low: Some(57),
            high: Some(69),
        })
        .unwrap();
    assert_eq!(v["root"], json!("A"));
    assert_eq!(v["scale"], json!("minor"));
    assert_eq!(note_keys(&v), vec![57, 59, 60, 62, 64, 65, 67, 69]);
    assert_eq!(v["notes"][0]["name"], json!("A3"));
    assert_eq!(v["notes"][3]["name"], json!("D4"));

    // Explicit root/scale, chromatic = every key.
    let v = core
        .query(Query::ScaleNotes {
            root: Some("C".to_string()),
            scale: Some("chromatic".to_string()),
            low: Some(60),
            high: Some(65),
        })
        .unwrap();
    assert_eq!(note_keys(&v), vec![60, 61, 62, 63, 64, 65]);

    // Validation errors name the constraint.
    let e = core
        .query(Query::ScaleNotes {
            root: None,
            scale: None,
            low: Some(36),
            high: Some(90),
        })
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("48"), "{}", e.message);

    let e = core
        .query(Query::ScaleNotes {
            root: None,
            scale: Some("dorian2".to_string()),
            low: None,
            high: None,
        })
        .unwrap_err();
    assert!(e.message.contains("dorian"), "{}", e.message);
}

#[test]
fn chord_notes_spells_symbols_and_degrees() {
    let mut core = Core::new();

    // Chord symbol: Am7 at octave 3 = A3 C4 E4 G4.
    let v = core
        .query(Query::ChordNotes {
            chord: Some("Am7".to_string()),
            degree: None,
            seventh: None,
            octave: Some(3),
        })
        .unwrap();
    assert_eq!(v["chord"], json!("Am7"));
    assert_eq!(v["root_key"], json!(57));
    assert_eq!(note_keys(&v), vec![57, 60, 64, 67]);

    // A flat root keeps its written spelling; empty quality = major
    // triad, and the tones spell with flats too.
    let v = core
        .query(Query::ChordNotes {
            chord: Some("Bb".to_string()),
            degree: None,
            seventh: None,
            octave: None,
        })
        .unwrap();
    assert_eq!(v["chord"], json!("Bb"));
    assert_eq!(note_keys(&v), vec![58, 62, 65]);
    assert_eq!(v["notes"][0]["name"], json!("Bb3"));

    // Degree 5 of C minor (default key) = G minor triad.
    let v = core
        .query(Query::ChordNotes {
            chord: None,
            degree: Some(5),
            seventh: None,
            octave: None,
        })
        .unwrap();
    assert_eq!(v["chord"], json!("Gm"));
    assert_eq!(note_keys(&v), vec![55, 58, 62]);

    // Degree 2 + seventh of C major = Dm7.
    dispatch(
        &mut core,
        Command::SetKey {
            root: "C".to_string(),
            scale: "major".to_string(),
        },
    )
    .unwrap();
    let v = core
        .query(Query::ChordNotes {
            chord: None,
            degree: Some(2),
            seventh: Some(true),
            octave: None,
        })
        .unwrap();
    assert_eq!(v["chord"], json!("Dm7"));
    assert_eq!(note_keys(&v), vec![50, 53, 57, 60]);
}

fn note_names(v: &Value) -> Vec<&str> {
    v["notes"]
        .as_array()
        .expect("notes array")
        .iter()
        .map(|n| n["name"].as_str().expect("name"))
        .collect()
}

#[test]
fn chord_notes_spells_cm7_with_flats() {
    let core = Core::new();
    let v = core
        .query(Query::ChordNotes {
            chord: Some("Cm7".to_string()),
            degree: None,
            seventh: None,
            octave: Some(4),
        })
        .unwrap();
    assert_eq!(v["chord"], json!("Cm7"));
    assert_eq!(note_names(&v), ["C4", "Eb4", "G4", "Bb4"]);
    assert_eq!(v["keys"], json!([60, 63, 67, 70]));
}

#[test]
fn scale_notes_spells_c_minor_with_flats() {
    let core = Core::new();
    // Default project key is C minor.
    let v = core
        .query(Query::ScaleNotes {
            root: None,
            scale: None,
            low: Some(60),
            high: Some(72),
        })
        .unwrap();
    assert_eq!(v["root"], json!("C"));
    assert_eq!(
        note_names(&v),
        ["C4", "D4", "Eb4", "F4", "G4", "Ab4", "Bb4", "C5"]
    );
    // keys is the notes' key fields as a plain array, same order.
    let keys: Vec<u64> = v["keys"]
        .as_array()
        .expect("keys array")
        .iter()
        .map(|k| k.as_u64().expect("key"))
        .collect();
    assert_eq!(keys, note_keys(&v));
}

#[test]
fn scale_notes_spells_e_major_with_sharps() {
    let mut core = Core::new();
    dispatch(
        &mut core,
        Command::SetKey {
            root: "E".to_string(),
            scale: "major".to_string(),
        },
    )
    .unwrap();
    let v = core
        .query(Query::ScaleNotes {
            root: None,
            scale: None,
            low: Some(60),
            high: Some(71),
        })
        .unwrap();
    assert_eq!(v["root"], json!("E"));
    assert_eq!(
        note_names(&v),
        ["C#4", "D#4", "E4", "F#4", "G#4", "A4", "B4"]
    );
}

#[test]
fn chord_notes_degree_uses_key_spelling() {
    let mut core = Core::new();
    // Stored canonical ("D#") but spelled as the key's accidentals.
    dispatch(
        &mut core,
        Command::SetKey {
            root: "Eb".to_string(),
            scale: "major".to_string(),
        },
    )
    .unwrap();
    assert_eq!(core.project().key.root, "D#");
    let v = core
        .query(Query::ChordNotes {
            chord: None,
            degree: Some(1),
            seventh: None,
            octave: Some(4),
        })
        .unwrap();
    assert_eq!(v["chord"], json!("Eb"));
    assert_eq!(note_names(&v), ["Eb4", "G4", "Bb4"]);
    assert_eq!(v["keys"], json!([63, 67, 70]));
}

#[test]
fn chord_notes_dim7_avoids_double_flats() {
    let core = Core::new();
    let v = core
        .query(Query::ChordNotes {
            chord: Some("Cdim7".to_string()),
            degree: None,
            seventh: None,
            octave: Some(4),
        })
        .unwrap();
    // Cdim7 = C Eb Gb Bbb — the bb7 falls back to a sharp name.
    let names = note_names(&v);
    assert_eq!(names, ["C4", "Eb4", "Gb4", "A4"]);
    assert!(names.iter().all(|n| !n.contains("bb")), "{names:?}");
}

#[test]
fn chord_notes_errors_teach_the_fix() {
    let mut core = Core::new();

    // Neither or both of chord/degree.
    for q in [
        Query::ChordNotes {
            chord: None,
            degree: None,
            seventh: None,
            octave: None,
        },
        Query::ChordNotes {
            chord: Some("C".to_string()),
            degree: Some(1),
            seventh: None,
            octave: None,
        },
    ] {
        let e = core.query(q).unwrap_err();
        assert_eq!(e.code, "invalid_args");
        assert!(e.message.contains("exactly one"), "{}", e.message);
    }

    // Unknown symbol lists the valid qualities.
    let e = core
        .query(Query::ChordNotes {
            chord: Some("Hqq".to_string()),
            degree: None,
            seventh: None,
            octave: None,
        })
        .unwrap_err();
    assert!(e.message.contains("m7b5"), "{}", e.message);
    assert!(e.message.contains("add9"), "{}", e.message);

    // degree out of range.
    let e = core
        .query(Query::ChordNotes {
            chord: None,
            degree: Some(8),
            seventh: None,
            octave: None,
        })
        .unwrap_err();
    assert!(e.message.contains("1–7"), "{}", e.message);

    // degree on a non-heptatonic key names the fix.
    dispatch(
        &mut core,
        Command::SetKey {
            root: "E".to_string(),
            scale: "minor_pentatonic".to_string(),
        },
    )
    .unwrap();
    let e = core
        .query(Query::ChordNotes {
            chord: None,
            degree: Some(3),
            seventh: None,
            octave: None,
        })
        .unwrap_err();
    assert!(e.message.contains("7-note"), "{}", e.message);
    assert!(e.message.contains("minor_pentatonic"), "{}", e.message);
}

#[test]
fn undo_history_labels_track_the_stacks() {
    let mut core = Core::new();

    // Fresh project: nothing to undo.
    let v = core.query(Query::UndoHistory { limit: None }).unwrap();
    assert_eq!(v["can_undo"], json!(false));
    assert_eq!(v["can_redo"], json!(false));
    assert_eq!(v["undo"], json!([]));
    assert_eq!(v["redo"], json!([]));

    // Three commands + a begin_tx/end_tx group of two = four labels.
    dispatch(&mut core, Command::SetTempo { bpm: 100.0 }).unwrap();
    dispatch(
        &mut core,
        Command::SetKey {
            root: "A".to_string(),
            scale: "minor".to_string(),
        },
    )
    .unwrap();
    dispatch(
        &mut core,
        Command::RenameProject {
            name: "Song".to_string(),
        },
    )
    .unwrap();
    dispatch(
        &mut core,
        Command::BeginTx {
            label: "Agent: two edits".to_string(),
        },
    )
    .unwrap();
    dispatch(&mut core, Command::SetTempo { bpm: 120.0 }).unwrap();
    dispatch(
        &mut core,
        Command::SetKey {
            root: "G".to_string(),
            scale: "dorian".to_string(),
        },
    )
    .unwrap();
    dispatch(&mut core, Command::EndTx {}).unwrap();

    let v = core.query(Query::UndoHistory { limit: None }).unwrap();
    let undo: Vec<&str> = v["undo"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["label"].as_str().unwrap())
        .collect();
    assert_eq!(
        undo,
        vec![
            "Agent: two edits",
            "Rename project to \"Song\"",
            "Set key: A minor",
            "Set tempo to 100 BPM",
        ],
        "{v:?}"
    );
    assert_eq!(v["can_undo"], json!(true));
    assert_eq!(v["can_redo"], json!(false));
    assert_eq!(v["redo"], json!([]));

    // One undo moves the group to the redo stack.
    dispatch(&mut core, Command::Undo {}).unwrap();
    let v = core.query(Query::UndoHistory { limit: None }).unwrap();
    assert_eq!(v["undo"].as_array().unwrap().len(), 3);
    let redo: Vec<&str> = v["redo"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["label"].as_str().unwrap())
        .collect();
    assert_eq!(redo, vec!["Agent: two edits"]);
    assert_eq!(v["can_redo"], json!(true));

    // A new command clears the redo stack.
    dispatch(&mut core, Command::SetTempo { bpm: 90.0 }).unwrap();
    let v = core.query(Query::UndoHistory { limit: None }).unwrap();
    assert_eq!(v["redo"], json!([]));
    assert_eq!(v["can_redo"], json!(false));
    assert_eq!(v["undo"].as_array().unwrap().len(), 4);

    // limit validation + truncation.
    let v = core.query(Query::UndoHistory { limit: Some(2) }).unwrap();
    assert_eq!(v["undo"].as_array().unwrap().len(), 2);
    for bad in [Some(0), Some(201)] {
        let e = core.query(Query::UndoHistory { limit: bad }).unwrap_err();
        assert_eq!(e.code, "invalid_args");
        assert!(e.message.contains("200"), "{}", e.message);
    }
}

#[test]
fn undo_history_ignores_transport_and_redo_round_trip() {
    let mut core = Core::new();

    // Transport commits are excluded from the undo stack, so they get
    // no labels either.
    dispatch(
        &mut core,
        Command::SetLoop {
            start: Some(0),
            end: Some(3840),
            clear: None,
        },
    )
    .unwrap();
    let v = core.query(Query::UndoHistory { limit: None }).unwrap();
    assert_eq!(v["undo"], json!([]));

    dispatch(
        &mut core,
        Command::SetKey {
            root: "E".to_string(),
            scale: "lydian".to_string(),
        },
    )
    .unwrap();
    dispatch(&mut core, Command::Undo {}).unwrap();
    let v = core.query(Query::UndoHistory { limit: None }).unwrap();
    assert_eq!(v["undo"], json!([]));
    assert_eq!(v["redo"].as_array().unwrap().len(), 1);

    // Redo moves the label back.
    dispatch(&mut core, Command::Redo {}).unwrap();
    let v = core.query(Query::UndoHistory { limit: None }).unwrap();
    assert_eq!(v["redo"], json!([]));
    let undo: Vec<&str> = v["undo"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["label"].as_str().unwrap())
        .collect();
    assert_eq!(undo, vec!["Set key: E lydian"]);
}
