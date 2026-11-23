//! M1-2 acceptance tests: `add_notes` / `remove_notes` / `update_notes` /
//! `add_pattern_clip`, the `get_track` / `get_pattern` / `get_transport` /
//! `list_audio_devices` queries, and the transport + settings command
//! shapes (docs/milestones.md:46-55).

use rdaw_core::{
    AudioDeviceInfo, Clip, Command, Core, LoopRegion, Metronome, NewNote, NoteUpdate, Origin,
    Query, BAR_TICKS,
};
use serde_json::json;
use tempfile::TempDir;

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

/// `create_pattern` with defaults; returns `(pattern_id, slot_id)`.
fn create_pattern(core: &mut Core, track: &str) -> (String, String) {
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
    (
        r.value["pattern_id"]
            .as_str()
            .expect("pattern_id")
            .to_string(),
        r.value["slot_id"].as_str().expect("slot_id").to_string(),
    )
}

fn note(key: u64, start: u64, len: u64) -> NewNote {
    NewNote {
        key,
        start,
        len,
        vel: None,
        detune: None,
    }
}

#[test]
fn four_on_the_floor_via_commands() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core);
    let (pattern, slot) = create_pattern(&mut core, &track);

    // Kick (GM 36) on every quarter note of the one-bar pattern.
    let r = core
        .dispatch(
            Command::AddNotes {
                pattern: pattern.clone(),
                notes: [0, 960, 1920, 2880]
                    .into_iter()
                    .map(|s| note(36, s, 240))
                    .collect(),
            },
            user(),
        )
        .expect("add_notes");
    let note_ids = r.value["note_ids"].as_array().expect("note_ids array");
    assert_eq!(note_ids.len(), 4, "{note_ids:?}");

    let r = core
        .dispatch(
            Command::AddPatternClip {
                track: track.clone(),
                slot: Some(slot.clone()),
                pattern: None,
                start: 0,
                len: None,
            },
            user(),
        )
        .expect("add_pattern_clip");
    let clip_id = r.value["clip_id"].as_str().expect("clip_id").to_string();

    // get_pattern reads the four kicks back in input order.
    let g = core
        .query(Query::GetPattern {
            pattern: pattern.clone(),
        })
        .expect("get_pattern");
    let notes = g["pattern"]["notes"].as_array().expect("notes array");
    assert_eq!(notes.len(), 4, "{notes:?}");
    for (i, (&start, id)) in [0u64, 960, 1920, 2880]
        .iter()
        .zip(note_ids.iter())
        .enumerate()
    {
        assert_eq!(notes[i]["id"], *id, "note {i} id");
        assert_eq!(notes[i]["key"], json!(36), "note {i} key");
        assert_eq!(notes[i]["start"], json!(start), "note {i} start");
        assert_eq!(notes[i]["len"], json!(240), "note {i} len");
        assert_eq!(notes[i]["vel"], json!(0.8), "note {i} default vel");
        assert_eq!(notes[i]["detune"], json!(0.0), "note {i} default detune");
    }

    // get_track shows the clip (len defaulted to the pattern's one bar)
    // and the slot the track owns.
    let g = core.query(Query::GetTrack { track }).expect("get_track");
    let clips = g["track"]["clips"].as_array().expect("clips array");
    assert_eq!(clips.len(), 1, "{clips:?}");
    assert_eq!(clips[0]["type"], json!("pattern_clip"));
    assert_eq!(clips[0]["id"], json!(clip_id));
    assert_eq!(clips[0]["slot"], json!(slot));
    assert_eq!(clips[0]["start"], json!(0));
    assert_eq!(clips[0]["len"], json!(BAR_TICKS));
    assert_eq!(clips[0]["muted"], json!(false));
    let slots = g["slots"].as_array().expect("slots array");
    assert_eq!(slots.len(), 1, "{slots:?}");
    assert_eq!(slots[0]["id"], json!(slot));
}

#[test]
fn add_notes_rejects_bad_index_with_range() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core);
    let (pattern, _) = create_pattern(&mut core, &track); // length 3840

    // Bad key at index 1: message names notes[1] and the 0–127 range.
    let e = core
        .dispatch(
            Command::AddNotes {
                pattern: pattern.clone(),
                notes: vec![note(36, 0, 240), note(200, 0, 240)],
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("notes[1]"), "{}", e.message);
    assert!(e.message.contains("127"), "{}", e.message);

    // start == length_ticks is out of range.
    let e = core
        .dispatch(
            Command::AddNotes {
                pattern: pattern.clone(),
                notes: vec![note(36, BAR_TICKS, 240)],
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("notes[0].start"), "{}", e.message);
    assert!(e.message.contains("3840"), "{}", e.message);

    // len 0 / vel > 1 / NaN detune each name their field.
    for (n, field) in [
        (note(36, 0, 0), "len"),
        (
            NewNote {
                vel: Some(1.5),
                ..note(36, 0, 240)
            },
            "vel",
        ),
        (
            NewNote {
                detune: Some(f32::NAN),
                ..note(36, 0, 240)
            },
            "detune",
        ),
    ] {
        let e = core
            .dispatch(
                Command::AddNotes {
                    pattern: pattern.clone(),
                    notes: vec![n],
                },
                user(),
            )
            .unwrap_err();
        assert_eq!(e.code, "invalid_args");
        assert!(
            e.message.contains(&format!("notes[0].{field}")),
            "{field}: {}",
            e.message
        );
    }

    // An empty notes array and an unknown pattern are LLM-friendly errors.
    let e = core
        .dispatch(
            Command::AddNotes {
                pattern: pattern.clone(),
                notes: vec![],
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    let e = core
        .dispatch(
            Command::AddNotes {
                pattern: "ghost".to_string(),
                notes: vec![note(36, 0, 240)],
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(&pattern), "{}", e.message);

    // Rejected calls wrote nothing.
    assert!(core.project().patterns[&pattern].notes.is_empty());
}

#[test]
fn update_and_remove_notes_round_trip() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core);
    let (pattern, _) = create_pattern(&mut core, &track);

    let r = core
        .dispatch(
            Command::AddNotes {
                pattern: pattern.clone(),
                notes: vec![note(36, 0, 240), note(38, 960, 240), note(36, 1920, 240)],
            },
            user(),
        )
        .unwrap();
    let ids: Vec<String> = r.value["note_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids.len(), 3);

    // Partial update: only the given fields change.
    let r = core
        .dispatch(
            Command::UpdateNotes {
                pattern: pattern.clone(),
                updates: vec![NoteUpdate {
                    id: ids[1].clone(),
                    key: Some(39),
                    start: Some(480),
                    len: None,
                    vel: Some(0.5),
                    detune: Some(1.0),
                }],
            },
            user(),
        )
        .expect("update_notes");
    assert_eq!(r.value, json!({ "updated": 1 }));

    let g = core
        .query(Query::GetPattern {
            pattern: pattern.clone(),
        })
        .unwrap();
    let n = &g["pattern"]["notes"][1];
    assert_eq!(n["id"], json!(ids[1]));
    assert_eq!(n["key"], json!(39));
    assert_eq!(n["start"], json!(480));
    assert_eq!(n["len"], json!(240), "untouched len keeps its value");
    assert_eq!(n["vel"], json!(0.5));
    assert_eq!(n["detune"], json!(1.0));

    // Unknown update id errors and lists valid ids.
    let e = core
        .dispatch(
            Command::UpdateNotes {
                pattern: pattern.clone(),
                updates: vec![NoteUpdate {
                    id: "ghost".to_string(),
                    key: None,
                    start: None,
                    len: None,
                    vel: Some(0.5),
                    detune: None,
                }],
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("updates[0]"), "{}", e.message);
    assert!(e.message.contains(&ids[0]), "{}", e.message);

    // Out-of-range update field names updates[<i>] + the range.
    let e = core
        .dispatch(
            Command::UpdateNotes {
                pattern: pattern.clone(),
                updates: vec![NoteUpdate {
                    id: ids[0].clone(),
                    key: None,
                    start: None,
                    len: None,
                    vel: Some(2.0),
                    detune: None,
                }],
            },
            user(),
        )
        .unwrap_err();
    assert!(e.message.contains("updates[0].vel"), "{}", e.message);
    assert!(e.message.contains("0"), "{}", e.message);

    // Remove two; one remains. Unknown remove ids list the valid ones.
    let r = core
        .dispatch(
            Command::RemoveNotes {
                pattern: pattern.clone(),
                note_ids: vec![ids[0].clone(), ids[2].clone()],
            },
            user(),
        )
        .expect("remove_notes");
    assert_eq!(r.value, json!({ "removed": 2 }));
    let g = core
        .query(Query::GetPattern {
            pattern: pattern.clone(),
        })
        .unwrap();
    let notes = g["pattern"]["notes"].as_array().unwrap();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0]["id"], json!(ids[1]));

    let e = core
        .dispatch(
            Command::RemoveNotes {
                pattern: pattern.clone(),
                note_ids: vec!["ghost".to_string()],
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(&ids[1]), "{}", e.message);

    // Undo restores the two removed notes (whole call = one undo step).
    core.dispatch(Command::Undo {}, user()).unwrap();
    let g = core
        .query(Query::GetPattern {
            pattern: pattern.clone(),
        })
        .unwrap();
    assert_eq!(g["pattern"]["notes"].as_array().unwrap().len(), 3);
}

#[test]
fn add_pattern_clip_wrong_track_lists_slots() {
    let mut core = Core::new_empty();
    let track_a = add_track(&mut core);
    let track_b = add_track(&mut core);
    let (pattern_a, slot_a) = create_pattern(&mut core, &track_a);
    let (_, slot_b) = create_pattern(&mut core, &track_b);

    // slot_a belongs to track A; placing it on B errors and lists B's slots.
    let e = core
        .dispatch(
            Command::AddPatternClip {
                track: track_b.clone(),
                slot: Some(slot_a.clone()),
                pattern: None,
                start: 0,
                len: None,
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(&slot_b), "{}", e.message);

    // Same for the pattern shorthand: pattern_a's slot is on A.
    let e = core
        .dispatch(
            Command::AddPatternClip {
                track: track_b.clone(),
                slot: None,
                pattern: Some(pattern_a.clone()),
                start: 0,
                len: None,
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(&slot_b), "{}", e.message);

    // Exactly one of slot/pattern must be passed.
    for (slot, pattern) in [
        (Some(slot_a.clone()), Some(pattern_a.clone())),
        (None, None),
    ] {
        let e = core
            .dispatch(
                Command::AddPatternClip {
                    track: track_a.clone(),
                    slot,
                    pattern,
                    start: 0,
                    len: None,
                },
                user(),
            )
            .unwrap_err();
        assert_eq!(e.code, "invalid_args");
        assert!(e.message.contains("exactly one"), "{}", e.message);
    }

    // Unknown track / unknown pattern list the valid ids.
    let e = core
        .dispatch(
            Command::AddPatternClip {
                track: "ghost".to_string(),
                slot: Some(slot_a.clone()),
                pattern: None,
                start: 0,
                len: None,
            },
            user(),
        )
        .unwrap_err();
    assert!(e.message.contains(&track_a), "{}", e.message);
    let e = core
        .dispatch(
            Command::AddPatternClip {
                track: track_a.clone(),
                slot: None,
                pattern: Some("ghost".to_string()),
                start: 0,
                len: None,
            },
            user(),
        )
        .unwrap_err();
    assert!(e.message.contains(&pattern_a), "{}", e.message);

    // len must be > 0.
    let e = core
        .dispatch(
            Command::AddPatternClip {
                track: track_a.clone(),
                slot: Some(slot_a.clone()),
                pattern: None,
                start: 0,
                len: Some(0),
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");

    // The pattern shorthand works on the right track and keeps the slot.
    let r = core
        .dispatch(
            Command::AddPatternClip {
                track: track_a.clone(),
                slot: None,
                pattern: Some(pattern_a),
                start: BAR_TICKS,
                len: Some(480),
            },
            user(),
        )
        .expect("add_pattern_clip by pattern");
    let clip_id = r.value["clip_id"].as_str().unwrap().to_string();
    let g = core.query(Query::GetTrack { track: track_a }).unwrap();
    let clips = g["track"]["clips"].as_array().unwrap();
    assert_eq!(clips.len(), 1);
    assert_eq!(clips[0]["id"], json!(clip_id));
    assert_eq!(clips[0]["slot"], json!(slot_a));
    assert_eq!(clips[0]["start"], json!(BAR_TICKS));
    assert_eq!(clips[0]["len"], json!(480));
}

#[test]
fn undo_skips_metronome_and_loop() {
    let mut core = Core::new_empty();
    core.dispatch(Command::SetTempo { bpm: 120.0 }, user())
        .unwrap();
    core.dispatch(Command::SetMetronome { enabled: true }, user())
        .unwrap();
    core.dispatch(
        Command::SetLoop {
            start: Some(0),
            end: Some(BAR_TICKS),
            clear: None,
        },
        user(),
    )
    .unwrap();
    assert_eq!(core.project().tempo_bpm, 120.0);

    // One undo reverts tempo — the metronome/loop commits never entered
    // the undo stack.
    let r = core.dispatch(Command::Undo {}, user()).unwrap();
    assert_eq!(r.value, json!({ "undone": true }));
    let p = core.project();
    assert_eq!(p.tempo_bpm, 90.0, "undo must revert the tempo");
    assert!(p.metronome.enabled, "metronome must survive undo");
    assert_eq!(
        p.loop_region,
        Some(LoopRegion {
            start: 0,
            end: BAR_TICKS
        }),
        "loop must survive undo"
    );

    // Nothing else undoable: the next undo is a clean no-op, not a skip
    // that eats a transport entry.
    let r = core.dispatch(Command::Undo {}, user()).unwrap();
    assert_eq!(r.value, json!({ "undone": false }));

    // set_loop validation: end must be > start; clear can't mix with
    // start/end; clear removes the region.
    let e = core
        .dispatch(
            Command::SetLoop {
                start: Some(100),
                end: Some(100),
                clear: None,
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("end"), "{}", e.message);
    let e = core
        .dispatch(
            Command::SetLoop {
                start: Some(0),
                end: Some(10),
                clear: Some(true),
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    core.dispatch(
        Command::SetLoop {
            start: None,
            end: None,
            clear: Some(true),
        },
        user(),
    )
    .unwrap();
    assert_eq!(core.project().loop_region, None);
}

#[test]
fn transport_state_not_in_snapshot() {
    let mut core = Core::new_empty();
    core.dispatch(Command::Play {}, user()).unwrap();
    core.dispatch(Command::SetPlayhead { ticks: 1920 }, user())
        .unwrap();
    core.dispatch(Command::SetMetronome { enabled: true }, user())
        .unwrap();
    core.dispatch(
        Command::SetLoop {
            start: Some(0),
            end: Some(BAR_TICKS),
            clear: None,
        },
        user(),
    )
    .unwrap();

    let t = core.query(Query::GetTransport {}).unwrap();
    assert_eq!(t["playing"], json!(true));
    assert_eq!(t["playhead_ticks"], json!(1920));
    assert_eq!(t["metronome"], json!({ "enabled": true }));
    assert_eq!(t["loop_region"], json!({ "start": 0, "end": BAR_TICKS }));
    assert_eq!(t["audio_device"], json!(null));

    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("song");
    core.dispatch(
        Command::SaveProject {
            path: Some(dir.to_string_lossy().into_owned()),
        },
        user(),
    )
    .unwrap();

    // Runtime state is not saved: a reopened project is stopped at 0,
    // while the doc fields (loop, metronome) persist.
    let mut core2 = Core::new_empty();
    core2
        .dispatch(
            Command::OpenProject {
                path: dir.to_string_lossy().into_owned(),
            },
            user(),
        )
        .unwrap();
    let t = core2.query(Query::GetTransport {}).unwrap();
    assert_eq!(t["playing"], json!(false));
    assert_eq!(t["playhead_ticks"], json!(0));
    assert_eq!(t["metronome"], json!({ "enabled": true }));
    assert_eq!(t["loop_region"], json!({ "start": 0, "end": BAR_TICKS }));
    assert!(!core2.transport().playing, "transport accessor agrees");
}

#[test]
fn audio_device_and_transport_queries() {
    let mut core = Core::new_empty();

    // No host injection yet: empty list, null current.
    let r = core.query(Query::ListAudioDevices {}).unwrap();
    assert_eq!(r["devices"], json!([]));
    assert_eq!(r["current"], json!(null));

    // With the host's list injected a listed id selects; null selects
    // the system default. (C-48: a non-null id while the list is empty
    // is rejected — see set_audio_device_rejects_id_when_no_devices.)
    core.set_audio_devices(vec![AudioDeviceInfo {
        id: "hw:0".to_string(),
        name: "HW 0".to_string(),
        is_default: true,
    }]);
    core.dispatch(
        Command::SetAudioDevice {
            id: Some("hw:0".to_string()),
        },
        user(),
    )
    .unwrap();
    let r = core.query(Query::ListAudioDevices {}).unwrap();
    assert_eq!(r["current"], json!("hw:0"));
    core.dispatch(Command::SetAudioDevice { id: None }, user())
        .unwrap();
    let r = core.query(Query::GetTransport {}).unwrap();
    assert_eq!(r["audio_device"], json!(null));

    // Once the host reports devices, unknown ids error and list them.
    core.set_audio_devices(vec![
        AudioDeviceInfo {
            id: "d1".to_string(),
            name: "Speakers".to_string(),
            is_default: true,
        },
        AudioDeviceInfo {
            id: "d2".to_string(),
            name: "Headphones".to_string(),
            is_default: false,
        },
    ]);
    let r = core.query(Query::ListAudioDevices {}).unwrap();
    assert_eq!(r["devices"].as_array().unwrap().len(), 2);
    assert_eq!(r["devices"][0]["id"], json!("d1"));
    assert_eq!(r["devices"][0]["is_default"], json!(true));
    let e = core
        .dispatch(
            Command::SetAudioDevice {
                id: Some("nope".to_string()),
            },
            user(),
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("d1"), "{}", e.message);
    core.dispatch(
        Command::SetAudioDevice {
            id: Some("d2".to_string()),
        },
        user(),
    )
    .unwrap();
    let r = core.query(Query::GetTransport {}).unwrap();
    assert_eq!(r["audio_device"], json!("d2"));

    // play/stop/set_playhead are runtime-only and non-undoable.
    core.dispatch(Command::Play {}, user()).unwrap();
    core.dispatch(Command::SetPlayhead { ticks: 240 }, user())
        .unwrap();
    assert!(core.transport().playing);
    assert_eq!(core.transport().playhead_ticks, 240);
    core.dispatch(Command::Stop {}, user()).unwrap();
    assert!(!core.transport().playing);
    assert_eq!(
        core.transport().playhead_ticks,
        0,
        "stop returns the playhead to where play began"
    );
    // No doc ops were written by any of these: still nothing to undo.
    let r = core.dispatch(Command::Undo {}, user()).unwrap();
    assert_eq!(r.value, json!({ "undone": false }));
}

#[test]
fn clip_materializes_alongside_track() {
    // Sanity: the clip written by add_pattern_clip materializes as a
    // PatternClip on the track with a live slot.
    let mut core = Core::new_empty();
    let track = add_track(&mut core);
    let (_, slot) = create_pattern(&mut core, &track);
    core.dispatch(
        Command::AddPatternClip {
            track: track.clone(),
            slot: Some(slot.clone()),
            pattern: None,
            start: 0,
            len: None,
        },
        user(),
    )
    .unwrap();
    let t = &core.project().tracks[0];
    assert_eq!(t.clips.len(), 1);
    let Clip::PatternClip { slot: s, len, .. } = &t.clips[0] else {
        panic!("expected pattern clip")
    };
    assert_eq!(s, &slot);
    assert_eq!(*len, BAR_TICKS);

    // Metronome/loop defaults materialize clean.
    assert_eq!(core.project().metronome, Metronome { enabled: false });
    assert_eq!(core.project().loop_region, None);
}
