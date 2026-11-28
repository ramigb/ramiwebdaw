//! M14-2 acceptance tests: the taste commands/query — `add_taste_note`,
//! `remove_taste_note`, `set_active_taste`, `export_taste`,
//! `import_taste`, `get_taste` (docs/milestones.md, docs/product.md
//! §6.17). The done-when: an exported `.taste` contains no paths, file
//! names, or peer IDs (this file scans it), and import → set_active →
//! `get_taste` returns the profile.

use std::fs;
use std::path::Path;

use rdaw_core::{Command, Core, NewNote, Origin, Query, TrackRole};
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
    // One note carrying every leak shape: a real path, the bare stem,
    // this peer's Loro id (decimal and hex), an iroh-shaped 64-hex
    // endpoint id, and ids glued to punctuation — alongside ordinary
    // music text that must survive verbatim.
    let peer_dec = core.peer_id().to_string();
    let peer_hex = format!("{:x}", core.peer_id());
    let endpoint = "0123456789abcdef".repeat(4); // 64 hex chars
    add_note(
        &mut core,
        "hats ~60% velocity, 97 bpm, deadbeef-style decade, 16ths, \
         see /home/ada/secret_kick_sample.wav, stem secret_kick_sample",
    );
    add_note(
        &mut core,
        &format!(
            "peer {peer_dec} hex {peer_hex} ep {endpoint} glued peer:{peer_dec} ({endpoint}),"
        ),
    );
    // The display name is app-level identity (C-341): it must never
    // ride a taste export either.
    core.dispatch(
        Command::SetDisplayName {
            name: "Ada Lovelace".to_string(),
        },
        user(),
    )
    .expect("set_display_name");

    let out = dir.path().join("out.taste");
    let v = export_taste(&mut core, &out);
    assert_eq!(v["profile_id"].as_str().unwrap(), core.taste().active().id);

    let file = fs::read_to_string(&out).unwrap();
    // Nothing local leaks: not the temp dir, not the file name or its
    // bare stem, not the path in the note, not the core's Loro peer id
    // (decimal or hex), not the endpoint id, not the display name.
    for leak in [
        dir.path().to_string_lossy().into_owned(),
        "secret_kick_sample".to_string(),
        ".wav".to_string(),
        "/home".to_string(),
        "\\".to_string(),
        peer_dec,
        peer_hex,
        endpoint,
        "Ada".to_string(),
        "Lovelace".to_string(),
    ] {
        assert!(!file.contains(&leak), "export leaks {leak:?}:\n{file}");
    }
    // Ordinary text survives verbatim — only ids and file tokens are
    // redacted.
    for keep in [
        "hats ~60% velocity",
        "97 bpm",
        "deadbeef-style decade",
        "16ths",
    ] {
        assert!(file.contains(keep), "export mangled {keep:?}:\n{file}");
    }
    assert!(file.contains("[file]"), "{file}");
    assert!(file.contains("[id]"), "{file}");
    // The profile id still rides the export — it is the import handle.
    assert!(file.contains(&core.taste().active().id), "{file}");
    // And the file is a profile `import_taste` would accept.
    assert_eq!(
        rdaw_core::taste::parse_profile(&file).unwrap().notes.len(),
        2
    );
}

#[test]
fn edit_taste_note_replaces_in_place() {
    let mut core = Core::new_empty();
    add_note(&mut core, "first");
    add_note(&mut core, "second");
    add_note(&mut core, "third");

    // Replaces only the addressed note, trimming like add.
    let v = core
        .dispatch(
            Command::EditTasteNote {
                index: 1,
                text: "  second edited  ".to_string(),
            },
            user(),
        )
        .expect("edit_taste_note")
        .value;
    assert_eq!(v["index"], json!(1));
    assert_eq!(v["text"], json!("second edited"));
    assert_eq!(
        get_taste(&core)["active"]["notes"],
        json!(["first", "second edited", "third"])
    );

    // changed:false, nothing undoable — app data like its siblings.
    let ok = core
        .dispatch(
            Command::EditTasteNote {
                index: 0,
                text: "first edited".to_string(),
            },
            user(),
        )
        .expect("edit_taste_note");
    assert!(!ok.changed);
    let undone = core.dispatch(Command::Undo {}, user()).unwrap().value;
    assert_eq!(undone["undone"], json!(false));

    // Bad index → the valid range + the notes.
    let e = core
        .dispatch(
            Command::EditTasteNote {
                index: 9,
                text: "nope".to_string(),
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains('9'), "{}", e.message);
    assert!(e.message.contains("0..2"), "{}", e.message);
    assert!(e.message.contains("first edited"), "{}", e.message);

    // Empty or over-long text names the limit.
    for text in ["", "   ", &"x".repeat(281)] {
        let e = core
            .dispatch(
                Command::EditTasteNote {
                    index: 0,
                    text: text.to_string(),
                },
                user(),
            )
            .unwrap_err();
        assert_eq!(e.code, "invalid_args");
        assert!(e.message.contains("280"), "{}", e.message);
    }
    // Failed edits changed nothing.
    assert_eq!(
        get_taste(&core)["active"]["notes"],
        json!(["first edited", "second edited", "third"])
    );

    // File-backed store: the edit is persisted like add/remove.
    let dir = TempDir::new().unwrap();
    let mut a = Core::new_empty();
    a.set_taste_dir(dir.path().to_path_buf()).unwrap();
    add_note(&mut a, "old text");
    a.dispatch(
        Command::EditTasteNote {
            index: 0,
            text: "new text".to_string(),
        },
        user(),
    )
    .expect("edit_taste_note");
    let mut b = Core::new_empty();
    b.set_taste_dir(dir.path().to_path_buf()).unwrap();
    assert_eq!(get_taste(&b)["active"]["notes"], json!(["new text"]));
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

// ── M14-3: keep/clean signals teach the active taste profile ────────

fn dispatch(core: &mut Core, cmd: Command) -> Value {
    core.dispatch(cmd, user()).expect("command").value
}

fn new_note(key: u64, start: u64) -> NewNote {
    NewNote {
        key,
        start,
        len: 240,
        vel: None,
        detune: None,
    }
}

/// An instrument track + one-bar pattern + slot with kit notes —
/// enough for `dice` to run. Returns `(track, pattern, slot)`.
fn make_slot(core: &mut Core) -> (String, String, String) {
    let track = dispatch(
        core,
        Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: None,
            name: None,
            index: None,
        },
    )["track_id"]
        .as_str()
        .expect("track_id")
        .to_string();
    let r = dispatch(
        core,
        Command::CreatePattern {
            track: track.clone(),
            name: None,
            length_ticks: None,
        },
    );
    let pattern = r["pattern_id"].as_str().expect("pattern_id").to_string();
    let slot = r["slot_id"].as_str().expect("slot_id").to_string();
    dispatch(
        core,
        Command::AddNotes {
            pattern: pattern.clone(),
            notes: vec![new_note(36, 0), new_note(38, 960), new_note(42, 1920)],
        },
    );
    (track, pattern, slot)
}

fn dice(core: &mut Core, slot: &str, seed: u64, focus: Option<&str>) -> String {
    dispatch(
        core,
        Command::Dice {
            slot: slot.to_string(),
            clip: None,
            strength: 0.6,
            seed: Some(seed),
            focus: focus.map(str::to_string),
            use_taste: None,
            variation: None,
        },
    )["pattern_id"]
        .as_str()
        .expect("pattern_id")
        .to_string()
}

#[test]
fn keeping_high_swing_dice_results_shifts_swing_mean() {
    let mut core = Core::new_empty();
    // A profile that so far only saw low-swing keeps.
    for _ in 0..3 {
        core.taste_mut().active_mut().stats.record_swing(0.1);
    }
    let start = core.taste().active().stats.swing;
    assert_eq!(start.n, 3);

    // Four slots, each with a high-swing dice variant that gets kept.
    let keeps = 4_u64;
    for seed in 0..keeps {
        let (_t, _p, slot) = make_slot(&mut core);
        let pid = dice(&mut core, &slot, seed + 1, None);
        dispatch(
            &mut core,
            Command::SetSwing {
                pattern: pid,
                amount: 0.8,
            },
        );
        dispatch(
            &mut core,
            Command::SetKeeper {
                slot,
                index: Some(Some(1)),
            },
        );
    }

    let swing = core.taste().active().stats.swing;
    assert_eq!(swing.n, start.n + keeps);
    // Mean of {0.1×3, 0.8×4} ≈ 0.5 — far above start + 0.2.
    assert!(
        swing.mean > start.mean + 0.2,
        "swing mean {} did not rise above {}",
        swing.mean,
        start.mean + 0.2
    );
}

#[test]
fn naturally_high_swing_dice_result_shifts_swing_mean() {
    let mut core = Core::new_empty();
    // Same setup: a profile that so far only saw low-swing keeps.
    for _ in 0..3 {
        core.taste_mut().active_mut().stats.record_swing(0.1);
    }
    let start = core.taste().active().stats.swing;
    assert_eq!(start.n, 3);

    // This time the roll itself produces the high swing — no
    // SetSwing anywhere. Each dice call perturbs the ACTIVE
    // variant's swing, so repeated rolls on one slot random-walk it
    // up; search seeds until a result pattern clears 0.5. Rolled
    // with use_taste:false so the profile's low swing mean does not
    // pull each draw back down.
    let (_t, _p, slot) = make_slot(&mut core);
    let mut found: Option<(u64, i64, f64)> = None;
    for seed in 0..500_u64 {
        let v = dispatch(
            &mut core,
            Command::Dice {
                slot: slot.clone(),
                clip: None,
                strength: 0.6,
                seed: Some(seed),
                focus: None,
                use_taste: Some(false),
                variation: None,
            },
        );
        let pid = v["pattern_id"].as_str().expect("pattern_id");
        let swung = core.project().patterns[pid].swing;
        if swung > 0.5 {
            found = Some((seed, v["index"].as_i64().expect("index"), swung));
            break;
        }
    }
    let (seed, index, swung) =
        found.expect("no seed in 0..500 rolled swing > 0.5 without SetSwing");
    assert!(swung > 0.5, "seed {seed}: swing {swung}");

    dispatch(
        &mut core,
        Command::SetKeeper {
            slot,
            index: Some(Some(index)),
        },
    );

    let swing = core.taste().active().stats.swing;
    assert_eq!(swing.n, start.n + 1);
    // The recorded sample is exactly the rolled swing: mean of
    // {0.1×3, swung}.
    assert!(
        (swing.mean - (0.3 + swung) / 4.0).abs() < 1e-9,
        "seed {seed}: swing mean {} != rolled {swung} folded in",
        swing.mean
    );
}

#[test]
fn keep_records_tempo_velocity_and_dice_kept() {
    let mut core = Core::new_empty();
    let (track, _p, slot) = make_slot(&mut core);
    dispatch(
        &mut core,
        Command::SetTrackRole {
            track,
            role: "drums".to_string(),
        },
    );
    dispatch(&mut core, Command::SetTempo { bpm: 97.4 });
    let pid = dice(&mut core, &slot, 5, Some("rhythm"));
    dispatch(
        &mut core,
        Command::SetKeeper {
            slot,
            index: Some(Some(1)),
        },
    );

    let kept = &core.project().patterns[&pid];
    let stats = &core.taste().active().stats;
    // Project tempo, rounded to the integer bucket.
    assert_eq!(
        stats.tempo_hist.get(&97),
        Some(&1),
        "{:?}",
        stats.tempo_hist
    );
    // Velocities under the track's role string, on the 0–127 scale.
    let drums = stats.velocity.get("drums").expect("drums vel stats");
    assert_eq!(drums.n as usize, kept.notes.len());
    let mut mean = 0.0_f64;
    let mut n = 0_u64;
    for note in &kept.notes {
        let v = (note.vel * 127.0).round().clamp(0.0, 127.0) as u8;
        assert!(v >= drums.min && v <= drums.max, "vel {v} outside stats");
        n += 1;
        mean += (f64::from(v) - mean) / n as f64;
    }
    assert!((drums.mean - mean).abs() < 1e-9, "{} vs {mean}", drums.mean);
    // The dice roll lands under its focus.
    assert_eq!(stats.dice_kept["rhythm"].n, 1);
    assert_eq!(stats.dice_kept["rhythm"].mean, 0.6);
    assert!(stats.dice_discarded.is_empty());
}

#[test]
fn clean_stack_records_discarded_dice_only() {
    let mut core = Core::new_empty();
    let (_t, _p, slot) = make_slot(&mut core);
    for seed in [1_u64, 2, 3] {
        dice(&mut core, &slot, seed, None);
    }
    // variants: [original (manual), dice, dice, dice] — keep a dice one.
    dispatch(
        &mut core,
        Command::SetKeeper {
            slot: slot.clone(),
            index: Some(Some(1)),
        },
    );
    let stats = &core.taste().active().stats;
    assert_eq!(stats.dice_kept["all"].n, 1);
    let swing_n = stats.swing.n;

    dispatch(&mut core, Command::CleanStack { slot });

    let stats = &core.taste().active().stats;
    // Two dice variants discarded (the manual original does not count).
    let discarded_n: u64 = stats.dice_discarded.values().map(|m| m.n).sum();
    assert_eq!(discarded_n, 2, "{:?}", stats.dice_discarded);
    // The keeper is not re-recorded.
    assert_eq!(stats.dice_kept["all"].n, 1);
    assert_eq!(stats.swing.n, swing_n, "clean_stack must not touch swing");
}

#[test]
fn clearing_keeper_records_nothing() {
    let mut core = Core::new_empty();
    let (_t, _p, slot) = make_slot(&mut core);
    dice(&mut core, &slot, 9, None);
    dispatch(
        &mut core,
        Command::SetKeeper {
            slot: slot.clone(),
            index: Some(Some(1)),
        },
    );
    let before = core.taste().active().stats.clone();

    let v = dispatch(
        &mut core,
        Command::SetKeeper {
            slot,
            index: Some(None),
        },
    );
    assert_eq!(v["keeper"], json!(null));
    assert_eq!(core.taste().active().stats, before);
}

// ── M14-4: dice leans on the active taste profile ───────────────────
// Done-when: dice with a profile is statistically closer to the
// profile than without, over 500 seeds.

/// A drums-role kit track + a one-bar pattern of 8 notes at vel 0.9,
/// swing 0. `with_profile` also seeds the active profile with swing
/// mean 0.6 (n = 5) and drums velocity mean 51/127 ≈ 0.4 (n = 5).
/// Returns `(core, slot)` — a fresh core per roll keeps the 500-seed
/// loop fast (no undo-log growth).
fn dice_fixture(with_profile: bool) -> (Core, String) {
    let mut core = Core::new_empty();
    let track = dispatch(
        &mut core,
        Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: None,
            name: None,
            index: None,
        },
    )["track_id"]
        .as_str()
        .expect("track_id")
        .to_string();
    let r = dispatch(
        &mut core,
        Command::CreatePattern {
            track: track.clone(),
            name: None,
            length_ticks: None,
        },
    );
    let pattern = r["pattern_id"].as_str().expect("pattern_id").to_string();
    let slot = r["slot_id"].as_str().expect("slot_id").to_string();
    let notes: Vec<NewNote> = [36_u64, 38, 42, 42, 36, 38, 42, 46]
        .iter()
        .enumerate()
        .map(|(i, &key)| NewNote {
            key,
            start: i as u64 * 480,
            len: 240,
            vel: Some(0.9),
            detune: None,
        })
        .collect();
    dispatch(
        &mut core,
        Command::AddNotes {
            pattern: pattern.clone(),
            notes,
        },
    );
    dispatch(
        &mut core,
        Command::SetTrackRole {
            track,
            role: "drums".to_string(),
        },
    );
    if with_profile {
        let stats = &mut core.taste_mut().active_mut().stats;
        for _ in 0..5 {
            stats.record_swing(0.6);
        }
        stats.record_velocities(TrackRole::Drums, &[51, 51, 51, 51, 51]);
    }
    (core, slot)
}

/// `(reply, swing, note fingerprints)` of one dice roll.
type DiceRoll = (Value, f64, Vec<(u8, u64, u64, i64)>);

/// Rolls `dice` (strength 0.5, focus "all") and returns the reply, the
/// new pattern's swing, and its note fingerprints.
fn dice_roll(core: &mut Core, slot: &str, seed: u64, use_taste: Option<bool>) -> DiceRoll {
    let v = dispatch(
        core,
        Command::Dice {
            slot: slot.to_string(),
            clip: None,
            strength: 0.5,
            seed: Some(seed),
            focus: Some("all".to_string()),
            use_taste,
            variation: None,
        },
    );
    let pid = v["pattern_id"].as_str().expect("pattern_id").to_string();
    let pat = &core.project().patterns[&pid];
    let fps = pat.notes.iter().map(rdaw_core::dice::fingerprint).collect();
    (v, pat.swing, fps)
}

#[test]
fn dice_with_profile_is_closer_to_profile_over_500_seeds() {
    // Per-roll distance from the profile: |swing − 0.6| and the mean
    // per-note |vel − 0.4|. Seeds are spread over worker threads —
    // each roll gets a fresh core, so the doc never grows and the
    // whole thing stays well under 10 s in debug.
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(2, 8);
    let chunks: Vec<Vec<u64>> = {
        let mut v = vec![Vec::new(); workers];
        for seed in 0..500_u64 {
            v[(seed % workers as u64) as usize].push(seed);
        }
        v
    };
    let mut sums = [0.0_f64; 4];
    std::thread::scope(|s| {
        let handles: Vec<_> = chunks
            .into_iter()
            .map(|seeds| {
                s.spawn(move || {
                    let mut acc = [0.0_f64; 4];
                    for seed in seeds {
                        let (mut with, slot_w) = dice_fixture(true);
                        let (v, swing, fps) = dice_roll(&mut with, &slot_w, seed, Some(true));
                        assert_eq!(v["taste_used"], json!(true), "seed {seed}: {v}");
                        acc[0] += (swing - 0.6).abs();
                        acc[1] += fps
                            .iter()
                            .map(|f| (f.3 as f64 / 1000.0 - 0.4).abs())
                            .sum::<f64>()
                            / fps.len() as f64;

                        let (mut without, slot_wo) = dice_fixture(true);
                        let (v, swing, fps) = dice_roll(&mut without, &slot_wo, seed, Some(false));
                        assert_eq!(v["taste_used"], json!(false), "seed {seed}: {v}");
                        acc[2] += (swing - 0.6).abs();
                        acc[3] += fps
                            .iter()
                            .map(|f| (f.3 as f64 / 1000.0 - 0.4).abs())
                            .sum::<f64>()
                            / fps.len() as f64;
                    }
                    acc
                })
            })
            .collect();
        for h in handles {
            let acc = h.join().expect("worker");
            for (i, x) in acc.iter().enumerate() {
                sums[i] += x;
            }
        }
    });
    let (swing_with, vel_with) = (sums[0] / 500.0, sums[1] / 500.0);
    let (swing_without, vel_without) = (sums[2] / 500.0, sums[3] / 500.0);
    eprintln!(
        "500-seed mean distance — swing: with {swing_with:.4} without {swing_without:.4}; \
         vel: with {vel_with:.4} without {vel_without:.4}"
    );
    assert!(
        swing_with <= swing_without * 0.7,
        "swing distance: with profile {swing_with}, without {swing_without}"
    );
    assert!(
        vel_with <= vel_without * 0.7,
        "velocity distance: with profile {vel_with}, without {vel_without}"
    );
}

#[test]
fn dice_same_seed_same_profile_is_identical() {
    for seed in [0_u64, 7, 12345] {
        let (mut a, sa) = dice_fixture(true);
        let (mut b, sb) = dice_fixture(true);
        let (_va, swa, fa) = dice_roll(&mut a, &sa, seed, Some(true));
        let (_vb, swb, fb) = dice_roll(&mut b, &sb, seed, Some(true));
        assert_eq!(swa, swb, "seed {seed}: swing differs");
        assert_eq!(fa, fb, "seed {seed}: notes differ");
    }
}

#[test]
fn dice_use_taste_false_ignores_profile() {
    for seed in [0_u64, 3, 99] {
        // With a profile but use_taste:false …
        let (mut with, sw) = dice_fixture(true);
        let (v, swing_a, fps_a) = dice_roll(&mut with, &sw, seed, Some(false));
        assert_eq!(v["taste_used"], json!(false), "seed {seed}: {v}");
        // … identical to a core whose profile holds no stats at all.
        let (mut without, se) = dice_fixture(false);
        let (v, swing_b, fps_b) = dice_roll(&mut without, &se, seed, Some(true));
        assert_eq!(v["taste_used"], json!(false), "seed {seed}: {v}");
        assert_eq!(swing_a, swing_b, "seed {seed}: swing differs");
        assert_eq!(fps_a, fps_b, "seed {seed}: notes differ");
    }
}

// ── C-284/C-285: export mix signal + import size cap ───────────────

/// Adds an instrument track, sets its role and fader, optionally
/// mutes it. Returns the track id.
fn mix_track(core: &mut Core, role: &str, volume_db: f64, mute: bool) -> String {
    let track = dispatch(
        core,
        Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: None,
            name: None,
            index: None,
        },
    )["track_id"]
        .as_str()
        .expect("track_id")
        .to_string();
    dispatch(
        core,
        Command::SetTrackRole {
            track: track.clone(),
            role: role.to_string(),
        },
    );
    dispatch(
        core,
        Command::SetTrackVolume {
            track: track.clone(),
            volume_db,
        },
    );
    if mute {
        dispatch(
            core,
            Command::SetTrackMute {
                track: track.clone(),
                mute: true,
            },
        );
    }
    track
}

#[test]
fn export_signal_records_mix_offsets_per_role() {
    let mut core = Core::new_empty();
    mix_track(&mut core, "drums", -6.0, false);
    mix_track(&mut core, "bass", 0.0, false);
    mix_track(&mut core, "lead", -3.0, true); // muted — not in the mix

    let ops_before = core.export_updates(&[]).unwrap();
    let history_before = core.query(Query::UndoHistory { limit: None }).unwrap();
    let warn = core.record_export_signal();
    assert!(warn.is_none(), "{warn:?}");

    // Mean of the two audible faders: (-6 + 0) / 2 = -3 → drums is
    // -3 dB under the mean, bass +3 dB over it.
    let stats = &core.taste().active().stats;
    let drums = stats.mix_offsets_db.get("drums").expect("drums offset");
    assert_eq!(drums.n, 1);
    assert!((drums.mean - -3.0).abs() < 1e-9, "{}", drums.mean);
    let bass = stats.mix_offsets_db.get("bass").expect("bass offset");
    assert_eq!(bass.n, 1);
    assert!((bass.mean - 3.0).abs() < 1e-9, "{}", bass.mean);
    assert!(!stats.mix_offsets_db.contains_key("lead"));

    // get_taste surfaces the same stats.
    let t = get_taste(&core);
    assert_eq!(
        t["active"]["stats"]["mix_offsets_db"]["drums"]["n"],
        json!(1)
    );
    assert_eq!(
        t["active"]["stats"]["mix_offsets_db"]["bass"]["n"],
        json!(1)
    );

    // App-data only: no doc ops, the undo stack is untouched.
    assert_eq!(core.export_updates(&[]).unwrap(), ops_before);
    assert_eq!(
        core.query(Query::UndoHistory { limit: None }).unwrap(),
        history_before
    );
}

#[test]
fn import_taste_rejects_oversized_file() {
    let dir = TempDir::new().unwrap();
    let mut core = Core::new_empty();
    let before = get_taste(&core)["profiles"].clone();

    let big = dir.path().join("x.taste");
    fs::write(
        &big,
        vec![b' '; rdaw_core::taste::TASTE_FILE_MAX_BYTES as usize + 1],
    )
    .unwrap();
    let e = core
        .dispatch(
            Command::ImportTaste {
                path: big.to_string_lossy().into_owned(),
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("1048576"), "{}", e.message);

    // Nothing was inserted.
    assert_eq!(get_taste(&core)["profiles"], before);
}

/// Named Dice moves use the active profile too: the notes a move writes
/// lean toward the profile's drum velocity, and Groove's swing toward
/// its mean swing.
#[test]
fn dice_moves_lean_toward_the_taste_profile() {
    let roll = |with: bool, mv: &str| {
        let (mut core, slot) = dice_fixture(with);
        let v = dispatch(
            &mut core,
            Command::Dice {
                slot,
                clip: None,
                strength: 0.5,
                seed: Some(3),
                focus: None,
                use_taste: None,
                variation: Some(mv.to_string()),
            },
        );
        let pid = v["pattern_id"].as_str().expect("pattern_id").to_string();
        let pat = core.project().patterns[&pid].clone();
        (v, pat)
    };
    let (v, with) = roll(true, "fill");
    assert_eq!(v["taste_used"], true);
    let (v0, without) = roll(false, "fill");
    assert_eq!(v0["taste_used"], false);
    let mean =
        |p: &rdaw_core::Pattern| p.notes.iter().map(|n| n.vel).sum::<f64>() / p.notes.len() as f64;
    let target = 51.0 / 127.0;
    assert!((mean(&with) - target).abs() < (mean(&without) - target).abs());
    let (_, g_with) = roll(true, "groove");
    let (_, g_without) = roll(false, "groove");
    assert!((g_with.swing - 0.6).abs() < (g_without.swing - 0.6).abs());
}
