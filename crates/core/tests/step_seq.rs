//! M2-1 acceptance tests: `set_swing`, `set_pattern_length`,
//! `set_row_length`, `toggle_step` and polymeter writes
//! (docs/milestones.md:59-67 — "Polymeter 12-over-16 writes the right
//! ticks").

use std::collections::BTreeMap;

use loro::{LoroList, LoroMap};
use rdaw_core::{Clip, Command, Core, Origin, ProjectDoc, Query};
use serde_json::json;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

fn add_track(core: &mut Core) -> String {
    let r = core
        .dispatch(
            Command::AddTrack {
                kind: "instrument".to_string(),
                instrument_preset: None,
                name: None,
                index: None,
            },
            user(),
        )
        .expect("add_track");
    r.value["track_id"].as_str().expect("track_id").to_string()
}

/// `create_pattern` with defaults (one bar = 3840 ticks = 16 steps).
fn create_pattern(core: &mut Core, track: &str) -> String {
    let r = core
        .dispatch(
            Command::CreatePattern {
                track: track.to_string(),
                name: None,
                length_ticks: None,
            },
            user(),
        )
        .expect("create_pattern");
    r.value["pattern_id"]
        .as_str()
        .expect("pattern_id")
        .to_string()
}

fn toggle(core: &mut Core, pattern: &str, key: u64, step: u64) -> serde_json::Value {
    core.dispatch(
        Command::ToggleStep {
            pattern: pattern.to_string(),
            key,
            step,
            vel: None,
            detune: None,
        },
        user(),
    )
    .expect("toggle_step")
    .value
}

/// Sorted `start` ticks of every note for `key` in the pattern.
fn note_starts(core: &Core, pattern: &str, key: u64) -> Vec<u64> {
    let g = core
        .query(Query::GetPattern {
            pattern: pattern.to_string(),
        })
        .expect("get_pattern");
    let mut starts: Vec<u64> = g["pattern"]["notes"]
        .as_array()
        .expect("notes array")
        .iter()
        .filter(|n| n["key"].as_u64() == Some(key))
        .map(|n| n["start"].as_u64().expect("start"))
        .collect();
    starts.sort_unstable();
    starts
}

#[test]
fn polymeter_12_over_16_writes_the_right_ticks() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core);
    let pattern = create_pattern(&mut core, &track); // 16 steps

    core.dispatch(
        Command::SetRowLength {
            pattern: pattern.clone(),
            key: 36,
            steps: Some(12),
        },
        user(),
    )
    .expect("set_row_length 12");

    // Row of 12 over a 16-step pattern: step 0 covers positions
    // p ≡ 0 (mod 12) → steps 0 and 12 → ticks 0 and 2880.
    let r = toggle(&mut core, &pattern, 36, 0);
    assert_eq!(r["on"], json!(true));
    assert_eq!(r["note_ids"].as_array().expect("ids").len(), 2);
    assert_eq!(note_starts(&core, &pattern, 36), [0, 2880]);

    // Step 3 covers p ≡ 3 (mod 12) → steps 3 and 15 → ticks 720, 3600.
    let r = toggle(&mut core, &pattern, 36, 3);
    assert_eq!(r["on"], json!(true));
    assert_eq!(r["note_ids"].as_array().expect("ids").len(), 2);
    assert_eq!(note_starts(&core, &pattern, 36), [0, 720, 2880, 3600]);

    // Toggling step 0 again removes both of its notes, leaving step 3's.
    let r = toggle(&mut core, &pattern, 36, 0);
    assert_eq!(r["on"], json!(false));
    assert_eq!(r["note_ids"].as_array().expect("ids").len(), 2);
    assert_eq!(note_starts(&core, &pattern, 36), [720, 3600]);
}

#[test]
fn toggle_step_round_trips_and_undoes() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core);
    let pattern = create_pattern(&mut core, &track); // 16 steps, default rows

    // Default row length = pattern length: step 4 covers only step 4.
    let r = toggle(&mut core, &pattern, 36, 4);
    assert_eq!(r["on"], json!(true));
    let ids: Vec<String> = r["note_ids"]
        .as_array()
        .expect("ids")
        .iter()
        .map(|v| v.as_str().expect("id").to_string())
        .collect();
    assert_eq!(ids.len(), 1);
    assert_eq!(note_starts(&core, &pattern, 36), [960]);

    // vel/detune land on the written note.
    let g = core
        .query(Query::GetPattern {
            pattern: pattern.clone(),
        })
        .expect("get_pattern");
    let note = &g["pattern"]["notes"][0];
    assert_eq!(note["id"], json!(ids[0]));
    assert_eq!(note["vel"], json!(0.8));
    assert_eq!(note["detune"], json!(0.0));
    assert_eq!(note["len"], json!(240));

    // One undo removes the whole toggle.
    let r = core.dispatch(Command::Undo {}, user()).expect("undo");
    assert_eq!(r.value["undone"], json!(true));
    assert_eq!(note_starts(&core, &pattern, 36), Vec::<u64>::new());

    // Redo puts it back; toggling again removes it and reports the id.
    let r = core.dispatch(Command::Redo {}, user()).expect("redo");
    assert_eq!(r.value["redone"], json!(true));
    assert_eq!(note_starts(&core, &pattern, 36), [960]);

    let r = toggle(&mut core, &pattern, 36, 4);
    assert_eq!(r["on"], json!(false));
    assert_eq!(r["note_ids"], json!(ids));
    assert_eq!(note_starts(&core, &pattern, 36), Vec::<u64>::new());
}

#[test]
fn set_swing_validates_range() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core);
    let pattern = create_pattern(&mut core, &track);

    let r = core
        .dispatch(
            Command::SetSwing {
                pattern: pattern.clone(),
                amount: 0.5,
            },
            user(),
        )
        .expect("set_swing 0.5");
    assert_eq!(r.value["swing"], json!(0.5));
    let g = core
        .query(Query::GetPattern {
            pattern: pattern.clone(),
        })
        .expect("get_pattern");
    assert_eq!(g["pattern"]["swing"], json!(0.5));

    for bad in [1.5, -0.1, f64::NAN, f64::INFINITY] {
        let e = core
            .dispatch(
                Command::SetSwing {
                    pattern: pattern.clone(),
                    amount: bad,
                },
                user(),
            )
            .expect_err("out-of-range swing must error");
        assert!(
            e.to_string().contains("between 0 and 1"),
            "error names the range: {e}"
        );
    }

    // Unknown pattern id errors and lists the valid ones.
    let e = core
        .dispatch(
            Command::SetSwing {
                pattern: "nope".to_string(),
                amount: 0.5,
            },
            user(),
        )
        .expect_err("unknown pattern");
    assert!(
        e.to_string().contains(&pattern),
        "error lists valid pattern ids: {e}"
    );
}

#[test]
fn set_pattern_length_keeps_notes_beyond_end() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core);
    let pattern = create_pattern(&mut core, &track); // 16 steps
    toggle(&mut core, &pattern, 36, 12); // note at 2880

    // Shrink to 8 steps: the note at 2880 is past the end but survives.
    let r = core
        .dispatch(
            Command::SetPatternLength {
                pattern: pattern.clone(),
                length_ticks: 1920,
                resize_clips: None,
            },
            user(),
        )
        .expect("set_pattern_length 1920");
    assert_eq!(r.value["length_ticks"], json!(1920));
    assert_eq!(
        note_starts(&core, &pattern, 36),
        [2880],
        "note beyond the new length stays in the doc"
    );

    // Growing back restores it — still the same note, not a new write.
    core.dispatch(
        Command::SetPatternLength {
            pattern: pattern.clone(),
            length_ticks: 3840,
            resize_clips: None,
        },
        user(),
    )
    .expect("set_pattern_length 3840");
    assert_eq!(note_starts(&core, &pattern, 36), [2880]);

    // Same validation rules as create_pattern.
    for bad in [0, 100, 3841, 245761] {
        let e = core
            .dispatch(
                Command::SetPatternLength {
                    pattern: pattern.clone(),
                    length_ticks: bad,
                    resize_clips: None,
                },
                user(),
            )
            .expect_err("bad length must error");
        assert!(
            e.to_string().contains("multiple of 240"),
            "error names the rule: {e}"
        );
    }
}

/// A one-bar pattern + slot plus a one-bar clip on it — the fixture for
/// the linked-clip `set_pattern_length` tests. Returns (pattern, clip).
fn pattern_with_clip(core: &mut Core) -> (String, String) {
    let track = add_track(core);
    let pattern = create_pattern(core, &track);
    let clip = core
        .dispatch(
            Command::AddPatternClip {
                track,
                slot: None,
                pattern: Some(pattern.clone()),
                start: 0,
                len: None,
            },
            user(),
        )
        .expect("add_pattern_clip")
        .value["clip_id"]
        .as_str()
        .expect("clip_id")
        .to_string();
    (pattern, clip)
}

/// The materialized `len` of a pattern clip.
fn clip_len(core: &Core, clip: &str) -> u64 {
    core.project()
        .tracks
        .iter()
        .flat_map(|t| t.clips.iter())
        .find_map(|c| match c {
            Clip::PatternClip { id, len, .. } if id == clip => Some(*len),
            _ => None,
        })
        .expect("clip materialized")
}

#[test]
fn set_pattern_length_reports_shorter_clips() {
    let mut core = Core::new_empty();
    let (pattern, clip) = pattern_with_clip(&mut core); // 1-bar pattern + clip

    // Growing without resize_clips leaves the clip at the old length —
    // the reply names it and explains the fix.
    let r = core
        .dispatch(
            Command::SetPatternLength {
                pattern: pattern.clone(),
                length_ticks: 7680,
                resize_clips: None,
            },
            user(),
        )
        .expect("set_pattern_length 7680");
    assert_eq!(r.value["length_ticks"], json!(7680));
    assert_eq!(r.value["shorter_clips"], json!([clip.as_str()]));
    assert_eq!(r.value["resized_clips"], json!([]));
    let hint = r.value["hint"].as_str().expect("hint");
    assert!(hint.contains(&clip), "hint names the clip id: {hint}");
    assert!(hint.contains("resize_clips"), "hint names the fix: {hint}");
    assert_eq!(clip_len(&core, &clip), 3840, "clip keeps its length");
}

#[test]
fn set_pattern_length_resize_clips_grows_linked_clips_in_one_undo() {
    let mut core = Core::new_empty();
    let (pattern, clip) = pattern_with_clip(&mut core);

    let r = core
        .dispatch(
            Command::SetPatternLength {
                pattern: pattern.clone(),
                length_ticks: 7680,
                resize_clips: Some(true),
            },
            user(),
        )
        .expect("set_pattern_length resize_clips");
    assert_eq!(r.value["length_ticks"], json!(7680));
    assert_eq!(r.value["resized_clips"], json!([clip.as_str()]));
    assert_eq!(r.value["shorter_clips"], json!([]));
    assert!(r.value["hint"].is_null(), "no hint left: {}", r.value);
    assert_eq!(clip_len(&core, &clip), 7680, "clip grew with the pattern");
    assert_eq!(core.project().patterns[&pattern].length_ticks, 7680);

    // Pattern + clip were one commit: a single undo restores both.
    let r = core.dispatch(Command::Undo {}, user()).expect("undo");
    assert_eq!(r.value["undone"], json!(true));
    assert_eq!(core.project().patterns[&pattern].length_ticks, 3840);
    assert_eq!(clip_len(&core, &clip), 3840);
}

#[test]
fn set_pattern_length_ignores_clips_of_inactive_alternatives() {
    let mut core = Core::new_empty();
    let (pattern, clip) = pattern_with_clip(&mut core);
    // Push a second variant onto the clip's slot and make it active —
    // the clip now plays the alternative, not `pattern`.
    let slot = core
        .project()
        .slots
        .values()
        .find(|s| s.variants.iter().any(|v| v == &pattern))
        .expect("slot holding the pattern")
        .id
        .clone();
    core.dispatch(
        Command::AddAlternative {
            slot: slot.clone(),
            from: Some("copy_active".to_string()),
            pattern_id: None,
        },
        user(),
    )
    .expect("add_alternative");

    let r = core
        .dispatch(
            Command::SetPatternLength {
                pattern: pattern.clone(),
                length_ticks: 7680,
                resize_clips: Some(true),
            },
            user(),
        )
        .expect("set_pattern_length on inactive variant");
    assert_eq!(r.value["length_ticks"], json!(7680));
    assert_eq!(r.value["resized_clips"], json!([]));
    assert_eq!(r.value["shorter_clips"], json!([]));
    assert!(r.value["hint"].is_null(), "no hint: {}", r.value);
    assert_eq!(clip_len(&core, &clip), 3840, "clip untouched");
}

#[test]
fn set_row_length_rejects_out_of_range_and_lists_range() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core);
    let pattern = create_pattern(&mut core, &track); // 16 steps

    for (steps, tag) in [(0u64, "zero"), (17, "above pattern")] {
        let e = core
            .dispatch(
                Command::SetRowLength {
                    pattern: pattern.clone(),
                    key: 36,
                    steps: Some(steps),
                },
                user(),
            )
            .expect_err("out-of-range steps must error");
        assert!(
            e.to_string().contains("between 1 and 16"),
            "{tag}: error names the range: {e}"
        );
    }

    let e = core
        .dispatch(
            Command::SetRowLength {
                pattern: pattern.clone(),
                key: 200,
                steps: Some(12),
            },
            user(),
        )
        .expect_err("key > 127 must error");
    assert!(
        e.to_string().contains("0–127") || e.to_string().contains("0-127"),
        "error names the key range: {e}"
    );

    // Set → reset via steps:null → row is back to the pattern length.
    let r = core
        .dispatch(
            Command::SetRowLength {
                pattern: pattern.clone(),
                key: 36,
                steps: Some(12),
            },
            user(),
        )
        .expect("set_row_length 12");
    assert_eq!(r.value["row_length"], json!(12));

    let r = core
        .dispatch(
            Command::SetRowLength {
                pattern: pattern.clone(),
                key: 36,
                steps: None,
            },
            user(),
        )
        .expect("set_row_length reset");
    assert_eq!(r.value["row_length"], json!(16));

    // A reset on an already-default row is a no-op: still reports the
    // effective length, and does not error.
    let r = core
        .dispatch(
            Command::SetRowLength {
                pattern: pattern.clone(),
                key: 36,
                steps: None,
            },
            user(),
        )
        .expect("idempotent reset");
    assert_eq!(r.value["row_length"], json!(16));
    assert!(!r.changed);
}

#[test]
fn materialize_drops_or_clamps_bad_row_lengths() {
    // Simulate a remote op / hand-edited doc: write a pattern map with a
    // mix of valid and invalid `row_lengths` entries. Materialize must
    // repair every bad one with a warning and never panic.
    let doc = ProjectDoc::new();
    doc.commit(
        Origin::User("peer-x".to_string()),
        "corrupt row_lengths",
        |root| {
            let patterns = root.insert_container("patterns", LoroMap::new())?;
            let pm = patterns.insert_container("p1", LoroMap::new())?;
            pm.insert("id", "p1")?;
            pm.insert("name", "P")?;
            pm.insert("length_ticks", 3840_i64)?; // 16 steps
            pm.insert("swing", 0.0_f64)?;
            pm.insert("origin", "manual")?;
            let rl = pm.insert_container("row_lengths", LoroMap::new())?;
            rl.insert("36", 12_i64)?; // valid
            rl.insert("41", 99_i64)?; // above 16 steps → clamped to 16
            rl.insert("40", 0_i64)?; // non-positive → dropped
            rl.insert("200", 5_i64)?; // key > 127 → dropped
            rl.insert("abc", 5_i64)?; // unparseable key → dropped
            rl.insert("42", "lots")?; // non-integer steps → dropped
            pm.insert_container("notes", LoroList::new())?;
            Ok(())
        },
    )
    .expect("commit corrupt doc");

    let m = doc.materialize();
    let pat = &m.project.patterns["p1"];
    assert_eq!(
        pat.row_lengths,
        BTreeMap::from([(36u8, 12u32), (41u8, 16u32)]),
        "bad entries dropped, oversized clamped"
    );
    assert!(
        m.warnings.len() >= 5,
        "every repair warns: {:?}",
        m.warnings
    );
}
