//! C-125 M6-1 acceptance tests: the slot-stack commands —
//! `add_alternative`, `set_active_alternative`, `set_keeper`,
//! `clean_stack`, `remove_alternative` — and the `get_slot` query
//! (docs/product.md:172-181, docs/architecture.md:107,136).

use rdaw_core::{Clip, Command, Core, NewNote, Origin, Query, BAR_TICKS};
use serde_json::{json, Value};

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

fn dispatch(core: &mut Core, cmd: Command) -> Value {
    core.dispatch(cmd, user()).expect("command").value
}

fn err(core: &mut Core, cmd: Command) -> String {
    core.dispatch(cmd, user())
        .expect_err("must fail")
        .to_string()
}

fn get_slot(core: &Core, slot: &str) -> Value {
    core.query(Query::GetSlot {
        slot: Some(slot.to_string()),
        clip: None,
    })
    .expect("get_slot")
}

fn add_track(core: &mut Core) -> String {
    dispatch(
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
        .to_string()
}

/// `create_pattern` with defaults; returns `(pattern_id, slot_id)`.
fn create_pattern(core: &mut Core, track: &str) -> (String, String) {
    let r = dispatch(
        core,
        Command::CreatePattern {
            track: track.to_string(),
            name: None,
            length_ticks: None,
        },
    );
    (
        r["pattern_id"].as_str().expect("pattern_id").to_string(),
        r["slot_id"].as_str().expect("slot_id").to_string(),
    )
}

fn add_clip(core: &mut Core, track: &str, slot: &str, start: u64) -> String {
    dispatch(
        core,
        Command::AddPatternClip {
            track: track.to_string(),
            slot: Some(slot.to_string()),
            pattern: None,
            start,
            len: None,
        },
    )["clip_id"]
        .as_str()
        .expect("clip_id")
        .to_string()
}

fn note(key: u64, start: u64) -> NewNote {
    NewNote {
        key,
        start,
        len: 240,
        vel: None,
        detune: None,
    }
}

/// A minimal 48 kHz mono i16 WAV, for the audio-clip error path.
fn write_wav(path: &std::path::Path) {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec).expect("wav");
    for i in 0..100_i32 {
        w.write_sample((i * 97 % 1000) as i16).expect("sample");
    }
    w.finalize().expect("finalize");
}

fn add_alternative(
    core: &mut Core,
    slot: &str,
    from: Option<&str>,
    pattern_id: Option<&str>,
) -> Value {
    dispatch(
        core,
        Command::AddAlternative {
            slot: slot.to_string(),
            from: from.map(str::to_string),
            pattern_id: pattern_id.map(str::to_string),
        },
    )
}

/// A track with a one-bar pattern + slot, `notes` notes added, and one
/// clip — the common fixture for the stack tests.
fn track_with_slot(core: &mut Core, notes: &[NewNote]) -> (String, String, String) {
    let track = add_track(core);
    let (pattern, slot) = create_pattern(core, &track);
    if !notes.is_empty() {
        dispatch(
            core,
            Command::AddNotes {
                pattern: pattern.clone(),
                notes: notes.to_vec(),
            },
        );
    }
    (track, pattern, slot)
}

#[test]
fn add_alternative_copy_active_appends_and_activates() {
    let mut core = Core::new_empty();
    let (_track, pattern, slot) = track_with_slot(&mut core, &[note(36, 0), note(38, 960)]);

    let v = add_alternative(&mut core, &slot, Some("copy_active"), None);
    let new_pid = v["pattern_id"].as_str().expect("pattern_id").to_string();
    assert_eq!(v["index"], json!(1));
    assert_ne!(new_pid, pattern);

    let s = get_slot(&core, &slot);
    assert_eq!(s["active"], json!(1));
    assert_eq!(s["variants"].as_array().expect("variants").len(), 2, "{s}");
    assert_eq!(s["variants"][1]["pattern_id"], json!(new_pid));

    // A fresh copy: same notes, new note ids — never a shared reference.
    let project = core.project();
    let (old, new) = (
        project.patterns.get(&pattern).expect("old pattern"),
        project.patterns.get(&new_pid).expect("new pattern"),
    );
    assert_eq!(new.length_ticks, old.length_ticks);
    assert_eq!(new.notes.len(), old.notes.len());
    assert!(new
        .notes
        .iter()
        .zip(&old.notes)
        .all(|(n, o)| n.key == o.key && n.start == o.start && n.len == o.len && n.id != o.id));

    // `from` omitted defaults to copy_active.
    let v = add_alternative(&mut core, &slot, None, None);
    assert_eq!(v["index"], json!(2));
    assert_eq!(core.project().slots[&slot].variants.len(), 3);

    // Unknown slot: the error lists the valid slot ids.
    let e = err(
        &mut core,
        Command::AddAlternative {
            slot: "ghost".to_string(),
            from: None,
            pattern_id: None,
        },
    );
    assert!(e.contains(&slot), "lists the valid slot: {e}");

    // pattern_id without from "pattern" is a fixable error.
    let e = add_alternative_err(&mut core, &slot, Some("copy_active"), Some(&pattern));
    assert!(e.contains("pattern"), "names the right mode: {e}");
}

fn add_alternative_err(
    core: &mut Core,
    slot: &str,
    from: Option<&str>,
    pattern_id: Option<&str>,
) -> String {
    err(
        core,
        Command::AddAlternative {
            slot: slot.to_string(),
            from: from.map(str::to_string),
            pattern_id: pattern_id.map(str::to_string),
        },
    )
}

#[test]
fn add_alternative_empty_and_from_pattern() {
    let mut core = Core::new_empty();
    let (track, pattern, slot) = track_with_slot(&mut core, &[note(36, 0)]);
    // A non-default row setup proves "empty" copies it, not just length.
    dispatch(
        &mut core,
        Command::SetRowLength {
            pattern: pattern.clone(),
            key: 36,
            steps: Some(4),
        },
    );

    // "empty": same length/row setup, no notes.
    let v = add_alternative(&mut core, &slot, Some("empty"), None);
    let empty_pid = v["pattern_id"].as_str().expect("pattern_id").to_string();
    let project = core.project();
    let empty = project.patterns.get(&empty_pid).expect("empty variant");
    assert_eq!(empty.length_ticks, 3840);
    assert_eq!(empty.row_lengths, project.patterns[&pattern].row_lengths);
    assert!(empty.notes.is_empty());
    assert_eq!(project.slots[&slot].active, 1);

    // "pattern": a copy of any project pattern — here a second pattern
    // in its own slot on the same track.
    let (other_pid, _other_slot) = create_pattern(&mut core, &track);
    dispatch(
        &mut core,
        Command::AddNotes {
            pattern: other_pid.clone(),
            notes: vec![note(40, 240), note(40, 720)],
        },
    );
    let v = add_alternative(&mut core, &slot, Some("pattern"), Some(&other_pid));
    let copy_pid = v["pattern_id"].as_str().expect("pattern_id").to_string();
    assert_eq!(v["index"], json!(2));
    assert_ne!(copy_pid, other_pid);
    let project = core.project();
    let copy = project.patterns.get(&copy_pid).expect("copied variant");
    let source = project.patterns.get(&other_pid).expect("source");
    assert_eq!(copy.notes.len(), 2);
    assert!(copy
        .notes
        .iter()
        .zip(&source.notes)
        .all(|(n, o)| n.key == o.key && n.start == o.start && n.id != o.id));

    // Missing/unknown source pattern and unknown mode are fixable errors.
    let e = add_alternative_err(&mut core, &slot, Some("pattern"), None);
    assert!(e.contains("pattern_id"), "names the missing field: {e}");
    let e = add_alternative_err(&mut core, &slot, Some("pattern"), Some("ghost"));
    assert!(e.contains(&other_pid), "lists valid pattern ids: {e}");
    let e = add_alternative_err(&mut core, &slot, Some("bogus"), None);
    for want in ["copy_active", "empty", "pattern"] {
        assert!(e.contains(want), "lists mode {want}: {e}");
    }
}

#[test]
fn set_active_alternative_by_clip_flips_linked_clips() {
    let mut core = Core::new_empty();
    let (track, _pattern, slot) = track_with_slot(&mut core, &[note(36, 0)]);
    let a = add_clip(&mut core, &track, &slot, 0);
    let b = add_clip(&mut core, &track, &slot, BAR_TICKS);
    let alt = add_alternative(&mut core, &slot, Some("empty"), None);
    let alt_pid = alt["pattern_id"].as_str().expect("pattern_id").to_string();
    // Back to the first variant, then flip through clip `a`.
    dispatch(
        &mut core,
        Command::SetActiveAlternative {
            slot: Some(slot.clone()),
            clip: None,
            index: 0,
            quantize: None,
        },
    );
    let v = dispatch(
        &mut core,
        Command::SetActiveAlternative {
            slot: None,
            clip: Some(a.clone()),
            index: 1,
            quantize: None,
        },
    );
    assert_eq!(v["slot_id"], json!(slot));
    assert_eq!(v["index"], json!(1));
    assert_eq!(v["quantize"], json!("bar"), "default quantize");
    // The switch intent is kept for the engine bridge (C-126) —
    // taking it clears it.
    assert_eq!(
        core.take_last_switch(),
        Some((slot.clone(), "bar".to_string()))
    );
    assert_eq!(core.take_last_switch(), None);

    // Both linked clips resolve to the new variant — they share the slot.
    let project = core.project();
    let active_pid = &project.slots[&slot].variants[project.slots[&slot].active];
    assert_eq!(active_pid, &alt_pid);
    for cid in [&a, &b] {
        let s = core
            .query(Query::GetSlot {
                slot: None,
                clip: Some(cid.clone()),
            })
            .expect("get_slot by clip");
        assert_eq!(s["slot_id"], json!(slot));
        assert_eq!(s["active"], json!(1));
    }
    let clip_slot = |cid: &str| {
        project
            .tracks
            .iter()
            .flat_map(|t| &t.clips)
            .find_map(|c| match c {
                Clip::PatternClip { id, slot, .. } if id == cid => Some(slot.clone()),
                _ => None,
            })
            .expect("clip")
    };
    assert_eq!(clip_slot(&a), slot);
    assert_eq!(clip_slot(&b), slot);

    // An audio clip is a take stack, not a slot — clear M7 error.
    let audio_track = dispatch(
        &mut core,
        Command::AddTrack {
            kind: "audio".to_string(),
            instrument_preset: None,
            name: None,
            index: None,
        },
    )["track_id"]
        .as_str()
        .expect("track_id")
        .to_string();
    let dir = std::env::temp_dir().join(format!("rdaw-stacks-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let wav = dir.join("take.wav");
    write_wav(&wav);
    let audio = dispatch(
        &mut core,
        Command::ImportAudio {
            path: wav.to_string_lossy().into_owned(),
        },
    )["audio_id"]
        .as_str()
        .expect("audio_id")
        .to_string();
    let audio_clip = dispatch(
        &mut core,
        Command::AddAudioClip {
            track: audio_track,
            audio,
            start: 0,
            len: None,
        },
    )["clip_id"]
        .as_str()
        .expect("clip_id")
        .to_string();
    let e = err(
        &mut core,
        Command::SetActiveAlternative {
            slot: None,
            clip: Some(audio_clip),
            index: 0,
            quantize: None,
        },
    );
    assert!(e.contains("takes"), "audio clip → takes error: {e}");
    assert!(
        e.contains("set_active_take"),
        "points at set_active_take: {e}"
    );

    // Bad quantize names the valid values.
    let e = err(
        &mut core,
        Command::SetActiveAlternative {
            slot: Some(slot.clone()),
            clip: None,
            index: 1,
            quantize: Some("loop".to_string()),
        },
    );
    for want in ["now", "beat", "bar"] {
        assert!(e.contains(want), "lists quantize {want}: {e}");
    }
}

#[test]
fn set_active_alternative_rejects_bad_index_with_range() {
    let mut core = Core::new_empty();
    let (_track, _pattern, slot) = track_with_slot(&mut core, &[]);
    add_alternative(&mut core, &slot, Some("empty"), None); // variants: 2

    for index in [2_i64, -1] {
        let e = err(
            &mut core,
            Command::SetActiveAlternative {
                slot: Some(slot.clone()),
                clip: None,
                index,
                quantize: None,
            },
        );
        assert!(e.contains("0 and 1"), "states the range: {e}");
        assert!(e.contains(&slot), "names the slot: {e}");
    }

    // Both or neither of slot/clip is a fixable error.
    for (slot_arg, clip_arg) in [(Some(slot.clone()), Some("c".to_string())), (None, None)] {
        let e = err(
            &mut core,
            Command::SetActiveAlternative {
                slot: slot_arg,
                clip: clip_arg,
                index: 0,
                quantize: None,
            },
        );
        assert!(e.contains("exactly one"), "slot+clip rule: {e}");
    }

    // Setting the already-active index is a no-op, not an undo step.
    let undo_before = core.undo_count();
    let v = dispatch(
        &mut core,
        Command::SetActiveAlternative {
            slot: Some(slot.clone()),
            clip: None,
            index: 1,
            quantize: None,
        },
    );
    assert_eq!(v["index"], json!(1));
    assert_eq!(core.undo_count(), undo_before, "no undo step on a no-op");
}

#[test]
fn clean_stack_keeps_only_keeper_and_deletes_patterns() {
    let mut core = Core::new_empty();
    let (_track, pattern, slot) = track_with_slot(&mut core, &[note(36, 0)]);
    let keep = add_alternative(&mut core, &slot, Some("copy_active"), None);
    let drop_pid = add_alternative(&mut core, &slot, Some("empty"), None)["pattern_id"]
        .as_str()
        .expect("pattern_id")
        .to_string();
    let keep_pid = keep["pattern_id"].as_str().expect("pattern_id").to_string();

    dispatch(
        &mut core,
        Command::SetKeeper {
            slot: slot.clone(),
            index: Some(Some(1)),
        },
    );
    let v = dispatch(&mut core, Command::CleanStack { slot: slot.clone() });
    let removed: Vec<&str> = v["removed_pattern_ids"]
        .as_array()
        .expect("removed_pattern_ids")
        .iter()
        .map(|p| p.as_str().expect("pid"))
        .collect();
    assert_eq!(removed, vec![pattern.as_str(), drop_pid.as_str()]);

    let s = get_slot(&core, &slot);
    assert_eq!(s["active"], json!(0));
    assert_eq!(s["keeper"], json!(0));
    let variants = s["variants"].as_array().expect("variants");
    assert_eq!(variants.len(), 1);
    assert_eq!(variants[0]["pattern_id"], json!(keep_pid));

    // Removed patterns are gone from the project; the keeper stays.
    let project = core.project();
    assert!(project.patterns.contains_key(&keep_pid));
    assert!(!project.patterns.contains_key(&pattern));
    assert!(!project.patterns.contains_key(&drop_pid));
}

#[test]
fn clean_stack_without_keeper_is_a_clear_error() {
    let mut core = Core::new_empty();
    let (_track, _pattern, slot) = track_with_slot(&mut core, &[]);
    add_alternative(&mut core, &slot, Some("empty"), None);

    let e = err(&mut core, Command::CleanStack { slot: slot.clone() });
    assert!(e.contains("set_keeper"), "points at set_keeper: {e}");
    assert!(e.contains("0–1"), "lists the valid indices: {e}");
    // The failed call changed nothing.
    assert_eq!(core.project().slots[&slot].variants.len(), 2);
}

#[test]
fn remove_alternative_fixes_active_and_keeper() {
    let mut core = Core::new_empty();
    let (_track, p0, slot) = track_with_slot(&mut core, &[note(36, 0)]);
    let p1 = add_alternative(&mut core, &slot, Some("copy_active"), None)["pattern_id"]
        .as_str()
        .expect("pattern_id")
        .to_string();
    let p2 = add_alternative(&mut core, &slot, Some("empty"), None)["pattern_id"]
        .as_str()
        .expect("pattern_id")
        .to_string();
    // [p0, p1, p2] active 2 — remove the middle variant: active stays
    // on p2 (shifts to index 1) and keeper 2 shifts down to 1.
    dispatch(
        &mut core,
        Command::SetKeeper {
            slot: slot.clone(),
            index: Some(Some(2)),
        },
    );
    let v = dispatch(
        &mut core,
        Command::RemoveAlternative {
            slot: slot.clone(),
            index: 1,
        },
    );
    assert_eq!(v["active"], json!(1));
    assert_eq!(v["keeper"], json!(1));
    assert_eq!(v["removed_pattern_id"], json!(p1));
    let s = get_slot(&core, &slot);
    let pids: Vec<&str> = s["variants"]
        .as_array()
        .expect("variants")
        .iter()
        .map(|v| v["pattern_id"].as_str().expect("pid"))
        .collect();
    assert_eq!(pids, vec![p0.as_str(), p2.as_str()]);
    assert!(!core.project().patterns.contains_key(&p1));

    // Removing the keeper clears it; active before the removed index is
    // untouched.
    dispatch(
        &mut core,
        Command::RemoveAlternative {
            slot: slot.clone(),
            index: 1,
        },
    );
    let s = get_slot(&core, &slot);
    assert_eq!(s["keeper"], json!(null));
    assert_eq!(s["active"], json!(0));
    assert_eq!(s["variants"].as_array().expect("variants").len(), 1, "{s}");
    assert!(!core.project().patterns.contains_key(&p2));
}

#[test]
fn remove_last_alternative_is_refused() {
    let mut core = Core::new_empty();
    let (_track, _pattern, slot) = track_with_slot(&mut core, &[]);
    let e = err(
        &mut core,
        Command::RemoveAlternative {
            slot: slot.clone(),
            index: 0,
        },
    );
    assert!(e.contains("at least one"), "explains the floor: {e}");
    assert!(e.contains("delete the clips"), "suggests the fix: {e}");
    assert_eq!(core.project().slots[&slot].variants.len(), 1);

    // Out-of-range errors state the valid range once the stack grows.
    add_alternative(&mut core, &slot, Some("empty"), None);
    let e = err(
        &mut core,
        Command::RemoveAlternative {
            slot: slot.clone(),
            index: 7,
        },
    );
    assert!(e.contains("0 and 1"), "states the range: {e}");
}

#[test]
fn stack_ops_are_one_undo_step_each() {
    let mut core = Core::new_empty();
    let (_track, _pattern, slot) = track_with_slot(&mut core, &[note(36, 0)]);

    // Each of these snapshots must be exactly restored by ONE undo.
    let before = get_slot(&core, &slot);
    add_alternative(&mut core, &slot, Some("copy_active"), None);
    dispatch(&mut core, Command::Undo {});
    assert_eq!(get_slot(&core, &slot), before, "add_alternative undo");

    add_alternative(&mut core, &slot, Some("empty"), None);
    let before = get_slot(&core, &slot);
    dispatch(
        &mut core,
        Command::SetActiveAlternative {
            slot: Some(slot.clone()),
            clip: None,
            index: 0,
            quantize: None,
        },
    );
    dispatch(&mut core, Command::Undo {});
    assert_eq!(
        get_slot(&core, &slot),
        before,
        "set_active_alternative undo"
    );

    let before = get_slot(&core, &slot);
    dispatch(
        &mut core,
        Command::SetKeeper {
            slot: slot.clone(),
            index: Some(Some(1)),
        },
    );
    dispatch(&mut core, Command::Undo {});
    assert_eq!(get_slot(&core, &slot), before, "set_keeper undo");

    dispatch(
        &mut core,
        Command::SetKeeper {
            slot: slot.clone(),
            index: Some(Some(1)),
        },
    );
    let before = get_slot(&core, &slot);
    dispatch(
        &mut core,
        Command::RemoveAlternative {
            slot: slot.clone(),
            index: 0,
        },
    );
    dispatch(&mut core, Command::Undo {});
    assert_eq!(
        get_slot(&core, &slot),
        before,
        "remove_alternative undo restores variant + pattern"
    );

    let before = get_slot(&core, &slot);
    dispatch(&mut core, Command::CleanStack { slot: slot.clone() });
    assert_eq!(
        get_slot(&core, &slot)["variants"]
            .as_array()
            .expect("v")
            .len(),
        1
    );
    dispatch(&mut core, Command::Undo {});
    assert_eq!(
        get_slot(&core, &slot),
        before,
        "clean_stack undo restores the whole stack"
    );
    assert!(core.undo_count() > 0);
}

#[test]
fn get_slot_lists_variants_and_clips() {
    let mut core = Core::new_empty();
    let (track, pattern, slot) = track_with_slot(&mut core, &[note(36, 0), note(38, 480)]);
    let a = add_clip(&mut core, &track, &slot, 0);
    let b = add_clip(&mut core, &track, &slot, BAR_TICKS);
    let alt = add_alternative(&mut core, &slot, Some("empty"), None);
    let alt_pid = alt["pattern_id"].as_str().expect("pattern_id").to_string();
    dispatch(
        &mut core,
        Command::SetKeeper {
            slot: slot.clone(),
            index: Some(Some(0)),
        },
    );

    let s = get_slot(&core, &slot);
    assert_eq!(s["slot_id"], json!(slot));
    assert_eq!(s["track"], json!(track));
    assert_eq!(s["active"], json!(1));
    assert_eq!(s["keeper"], json!(0));
    let mut clips: Vec<&str> = s["clips"]
        .as_array()
        .expect("clips")
        .iter()
        .map(|c| c.as_str().expect("clip id"))
        .collect();
    clips.sort_unstable();
    let mut want = [a.as_str(), b.as_str()];
    want.sort_unstable();
    assert_eq!(clips, want, "both linked clips listed");

    let variants = s["variants"].as_array().expect("variants");
    assert_eq!(variants.len(), 2);
    assert_eq!(variants[0]["index"], json!(0));
    assert_eq!(variants[0]["pattern_id"], json!(pattern));
    assert_eq!(variants[0]["note_count"], json!(2));
    assert_eq!(variants[0]["length"], json!(3840));
    assert!(!variants[0]["name"].as_str().expect("name").is_empty());
    assert_eq!(variants[0]["origin"]["type"], json!("manual"));
    assert_eq!(variants[1]["index"], json!(1));
    assert_eq!(variants[1]["pattern_id"], json!(alt_pid));
    assert_eq!(variants[1]["note_count"], json!(0));

    // By clip resolves to the same slot; neither/both args error.
    let by_clip = core
        .query(Query::GetSlot {
            slot: None,
            clip: Some(a.clone()),
        })
        .expect("get_slot by clip");
    assert_eq!(by_clip["slot_id"], json!(slot));
    let e = core
        .query(Query::GetSlot {
            slot: None,
            clip: None,
        })
        .expect_err("must fail")
        .to_string();
    assert!(e.contains("exactly one"), "{e}");
    let e = core
        .query(Query::GetSlot {
            slot: Some("ghost".to_string()),
            clip: None,
        })
        .expect_err("must fail")
        .to_string();
    assert!(e.contains(&slot), "lists the valid slot: {e}");
}
