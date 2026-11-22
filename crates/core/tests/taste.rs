//! M14-2 acceptance tests: the taste commands/query — `add_taste_note`,
//! `remove_taste_note`, `set_active_taste`, `export_taste`,
//! `import_taste`, `get_taste` (docs/milestones.md, docs/product.md
//! §6.17). The done-when: an exported `.taste` contains no paths, file
//! names, or peer IDs (this file scans it), and import → set_active →
//! `get_taste` returns the profile.

use std::fs;
use std::path::Path;

use rdaw_core::{Command, Core, Origin, Query, TrackRole};
use serde_json::{json, Value};
use tempfile::TempDir;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

fn write_wav(dir: &Path, name: &str, frames: u32) -> std::path::PathBuf {
    let path = dir.join(name);
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(&path, spec).unwrap();
    for i in 0..frames {
        let t = i as f32 / 48_000.0;
        w.write_sample(((t * 440.0 * std::f32::consts::TAU).sin() * 8000.0) as i16)
            .unwrap();
    }
    w.finalize().unwrap();
    path
}

fn add_note(core: &mut Core, text: &str) -> Value {
    core.dispatch(
        Command::AddTasteNote {
            text: text.to_string(),
        },
        user(),
    )
    .expect("add_taste_note")
    .value
}

fn get_taste(core: &Core) -> Value {
    core.query(Query::GetTaste {}).expect("get_taste")
}

fn export_taste(core: &mut Core, path: &Path) -> Value {
    core.dispatch(
        Command::ExportTaste {
            path: path.to_string_lossy().into_owned(),
        },
        user(),
    )
    .expect("export_taste")
    .value
}

/// Folds one sample into every stats map of the active profile —
/// including a 512-d favored-sound centroid.
fn populate_stats(core: &mut Core) {
    let stats = &mut core.taste_mut().active_mut().stats;
    stats.record_tempo(121.0);
    stats.record_swing(0.62);
    stats.record_velocities(TrackRole::Drums, &[80, 96, 112]);
    stats.record_velocities(TrackRole::Bass, &[70, 90]);
    stats.record_dice(true, "rhythm", 0.7);
    stats.record_dice(false, "velocity", 0.2);
    stats.record_sound(TrackRole::Bass, &[0.25; 512]);
    stats.record_mix_offset(TrackRole::Lead, -2.5);
    core.taste().save_active().unwrap();
}

#[test]
fn taste_export_contains_no_paths_names_or_peer_ids() {
    let dir = TempDir::new().unwrap();
    let mut core = Core::new_empty();

    // Leak vectors: an imported file keeps its basename in the doc,
    // and its folder sits in the runtime library list.
    let wav = write_wav(dir.path(), "secret_kick_sample.wav", 1000);
    core.dispatch(
        Command::AddLibraryFolder {
            path: dir.path().to_string_lossy().into_owned(),
        },
        user(),
    )
    .expect("add_library_folder");
    core.dispatch(
        Command::ImportAudio {
            path: wav.to_string_lossy().into_owned(),
        },
        user(),
    )
    .expect("import_audio");

    populate_stats(&mut core);
    add_note(
        &mut core,
        "hats ~60% velocity, see /home/ada/secret_kick_sample.wav",
    );

    let out = dir.path().join("out.taste");
    let v = export_taste(&mut core, &out);
    assert_eq!(v["profile_id"].as_str().unwrap(), core.taste().active().id);

    let file = fs::read_to_string(&out).unwrap();
    // Nothing local leaks: not the temp dir, not the file name, not
    // the path in the note, not the core's Loro peer id (decimal or
    // hex).
    for leak in [
        dir.path().to_string_lossy().into_owned(),
        "secret_kick_sample".to_string(),
        ".wav".to_string(),
        "/home".to_string(),
        "\\".to_string(),
        core.peer_id().to_string(),
        format!("{:x}", core.peer_id()),
    ] {
        assert!(!file.contains(&leak), "export leaks {leak:?}:\n{file}");
    }
    // The note itself survives — only its path token is redacted.
    assert!(file.contains("hats ~60% velocity"), "{file}");
    assert!(file.contains("[file]"), "{file}");
    // And the file is a profile `import_taste` would accept.
    assert_eq!(
        rdaw_core::taste::parse_profile(&file).unwrap().notes.len(),
        1
    );
}

#[test]
fn taste_import_set_active_get_taste_round_trip() {
    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();

    let mut a = Core::new_empty();
    a.set_taste_dir(dir_a.path().to_path_buf()).unwrap();
    populate_stats(&mut a);
    add_note(&mut a, "hats ~60% velocity");
    add_note(&mut a, "likes swung 16ths");
    let out = dir_a.path().join("out.taste");
    export_taste(&mut a, &out);
    let a_id = a.taste().active().id.clone();
    let a_stats = a.taste().active().stats.clone();

    let mut b = Core::new_empty();
    b.set_taste_dir(dir_b.path().to_path_buf()).unwrap();
    let v = b
        .dispatch(
            Command::ImportTaste {
                path: out.to_string_lossy().into_owned(),
            },
            user(),
        )
        .expect("import_taste")
        .value;
    let imported_id = v["profile_id"].as_str().unwrap().to_string();
    // The exported id survives the import (no collision in B's store).
    assert_eq!(imported_id, a_id);
    assert_eq!(v["name"], json!("My taste"));

    // Import does NOT activate — B's own default is still active.
    let t = get_taste(&b);
    assert_ne!(t["active"]["id"].as_str().unwrap(), imported_id);
    assert!(t["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["id"] == json!(imported_id)));

    b.dispatch(
        Command::SetActiveTaste {
            profile_id: imported_id.clone(),
        },
        user(),
    )
    .expect("set_active_taste");

    // get_taste returns the imported profile with A's name/notes/stats;
    // sound_centroids is summarized as {role: {"n": n}} — never the
    // 512 floats.
    let t = get_taste(&b);
    let active = &t["active"];
    assert_eq!(active["id"], json!(imported_id));
    assert_eq!(active["name"], json!("My taste"));
    assert_eq!(
        active["notes"],
        json!(["hats ~60% velocity", "likes swung 16ths"])
    );
    assert_eq!(active["stats"]["tempo_hist"], json!({"121": 1}));
    assert_eq!(active["stats"]["swing"], json!({"n": 1, "mean": 0.62}));
    assert_eq!(
        active["stats"]["velocity"]["drums"]["n"],
        json!(3),
        "{active}"
    );
    assert_eq!(
        active["stats"]["sound_centroids"]["bass"],
        json!({"n": 1}),
        "{active}"
    );
    assert!(active["stats"]["sound_centroids"]["bass"]
        .get("v")
        .is_none());
    assert_eq!(
        active["stats"]["mix_offsets_db"]["lead"],
        json!({"n": 1, "mean": -2.5})
    );
    // The stored profile (not just the summarized reply) matches A's
    // stats exactly.
    assert_eq!(b.taste().active().stats, a_stats);
}

#[test]
fn taste_commands_errors_teach_the_fix() {
    let dir = TempDir::new().unwrap();
    let mut core = Core::new_empty();
    add_note(&mut core, "first note");

    // Bad remove index → valid range + the notes.
    let e = core
        .dispatch(Command::RemoveTasteNote { index: 9 }, user())
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains('9'), "{}", e.message);
    assert!(e.message.contains("0..0"), "{}", e.message);
    assert!(e.message.contains("first note"), "{}", e.message);

    // Unknown profile id → the valid ids + names.
    let valid_id = core.taste().active().id.clone();
    let e = core
        .dispatch(
            Command::SetActiveTaste {
                profile_id: "nope".to_string(),
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("nope"), "{}", e.message);
    assert!(e.message.contains(&valid_id), "{}", e.message);
    assert!(e.message.contains("My taste"), "{}", e.message);

    // Non-.taste export path → the rule + a fixed example.
    let e = core
        .dispatch(
            Command::ExportTaste {
                path: dir.path().join("out.json").to_string_lossy().into_owned(),
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(".taste"), "{}", e.message);

    // Garbage and missing import files both name the problem.
    let garbage = dir.path().join("garbage.taste");
    fs::write(&garbage, "definitely not json").unwrap();
    let e = core
        .dispatch(
            Command::ImportTaste {
                path: garbage.to_string_lossy().into_owned(),
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(".taste"), "{}", e.message);
    let e = core
        .dispatch(
            Command::ImportTaste {
                path: dir
                    .path()
                    .join("missing.taste")
                    .to_string_lossy()
                    .into_owned(),
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("cannot read"), "{}", e.message);

    // Note limits name the limit.
    for text in ["", "   ", &"x".repeat(281)] {
        let e = core
            .dispatch(
                Command::AddTasteNote {
                    text: text.to_string(),
                },
                user(),
            )
            .unwrap_err();
        assert_eq!(e.code, "invalid_args");
        assert!(e.message.contains("280"), "{}", e.message);
    }
    // And the 64-note cap points at remove_taste_note.
    for _ in 0..63 {
        add_note(&mut core, "n");
    }
    let e = core
        .dispatch(
            Command::AddTasteNote {
                text: "one too many".to_string(),
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("remove_taste_note"), "{}", e.message);
    // A good removal then works.
    core.dispatch(Command::RemoveTasteNote { index: 0 }, user())
        .expect("remove_taste_note");
    assert_eq!(
        get_taste(&core)["active"]["notes"]
            .as_array()
            .unwrap()
            .len(),
        63
    );
}

#[test]
fn taste_survives_new_project() {
    let mut core = Core::new_empty();
    add_note(&mut core, "remember me");
    core.dispatch(Command::NewProject {}, user())
        .expect("new_project");
    let t = get_taste(&core);
    assert_eq!(t["active"]["notes"], json!(["remember me"]));

    // Same for open_project: save a fresh project dir, open it, the
    // note is still there.
    let dir = TempDir::new().unwrap();
    core.dispatch(
        Command::SaveProject {
            path: Some(dir.path().to_string_lossy().into_owned()),
        },
        user(),
    )
    .expect("save_project");
    core.dispatch(
        Command::OpenProject {
            path: dir.path().to_string_lossy().into_owned(),
        },
        user(),
    )
    .expect("open_project");
    let t = get_taste(&core);
    assert_eq!(t["active"]["notes"], json!(["remember me"]));
}

#[test]
fn taste_persists_across_set_taste_dir() {
    let dir = TempDir::new().unwrap();
    let mut a = Core::new_empty();
    a.set_taste_dir(dir.path().to_path_buf()).unwrap();
    add_note(&mut a, "written to disk");
    let id = a.taste().active().id.clone();

    // A second Core on the same dir sees the same profile + note.
    let mut b = Core::new_empty();
    b.set_taste_dir(dir.path().to_path_buf()).unwrap();
    let t = get_taste(&b);
    assert_eq!(t["active"]["id"], json!(id));
    assert_eq!(t["active"]["notes"], json!(["written to disk"]));

    // set_active_taste persists too: B switches, a third Core sees it.
    // Round-trip through a .taste to get a second profile into B.
    let out = dir.path().join("p.taste");
    b.dispatch(
        Command::ExportTaste {
            path: out.to_string_lossy().into_owned(),
        },
        user(),
    )
    .unwrap();
    let v = b
        .dispatch(
            Command::ImportTaste {
                path: out.to_string_lossy().into_owned(),
            },
            user(),
        )
        .expect("import_taste")
        .value;
    b.dispatch(
        Command::SetActiveTaste {
            profile_id: v["profile_id"].as_str().unwrap().to_string(),
        },
        user(),
    )
    .unwrap();
    let mut c = Core::new_empty();
    c.set_taste_dir(dir.path().to_path_buf()).unwrap();
    assert_eq!(get_taste(&c)["active"]["id"], v["profile_id"]);
}

#[test]
fn taste_commands_write_no_doc_ops() {
    // changed:false and nothing undoable — the taste commands are app
    // data, like the library folders.
    let mut core = Core::new_empty();
    let dir = TempDir::new().unwrap();
    for cmd in [
        Command::AddTasteNote {
            text: "a note".to_string(),
        },
        Command::RemoveTasteNote { index: 0 },
        Command::ExportTaste {
            path: dir.path().join("x.taste").to_string_lossy().into_owned(),
        },
    ] {
        let ok = core.dispatch(cmd, user()).unwrap();
        assert!(!ok.changed);
    }
    let v = core
        .dispatch(
            Command::ImportTaste {
                path: dir.path().join("x.taste").to_string_lossy().into_owned(),
            },
            user(),
        )
        .unwrap();
    assert!(!v.changed);
    let v = core
        .dispatch(
            Command::SetActiveTaste {
                profile_id: v.value["profile_id"].as_str().unwrap().to_string(),
            },
            user(),
        )
        .unwrap();
    assert!(!v.changed);
    let undone = core.dispatch(Command::Undo {}, user()).unwrap().value;
    assert_eq!(undone["undone"], json!(false));
    // A doc-op check like the library test: no taste state in the
    // materialized project or the exported ops.
    assert!(!serde_json::to_string(&core.project())
        .unwrap()
        .contains("a note"));
}
