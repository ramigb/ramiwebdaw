//! C-101 M5-1 tests: `remove_track`, `rename_track`, `set_track_color`,
//! `set_track_role`, `move_track`, `set_track_mute`, `set_track_solo` —
//! validation, no-op behaviour, the remove cascade, and undo.

use loro::{LoroList, LoroMap};
use rdaw_core::{
    Clip, Command, Core, CoreError, NewNote, Origin, ProjectDoc, TrackRole, NAME_MAX_CHARS,
    TRACK_COLOR_COUNT,
};
use serde_json::json;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

fn add_track(core: &mut Core, name: Option<&str>) -> String {
    core.dispatch(
        Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: None,
            name: name.map(String::from),
            index: None,
        },
        user(),
    )
    .expect("add_track")
    .value["track_id"]
        .as_str()
        .expect("track_id")
        .to_string()
}

/// Track + one pattern (with a note) + one clip on it, all through
/// commands. Returns `(track_id, pattern_id, slot_id, clip_id)`.
fn seeded_track(core: &mut Core, name: Option<&str>) -> (String, String, String, String) {
    let track = add_track(core, name);
    let r = core
        .dispatch(
            Command::CreatePattern {
                track: track.clone(),
                name: Some("Beat".to_string()),
                length_ticks: None,
            },
            user(),
        )
        .expect("create_pattern");
    let pattern = r.value["pattern_id"].as_str().unwrap().to_string();
    let slot = r.value["slot_id"].as_str().unwrap().to_string();
    core.dispatch(
        Command::AddNotes {
            pattern: pattern.clone(),
            notes: vec![NewNote {
                key: 36,
                start: 0,
                len: 240,
                vel: None,
                detune: None,
            }],
        },
        user(),
    )
    .expect("add_notes");
    let clip = core
        .dispatch(
            Command::AddPatternClip {
                track: track.clone(),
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
        .unwrap()
        .to_string();
    (track, pattern, slot, clip)
}

fn err(core: &mut Core, cmd: Command) -> CoreError {
    core.dispatch(cmd, user()).expect_err("command must fail")
}

// ---- remove_track ----

#[test]
fn remove_track_removes_track_slots_and_patterns() {
    let mut core = Core::new_empty();
    let (victim, pattern, slot, _clip) = seeded_track(&mut core, Some("Victim"));
    let keeper = add_track(&mut core, Some("Keeper"));
    let k = core
        .dispatch(
            Command::CreatePattern {
                track: keeper.clone(),
                name: Some("Keep".to_string()),
                length_ticks: None,
            },
            user(),
        )
        .expect("keeper pattern");
    let keep_pattern = k.value["pattern_id"].as_str().unwrap().to_string();
    let keep_slot = k.value["slot_id"].as_str().unwrap().to_string();

    let r = core
        .dispatch(
            Command::RemoveTrack {
                track: victim.clone(),
            },
            user(),
        )
        .expect("remove_track");
    assert_eq!(r.value, json!({ "removed": true }));
    assert!(r.changed);

    let p = core.project();
    assert_eq!(p.tracks.len(), 1, "only the keeper track remains");
    assert_eq!(p.tracks[0].id, keeper);
    // Victim's slot and pattern are gone with it — no dangling entries.
    assert!(!p.slots.contains_key(&slot), "victim slot must go");
    assert!(!p.patterns.contains_key(&pattern), "victim pattern must go");
    // The keeper's data is untouched.
    assert!(p.slots.contains_key(&keep_slot));
    assert!(p.patterns.contains_key(&keep_pattern));
    assert_eq!(p.slots[&keep_slot].track, keeper);
}

#[test]
fn remove_track_keeps_pattern_held_by_another_tracks_slot() {
    let mut core = Core::new_empty();
    let (victim, pattern, _slot, _clip) = seeded_track(&mut core, Some("Victim"));
    let keeper = add_track(&mut core, Some("Keeper"));

    // A remote peer writes a slot on the keeper that ALSO holds the
    // victim's pattern — commands never produce this, but sync can.
    let peer = ProjectDoc::new();
    peer.import_updates(&core.export_updates(&[]).unwrap())
        .unwrap();
    let slots = peer
        .raw_doc()
        .get_map("project")
        .ensure_mergeable_map("slots")
        .unwrap();
    let s = slots.insert_container("s_shared", LoroMap::new()).unwrap();
    s.insert("id", "s_shared").unwrap();
    s.insert("track", keeper.as_str()).unwrap();
    let v = s.insert_container("variants", LoroList::new()).unwrap();
    v.push(pattern.as_str()).unwrap();
    s.insert("active", 0_i64).unwrap();
    peer.raw_doc().commit();
    let updates = peer.export_updates(&core.version()).unwrap();
    core.import_remote(&updates).unwrap();
    assert!(core.project().slots.contains_key("s_shared"));

    core.dispatch(
        Command::RemoveTrack {
            track: victim.clone(),
        },
        user(),
    )
    .expect("remove_track");

    let p = core.project();
    // The pattern survives because a surviving slot still holds it.
    assert!(
        p.patterns.contains_key(&pattern),
        "shared pattern must survive"
    );
    assert!(p.slots.contains_key("s_shared"), "keeper slot untouched");
    assert_eq!(p.slots["s_shared"].track, keeper);
    assert_eq!(p.tracks.len(), 1);
}

#[test]
fn undo_remove_track_restores_everything() {
    let mut core = Core::new_empty();
    let (track, _pattern, _slot, _clip) = seeded_track(&mut core, Some("Victim"));
    let before = core.project();
    assert_eq!(before.tracks.len(), 1);
    assert_eq!(before.tracks[0].clips.len(), 1);
    assert_eq!(before.patterns.len(), 1);
    assert_eq!(before.slots.len(), 1);
    let undo_depth = core.undo_count();

    core.dispatch(Command::RemoveTrack { track }, user())
        .expect("remove_track");
    let after_remove = core.project();
    assert!(after_remove.tracks.is_empty());
    assert!(after_remove.patterns.is_empty());
    assert!(after_remove.slots.is_empty());

    // ONE undo step restores track, clip, slot and pattern.
    assert_eq!(core.undo_count(), undo_depth + 1);
    let r = core.dispatch(Command::Undo {}, user()).expect("undo");
    assert_eq!(r.value["undone"], json!(true));
    let restored = core.project();
    assert_eq!(restored, before, "undo must restore the whole removal");

    let r = core.dispatch(Command::Redo {}, user()).expect("redo");
    assert_eq!(r.value["redone"], json!(true));
    let p = core.project();
    assert!(p.tracks.is_empty());
    assert!(p.patterns.is_empty());
    assert!(p.slots.is_empty());
}

#[test]
fn remove_track_unknown_track_lists_valid_ids() {
    let mut core = Core::new_empty();
    let (track, _p, _s, _c) = seeded_track(&mut core, Some("Drums"));
    let e = err(
        &mut core,
        Command::RemoveTrack {
            track: "bogus".to_string(),
        },
    );
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("unknown track"), "{e}");
    assert!(e.message.contains(&track), "error must list valid ids: {e}");
}

// ---- rename_track ----

#[test]
fn rename_track_renames_and_trims() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core, Some("Drums"));

    let r = core
        .dispatch(
            Command::RenameTrack {
                track: track.clone(),
                name: "  Bass  ".to_string(),
            },
            user(),
        )
        .expect("rename_track");
    assert_eq!(r.value, json!({ "track_id": track, "name": "Bass" }));
    assert!(r.changed);
    assert_eq!(core.project().tracks[0].name, "Bass");

    // Same name is a no-op: changed:false, no undo step.
    let depth = core.undo_count();
    let r = core
        .dispatch(
            Command::RenameTrack {
                track: track.clone(),
                name: "Bass".to_string(),
            },
            user(),
        )
        .expect("rename no-op");
    assert!(!r.changed);
    assert_eq!(core.undo_count(), depth);

    // Undo restores the old name in one step.
    core.dispatch(Command::Undo {}, user()).unwrap();
    assert_eq!(core.project().tracks[0].name, "Drums");
}

#[test]
fn rename_track_errors() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core, Some("Drums"));

    for (name, why) in [("", "empty"), ("   ", "whitespace-only")] {
        let e = err(
            &mut core,
            Command::RenameTrack {
                track: track.clone(),
                name: name.to_string(),
            },
        );
        assert_eq!(e.code, "invalid_args", "{why}");
        assert!(e.message.contains("must not be empty"), "{why}: {e}");
    }

    let long = "x".repeat(NAME_MAX_CHARS + 1);
    let e = err(
        &mut core,
        Command::RenameTrack {
            track: track.clone(),
            name: long,
        },
    );
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("100"), "must state the limit: {e}");

    let e = err(
        &mut core,
        Command::RenameTrack {
            track: "bogus".to_string(),
            name: "Bass".to_string(),
        },
    );
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(&track), "error must list valid ids: {e}");
}

// ---- set_track_color ----

#[test]
fn set_track_color_sets_and_noops() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core, Some("Drums"));
    let original = core.project().tracks[0].color;

    let r = core
        .dispatch(
            Command::SetTrackColor {
                track: track.clone(),
                color: 3,
            },
            user(),
        )
        .expect("set_track_color");
    assert_eq!(r.value, json!({ "track_id": track, "color": 3 }));
    assert!(r.changed);
    assert_eq!(core.project().tracks[0].color, 3);

    let depth = core.undo_count();
    let r = core
        .dispatch(
            Command::SetTrackColor {
                track: track.clone(),
                color: 3,
            },
            user(),
        )
        .expect("color no-op");
    assert!(!r.changed);
    assert_eq!(core.undo_count(), depth);

    core.dispatch(Command::Undo {}, user()).unwrap();
    assert_eq!(core.project().tracks[0].color, original);
}

#[test]
fn set_track_color_out_of_range_states_range() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core, Some("Drums"));

    for color in [u64::from(TRACK_COLOR_COUNT), 99] {
        let e = err(
            &mut core,
            Command::SetTrackColor {
                track: track.clone(),
                color,
            },
        );
        assert_eq!(e.code, "invalid_args");
        assert!(e.message.contains("0"), "{e}");
        assert!(
            e.message.contains(&(TRACK_COLOR_COUNT - 1).to_string()),
            "must state the valid range: {e}"
        );
    }

    let e = err(
        &mut core,
        Command::SetTrackColor {
            track: "bogus".to_string(),
            color: 0,
        },
    );
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(&track), "{e}");
}

// ---- set_track_role ----

#[test]
fn set_track_role_accepts_every_role() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core, Some("Drums"));

    let mut prev = core.project().tracks[0].role;
    for &role in TrackRole::ALL {
        let r = core
            .dispatch(
                Command::SetTrackRole {
                    track: track.clone(),
                    role: role.as_str().to_string(),
                },
                user(),
            )
            .unwrap_or_else(|e| panic!("role {role:?} must be accepted: {e}"));
        assert_eq!(r.changed, role != prev);
        assert_eq!(core.project().tracks[0].role, role);
        prev = role;
    }

    // Same role is a no-op.
    let depth = core.undo_count();
    let r = core
        .dispatch(
            Command::SetTrackRole {
                track: track.clone(),
                role: "other".to_string(),
            },
            user(),
        )
        .expect("role no-op");
    assert!(!r.changed);
    assert_eq!(core.undo_count(), depth);
}

#[test]
fn set_track_role_bad_role_lists_valid_roles() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core, Some("Drums"));

    let e = err(
        &mut core,
        Command::SetTrackRole {
            track: track.clone(),
            role: "guitar".to_string(),
        },
    );
    assert_eq!(e.code, "invalid_args");
    for role in TrackRole::ALL {
        assert!(
            e.message.contains(role.as_str()),
            "error must list {}: {e}",
            role.as_str()
        );
    }

    let e = err(
        &mut core,
        Command::SetTrackRole {
            track: "bogus".to_string(),
            role: "bass".to_string(),
        },
    );
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(&track), "{e}");
}

// ---- move_track ----

#[test]
fn move_track_reorders_and_clamps() {
    let mut core = Core::new_empty();
    let a = add_track(&mut core, Some("A"));
    let b = add_track(&mut core, Some("B"));
    let c = add_track(&mut core, Some("C"));
    let order = |core: &Core| -> Vec<String> {
        core.project().tracks.iter().map(|t| t.id.clone()).collect()
    };
    assert_eq!(order(&core), vec![a.clone(), b.clone(), c.clone()]);

    // Move C to the front.
    let r = core
        .dispatch(
            Command::MoveTrack {
                track: c.clone(),
                index: 0,
            },
            user(),
        )
        .expect("move_track");
    assert_eq!(r.value, json!({ "track_id": c, "index": 0 }));
    assert!(r.changed);
    assert_eq!(order(&core), vec![c.clone(), a.clone(), b.clone()]);

    // Index past the end clamps to the last position.
    let r = core
        .dispatch(
            Command::MoveTrack {
                track: c.clone(),
                index: 99,
            },
            user(),
        )
        .expect("move clamp");
    assert_eq!(r.value, json!({ "track_id": c, "index": 2 }));
    assert_eq!(order(&core), vec![a.clone(), b.clone(), c.clone()]);

    // Moving to the current position is a no-op.
    let depth = core.undo_count();
    let r = core
        .dispatch(
            Command::MoveTrack {
                track: c.clone(),
                index: 2,
            },
            user(),
        )
        .expect("move no-op");
    assert!(!r.changed);
    assert_eq!(core.undo_count(), depth);

    // One undo puts C back at the front.
    core.dispatch(Command::Undo {}, user()).unwrap();
    assert_eq!(order(&core), vec![c, a, b]);
}

#[test]
fn move_track_unknown_track_lists_valid_ids() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core, Some("Drums"));
    let e = err(
        &mut core,
        Command::MoveTrack {
            track: "bogus".to_string(),
            index: 0,
        },
    );
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(&track), "{e}");
}

// ---- set_track_mute / set_track_solo ----

#[test]
fn set_track_mute_and_solo_toggle_and_noop() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core, Some("Drums"));
    assert!(!core.project().tracks[0].mute && !core.project().tracks[0].solo);

    let r = core
        .dispatch(
            Command::SetTrackMute {
                track: track.clone(),
                mute: true,
            },
            user(),
        )
        .expect("mute");
    assert_eq!(r.value, json!({ "track_id": track, "mute": true }));
    assert!(r.changed);
    assert!(core.project().tracks[0].mute);

    let r = core
        .dispatch(
            Command::SetTrackSolo {
                track: track.clone(),
                solo: true,
            },
            user(),
        )
        .expect("solo");
    assert_eq!(r.value, json!({ "track_id": track, "solo": true }));
    assert!(r.changed);
    assert!(core.project().tracks[0].solo);

    // Same-value calls are no-ops: changed:false, no undo step.
    let depth = core.undo_count();
    for cmd in [
        Command::SetTrackMute {
            track: track.clone(),
            mute: true,
        },
        Command::SetTrackSolo {
            track: track.clone(),
            solo: true,
        },
    ] {
        let r = core.dispatch(cmd, user()).expect("no-op");
        assert!(!r.changed);
    }
    assert_eq!(core.undo_count(), depth);

    // Clearing works; one undo per change restores each flag.
    core.dispatch(
        Command::SetTrackMute {
            track: track.clone(),
            mute: false,
        },
        user(),
    )
    .expect("unmute");
    core.dispatch(
        Command::SetTrackSolo {
            track: track.clone(),
            solo: false,
        },
        user(),
    )
    .expect("unsolo");
    let t = &core.project().tracks[0];
    assert!(!t.mute && !t.solo);

    for (want_mute, want_solo) in [(false, true), (true, true), (true, false), (false, false)] {
        core.dispatch(Command::Undo {}, user()).unwrap();
        let t = &core.project().tracks[0];
        assert_eq!(
            (t.mute, t.solo),
            (want_mute, want_solo),
            "one undo step each"
        );
    }
}

#[test]
fn set_track_mute_solo_unknown_track_lists_valid_ids() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core, Some("Drums"));
    for cmd in [
        Command::SetTrackMute {
            track: "bogus".to_string(),
            mute: true,
        },
        Command::SetTrackSolo {
            track: "bogus".to_string(),
            solo: true,
        },
    ] {
        let e = err(&mut core, cmd);
        assert_eq!(e.code, "invalid_args");
        assert!(e.message.contains(&track), "{e}");
    }
}

// ---- clips go with the track ----

#[test]
fn remove_track_removes_its_clips_only() {
    let mut core = Core::new_empty();
    let (victim, _p, _s, _clip) = seeded_track(&mut core, Some("Victim"));
    let (_keeper, _p2, _s2, keep_clip) = seeded_track(&mut core, Some("Keeper"));

    core.dispatch(Command::RemoveTrack { track: victim }, user())
        .expect("remove_track");
    let p = core.project();
    assert_eq!(p.tracks.len(), 1);
    let keep_clips: Vec<&Clip> = p.tracks[0].clips.iter().collect();
    assert_eq!(keep_clips.len(), 1, "keeper clips untouched");
    let Clip::PatternClip { id, .. } = keep_clips[0] else {
        panic!("expected pattern clip")
    };
    assert_eq!(*id, keep_clip);
}
