//! C-102 M5-2 acceptance tests: clip commands — `move_clips`,
//! `trim_clip`, `split_clip`, `duplicate_clips`, `delete_clips`,
//! `set_clip_muted` and `make_slot_unique` — covering every error
//! path, linked-slot semantics, pattern offsets and undo
//! (docs/milestones.md:93-100).

use rdaw_core::{Clip, Command, Core, NewNote, Origin, Track, BAR_TICKS};
use serde_json::Value;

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

fn add_clip(core: &mut Core, track: &str, slot: &str, start: u64, len: Option<u64>) -> String {
    dispatch(
        core,
        Command::AddPatternClip {
            track: track.to_string(),
            slot: Some(slot.to_string()),
            pattern: None,
            start,
            len,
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

/// `(start, len, offset, muted, slot)` of one clip on a track.
fn clip(core: &Core, track: &str, clip: &str) -> (u64, u64, u64, bool, String) {
    core.project()
        .tracks
        .iter()
        .find(|t| t.id == track)
        .expect("track")
        .clips
        .iter()
        .find(|c| {
            let Clip::PatternClip { id, .. } = c else {
                return false;
            };
            id == clip
        })
        .map(|c| {
            let Clip::PatternClip {
                start,
                len,
                offset,
                muted,
                slot,
                ..
            } = c.clone()
            else {
                unreachable!("filtered to pattern clips")
            };
            (start, len, offset, muted, slot)
        })
        .expect("clip")
}

fn clip_count(core: &Core, track: &str) -> usize {
    core.project()
        .tracks
        .iter()
        .find(|t| t.id == track)
        .expect("track")
        .clips
        .len()
}

#[test]
fn move_clips_shifts_starts_and_bounds_delta() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core);
    let (_, slot) = create_pattern(&mut core, &track);
    let a = add_clip(&mut core, &track, &slot, 0, None);
    let b = add_clip(&mut core, &track, &slot, 2 * BAR_TICKS, None);
    // A second track — clip ids are unique across tracks.
    let track2 = add_track(&mut core);
    let (_, slot2) = create_pattern(&mut core, &track2);
    let c = add_clip(&mut core, &track2, &slot2, BAR_TICKS, None);

    let v = dispatch(
        &mut core,
        Command::MoveClips {
            clips: vec![a.clone(), b.clone(), c.clone()],
            delta: BAR_TICKS as i64,
            track: None,
        },
    );
    assert_eq!(v["moved"], 3);
    assert_eq!(clip(&core, &track, &a).0, BAR_TICKS);
    assert_eq!(clip(&core, &track, &b).0, 3 * BAR_TICKS);
    assert_eq!(clip(&core, &track2, &c).0, 2 * BAR_TICKS);

    // Past tick 0: the earliest clip now starts at BAR — the error
    // names the minimum allowed delta and writes nothing.
    let e = err(
        &mut core,
        Command::MoveClips {
            clips: vec![a.clone()],
            delta: -(BAR_TICKS as i64) - 240,
            track: None,
        },
    );
    assert!(
        e.contains("minimum allowed delta is -3840"),
        "bound message: {e}"
    );
    assert_eq!(clip(&core, &track, &a).0, BAR_TICKS);

    // A delta of 0 is a no-op — no commit, no undo step.
    let r = core
        .dispatch(
            Command::MoveClips {
                clips: vec![a.clone()],
                delta: 0,
                track: None,
            },
            user(),
        )
        .expect("move_clips");
    assert!(!r.changed);

    // Unknown and empty ids: the error lists every valid clip id
    // grouped by track.
    let e = err(
        &mut core,
        Command::MoveClips {
            clips: vec!["ghost".to_string()],
            delta: 240,
            track: None,
        },
    );
    for want in [&a, &b, &c] {
        assert!(e.contains(want.as_str()), "lists {want}: {e}");
    }
    assert!(e.contains("track"), "grouped by track: {e}");
    let e = err(
        &mut core,
        Command::MoveClips {
            clips: vec![],
            delta: 240,
            track: None,
        },
    );
    assert!(e.contains("at least one"), "empty list: {e}");
}

#[test]
fn trim_clip_moves_start_and_offset() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core);
    let (_, slot) = create_pattern(&mut core, &track);
    let a = add_clip(&mut core, &track, &slot, 0, Some(2 * BAR_TICKS));

    // No fields → nothing to do.
    let e = err(
        &mut core,
        Command::TrimClip {
            clip: a.clone(),
            start: None,
            len: None,
        },
    );
    assert!(e.contains("at least one"), "no fields: {e}");

    // Right-edge trim: keeps start and offset.
    let v = dispatch(
        &mut core,
        Command::TrimClip {
            clip: a.clone(),
            start: None,
            len: Some(BAR_TICKS + 960),
        },
    );
    assert_eq!(v["len"], BAR_TICKS + 960);
    assert_eq!(
        clip(&core, &track, &a),
        (0, BAR_TICKS + 960, 0, false, slot.clone())
    );

    // Left trim by 960: start moves forward and the offset advances,
    // so the remaining notes keep their absolute timing.
    dispatch(
        &mut core,
        Command::TrimClip {
            clip: a.clone(),
            start: Some(960),
            len: None,
        },
    );
    // end kept: 4800 − 960 = 3840.
    assert_eq!(
        clip(&core, &track, &a),
        (960, BAR_TICKS, 960, false, slot.clone())
    );

    // Left extension: start back to 480 reveals the earlier pass of
    // the loop — offset rolls back through the pattern (960−480=480).
    dispatch(
        &mut core,
        Command::TrimClip {
            clip: a.clone(),
            start: Some(480),
            len: None,
        },
    );
    assert_eq!(
        clip(&core, &track, &a),
        (480, BAR_TICKS + 480, 480, false, slot.clone())
    );

    // Invalid lengths and the start≥end guard.
    let e = err(
        &mut core,
        Command::TrimClip {
            clip: a.clone(),
            start: None,
            len: Some(0),
        },
    );
    assert!(e.contains("between 1 and"), "len 0: {e}");
    let e = err(
        &mut core,
        Command::TrimClip {
            clip: a.clone(),
            start: Some(99999),
            len: None,
        },
    );
    assert!(e.contains("end"), "start past end: {e}");

    // Unknown clip: the grouped valid-id list.
    let e = err(
        &mut core,
        Command::TrimClip {
            clip: "ghost".to_string(),
            start: None,
            len: Some(240),
        },
    );
    assert!(e.contains(&a), "lists valid clip: {e}");
}

#[test]
fn split_clip_halves_and_advances_offset() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core);
    let (_, slot) = create_pattern(&mut core, &track);
    let a = add_clip(&mut core, &track, &slot, BAR_TICKS, Some(2 * BAR_TICKS));

    // Boundary and outside values all name the valid open range
    // (the clip covers 3840 < at < 11520).
    for at in [BAR_TICKS, 3 * BAR_TICKS, 0, 99 * BAR_TICKS] {
        let e = err(
            &mut core,
            Command::SplitClip {
                clip: a.clone(),
                at,
            },
        );
        assert!(
            e.contains("strictly inside") && e.contains("3840 < at < 11520"),
            "at={at}: {e}"
        );
    }
    assert_eq!(clip_count(&core, &track), 1, "failed splits write nothing");

    let v = dispatch(
        &mut core,
        Command::SplitClip {
            clip: a.clone(),
            at: BAR_TICKS + 4800,
        },
    );
    let ids = v["clip_ids"].as_array().expect("clip_ids");
    let tail = ids[1].as_str().expect("tail id").to_string();
    assert_eq!(ids[0].as_str(), Some(a.as_str()));
    assert_ne!(tail, a);
    // Head keeps the id and start; the tail starts 4800 ticks into the
    // 3840-tick loop (offset 960) so every note stays in place.
    assert_eq!(
        clip(&core, &track, &a),
        (BAR_TICKS, 4800, 0, false, slot.clone())
    );
    assert_eq!(
        clip(&core, &track, &tail),
        (BAR_TICKS + 4800, 2880, 960, false, slot.clone())
    );

    // The whole split is ONE undo step: the original clip returns.
    dispatch(&mut core, Command::Undo {});
    assert_eq!(clip_count(&core, &track), 1);
    assert_eq!(
        clip(&core, &track, &a),
        (BAR_TICKS, 2 * BAR_TICKS, 0, false, slot.clone())
    );
    let e = err(
        &mut core,
        Command::TrimClip {
            clip: tail.clone(),
            start: None,
            len: Some(240),
        },
    );
    assert!(e.contains(&a), "tail is gone after undo: {e}");
}

#[test]
fn duplicate_clips_stays_linked_and_lands_after_selection() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core);
    let (_, slot) = create_pattern(&mut core, &track);
    let a = add_clip(&mut core, &track, &slot, 0, None);
    let b = add_clip(&mut core, &track, &slot, 4 * BAR_TICKS, Some(2 * BAR_TICKS));

    // Default delta = selection end (6 BAR) − selection start (0) = 6 BAR.
    let v = dispatch(
        &mut core,
        Command::DuplicateClips {
            clips: vec![a.clone(), b.clone()],
            delta: None,
            track: None,
        },
    );
    let ids: Vec<String> = v["clip_ids"]
        .as_array()
        .expect("clip_ids")
        .iter()
        .map(|id| id.as_str().expect("id").to_string())
        .collect();
    assert_eq!(ids.len(), 2);
    assert_eq!(
        clip(&core, &track, &ids[0]),
        (6 * BAR_TICKS, BAR_TICKS, 0, false, slot.clone())
    );
    assert_eq!(
        clip(&core, &track, &ids[1]),
        (10 * BAR_TICKS, 2 * BAR_TICKS, 0, false, slot.clone())
    );

    // Explicit delta: the copy stays LINKED to the same slot.
    let v = dispatch(
        &mut core,
        Command::DuplicateClips {
            clips: vec![a.clone()],
            delta: Some(BAR_TICKS as i64),
            track: None,
        },
    );
    let copy = v["clip_ids"][0].as_str().expect("id").to_string();
    assert_eq!(clip(&core, &track, &copy).0, BAR_TICKS);
    assert_eq!(clip(&core, &track, &copy).4, slot);

    let e = err(
        &mut core,
        Command::DuplicateClips {
            clips: vec!["ghost".to_string()],
            delta: None,
            track: None,
        },
    );
    for want in [&a, &b] {
        assert!(e.contains(want.as_str()), "lists {want}: {e}");
    }
}

#[test]
fn delete_clips_removes_only_named_clips() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core);
    let (_, slot) = create_pattern(&mut core, &track);
    let a = add_clip(&mut core, &track, &slot, 0, None);
    let b = add_clip(&mut core, &track, &slot, BAR_TICKS, None);
    let c = add_clip(&mut core, &track, &slot, 2 * BAR_TICKS, None);

    // A bad id anywhere rejects the whole call — nothing is deleted.
    let e = err(
        &mut core,
        Command::DeleteClips {
            clips: vec![a.clone(), "ghost".to_string()],
        },
    );
    for want in [&a, &b, &c] {
        assert!(e.contains(want.as_str()), "lists {want}: {e}");
    }
    assert_eq!(clip_count(&core, &track), 3);

    let v = dispatch(
        &mut core,
        Command::DeleteClips {
            clips: vec![a.clone(), c.clone()],
        },
    );
    assert_eq!(v["removed"], 2);
    assert_eq!(clip_count(&core, &track), 1);
    assert_eq!(clip(&core, &track, &b).0, BAR_TICKS);

    // Undo brings both clips back in one step.
    dispatch(&mut core, Command::Undo {});
    assert_eq!(clip_count(&core, &track), 3);

    // Repeated ids are one delete, and the empty list errors.
    let v = dispatch(
        &mut core,
        Command::DeleteClips {
            clips: vec![a.clone(), a.clone()],
        },
    );
    assert_eq!(v["removed"], 1);
    let e = err(&mut core, Command::DeleteClips { clips: vec![] });
    assert!(e.contains("at least one"), "empty list: {e}");
}

#[test]
fn set_clip_muted_toggles_and_noops() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core);
    let (_, slot) = create_pattern(&mut core, &track);
    let a = add_clip(&mut core, &track, &slot, 0, None);
    let b = add_clip(&mut core, &track, &slot, BAR_TICKS, None);

    let v = dispatch(
        &mut core,
        Command::SetClipMuted {
            clips: vec![a.clone(), b.clone()],
            muted: true,
        },
    );
    assert_eq!(v["updated"], 2);
    assert!(clip(&core, &track, &a).3 && clip(&core, &track, &b).3);

    // Already-muted everywhere → no-op, no undo step.
    let r = core
        .dispatch(
            Command::SetClipMuted {
                clips: vec![a.clone(), b.clone()],
                muted: true,
            },
            user(),
        )
        .expect("set_clip_muted");
    assert!(!r.changed);

    let v = dispatch(
        &mut core,
        Command::SetClipMuted {
            clips: vec![b.clone()],
            muted: false,
        },
    );
    assert_eq!(v["updated"], 1);
    assert!(clip(&core, &track, &a).3 && !clip(&core, &track, &b).3);

    let e = err(
        &mut core,
        Command::SetClipMuted {
            clips: vec!["ghost".to_string()],
            muted: true,
        },
    );
    for want in [&a, &b] {
        assert!(e.contains(want.as_str()), "lists {want}: {e}");
    }
}

#[test]
fn make_slot_unique_forks_only_that_clip() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core);
    let (pattern, slot) = create_pattern(&mut core, &track);
    dispatch(
        &mut core,
        Command::AddNotes {
            pattern: pattern.clone(),
            notes: vec![note(36, 0), note(38, 960)],
        },
    );
    let a = add_clip(&mut core, &track, &slot, 0, None);
    let b = add_clip(&mut core, &track, &slot, BAR_TICKS, None);
    assert_eq!(clip_count(&core, &track), 2);

    let v = dispatch(&mut core, Command::MakeSlotUnique { clip: b.clone() });
    let new_slot = v["slot_id"].as_str().expect("slot_id").to_string();
    let new_pids: Vec<String> = v["pattern_ids"]
        .as_array()
        .expect("pattern_ids")
        .iter()
        .map(|p| p.as_str().expect("pid").to_string())
        .collect();
    assert_ne!(new_slot, slot);
    assert_eq!(new_pids.len(), 1);
    let new_pat = &new_pids[0];
    assert_ne!(new_pat, &pattern);

    let project = core.project();
    // Only clip B points at the new slot; A keeps the shared one.
    assert_eq!(clip(&core, &track, &b).4, new_slot);
    assert_eq!(clip(&core, &track, &a).4, slot);
    let s2 = project.slots.get(&new_slot).expect("new slot");
    assert_eq!(s2.track, track);
    assert_eq!(s2.variants, *new_pids);
    assert_eq!(s2.active, 0);
    assert_eq!(s2.keeper, None);
    // The variant copy keeps the content with fresh note ids.
    let (p_old, p_new) = (
        project.patterns.get(&pattern).expect("old pattern"),
        project.patterns.get(new_pat).expect("new pattern"),
    );
    assert_eq!(p_new.name, p_old.name);
    assert_eq!(p_new.length_ticks, p_old.length_ticks);
    assert_eq!(p_new.notes.len(), p_old.notes.len());
    assert!(p_new
        .notes
        .iter()
        .zip(&p_old.notes)
        .all(|(n, o)| n.key == o.key && n.start == o.start && n.id != o.id));
    // The shared slot is untouched.
    assert_eq!(
        project.slots.get(&slot).expect("old slot").variants,
        vec![pattern.clone()]
    );

    // Unknown clip: the grouped valid-id list.
    let e = err(
        &mut core,
        Command::MakeSlotUnique {
            clip: "ghost".to_string(),
        },
    );
    for want in [&a, &b] {
        assert!(e.contains(want.as_str()), "lists {want}: {e}");
    }

    // Undo repoints B and removes the whole fork in one step.
    dispatch(&mut core, Command::Undo {});
    let project = core.project();
    assert_eq!(clip(&core, &track, &b).4, slot);
    assert!(!project.slots.contains_key(&new_slot));
    assert!(!project.patterns.contains_key(new_pat));
}

#[test]
fn move_clips_to_another_track_repoints_or_forks_the_slot() {
    let mut core = Core::new_empty();
    let piano = add_track(&mut core);
    let guitar = add_track(&mut core);
    let (pattern, slot) = create_pattern(&mut core, &piano);
    dispatch(
        &mut core,
        Command::AddNotes {
            pattern: pattern.clone(),
            notes: vec![note(60, 0), note(64, 960)],
        },
    );
    let gesture: Command = serde_json::from_value(serde_json::json!({
        "cmd": "set_performance",
        "args": {"pattern": pattern, "phrase": {"gestures": [{"type": "shift", "ms": 20}]}}
    }))
    .expect("set_performance");
    dispatch(&mut core, gesture);
    let a = add_clip(&mut core, &piano, &slot, 0, None);
    let b = add_clip(&mut core, &piano, &slot, BAR_TICKS, None);

    // Only B moves: A still plays the slot, so B gets its own copy,
    // gestures re-keyed to the copied notes.
    dispatch(
        &mut core,
        Command::MoveClips {
            clips: vec![b.clone()],
            delta: 0,
            track: Some(guitar.clone()),
        },
    );
    assert_eq!(clip_count(&core, &piano), 1);
    let (start, _, _, _, b_slot) = clip(&core, &guitar, &b);
    assert_eq!(start, BAR_TICKS);
    assert_ne!(b_slot, slot);
    let p = core.project();
    let fork = p.slots.get(&b_slot).expect("fork slot");
    assert_eq!(fork.track, guitar);
    let copy = p.patterns.get(&fork.variants[0]).expect("copy");
    assert_eq!(copy.notes.len(), 2);
    assert_eq!(copy.performance.notes.len(), 2);
    assert!(copy
        .notes
        .iter()
        .all(|n| copy.performance.notes.contains_key(&n.id)));
    // One undo step puts B back on the piano.
    dispatch(&mut core, Command::Undo {});
    assert_eq!(clip(&core, &piano, &b).4, slot);
    assert_eq!(clip_count(&core, &guitar), 0);

    // Both clips move: the slot itself moves along (same patterns).
    dispatch(
        &mut core,
        Command::MoveClips {
            clips: vec![a.clone(), b.clone()],
            delta: 240,
            track: Some(guitar.clone()),
        },
    );
    assert_eq!(
        clip(&core, &guitar, &a),
        (240, BAR_TICKS, 0, false, slot.clone())
    );
    assert_eq!(core.project().slots.get(&slot).expect("slot").track, guitar);

    // Copy back to the piano: a fork, the originals stay linked.
    let v = dispatch(
        &mut core,
        Command::DuplicateClips {
            clips: vec![a.clone()],
            delta: Some(-240),
            track: Some(piano.clone()),
        },
    );
    let c = v["clip_ids"][0].as_str().expect("id").to_string();
    let (start, _, _, _, c_slot) = clip(&core, &piano, &c);
    assert_eq!(start, 0);
    assert_ne!(c_slot, slot);
    assert_eq!(clip(&core, &guitar, &a).4, slot);

    let e = err(
        &mut core,
        Command::MoveClips {
            clips: vec![a.clone()],
            delta: 0,
            track: Some("ghost".to_string()),
        },
    );
    assert!(
        e.contains(&piano) && e.contains(&guitar),
        "lists tracks: {e}"
    );
    let e = err(
        &mut core,
        Command::DuplicateClips {
            clips: vec![a],
            delta: Some(-(BAR_TICKS as i64)),
            track: None,
        },
    );
    assert!(e.contains("minimum allowed delta"), "bound: {e}");
}

// ─── C-142 M7-1: set_clip_gain + set_clip_fades (audio clips) ────────

/// A tiny constant-level mono WAV (24 000 frames = 0.5 s at 48 kHz).
fn write_wav(dir: &std::path::Path, name: &str, frames: u32) -> std::path::PathBuf {
    let path = dir.join(format!("{name}.wav"));
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(&path, spec).unwrap();
    for _ in 0..frames {
        w.write_sample((0.5f32 * f32::from(i16::MAX)) as i16)
            .unwrap();
    }
    w.finalize().unwrap();
    path
}

fn add_audio_track(core: &mut Core) -> String {
    dispatch(
        core,
        Command::AddTrack {
            kind: "audio".to_string(),
            instrument_preset: None,
            name: None,
            index: None,
        },
    )["track_id"]
        .as_str()
        .expect("track_id")
        .to_string()
}

/// `(gain_db, fade_in, fade_out, fade_curve)` of an audio clip.
fn audio_clip(core: &Core, track: &str, clip: &str) -> (f32, u64, u64, String) {
    core.project()
        .tracks
        .iter()
        .find(|t| t.id == track)
        .expect("track")
        .clips
        .iter()
        .find(|c| matches!(c, Clip::AudioClip { id, .. } if id == clip))
        .map(|c| {
            let Clip::AudioClip {
                gain_db,
                fade_in,
                fade_out,
                fade_curve,
                ..
            } = c.clone()
            else {
                unreachable!("filtered to audio clips")
            };
            (gain_db, fade_in, fade_out, fade_curve)
        })
        .expect("audio clip")
}

/// Audio track + imported wav + one 1920-tick clip → (track, clip).
fn audio_fixture(core: &mut Core, wav: &std::path::Path) -> (String, String) {
    let audio = dispatch(
        core,
        Command::ImportAudio {
            path: wav.to_string_lossy().into_owned(),
        },
    )["audio_id"]
        .as_str()
        .expect("audio_id")
        .to_string();
    let track = add_audio_track(core);
    let clip = dispatch(
        core,
        Command::AddAudioClip {
            track: track.clone(),
            audio,
            start: 0,
            len: Some(1920),
        },
    )["clip_id"]
        .as_str()
        .expect("clip_id")
        .to_string();
    (track, clip)
}

#[test]
fn set_clip_gain_negative_ok_and_undo() {
    let dir = tempfile::TempDir::new().unwrap();
    let wav = write_wav(dir.path(), "tone", 24_000);
    let mut core = Core::new_empty();
    let (track, clip) = audio_fixture(&mut core, &wav);
    assert_eq!(audio_clip(&core, &track, &clip).0, 0.0);

    let v = dispatch(
        &mut core,
        Command::SetClipGain {
            clip: clip.clone(),
            gain_db: -6.02,
        },
    );
    assert_eq!(v["gain_db"], -6.02);
    let (g, _, _, _) = audio_clip(&core, &track, &clip);
    assert!((g - -6.02).abs() < 0.001, "gain_db stored: {g}");

    dispatch(&mut core, Command::Undo {});
    assert_eq!(audio_clip(&core, &track, &clip).0, 0.0, "undo restores 0");
}

#[test]
fn set_clip_gain_out_of_range_error_lists_range() {
    let dir = tempfile::TempDir::new().unwrap();
    let wav = write_wav(dir.path(), "tone", 24_000);
    let mut core = Core::new_empty();
    let (_track, clip) = audio_fixture(&mut core, &wav);

    for bad in [30.0, -61.0, f64::NAN, f64::INFINITY] {
        let e = err(
            &mut core,
            Command::SetClipGain {
                clip: clip.clone(),
                gain_db: bad,
            },
        );
        assert!(
            e.contains("-60") && e.contains("24"),
            "range named for {bad}: {e}"
        );
    }

    // Unknown id lists the valid audio clip ids.
    let e = err(
        &mut core,
        Command::SetClipGain {
            clip: "ghost".to_string(),
            gain_db: -3.0,
        },
    );
    assert!(e.contains(&clip), "lists the audio clip id: {e}");

    // A pattern clip id errors saying it is a pattern clip.
    let track2 = add_track(&mut core);
    let (_, slot) = create_pattern(&mut core, &track2);
    let pclip = add_clip(&mut core, &track2, &slot, 0, None);
    let e = err(
        &mut core,
        Command::SetClipGain {
            clip: pclip,
            gain_db: -3.0,
        },
    );
    assert!(e.contains("pattern clip"), "says pattern clip: {e}");
}

#[test]
fn set_clip_fades_validates_len_and_curve() {
    let dir = tempfile::TempDir::new().unwrap();
    let wav = write_wav(dir.path(), "tone", 24_000);
    let mut core = Core::new_empty();
    let (track, clip) = audio_fixture(&mut core, &wav); // len 1920

    // All fields omitted → error with an example.
    let e = err(
        &mut core,
        Command::SetClipFades {
            clip: clip.clone(),
            fade_in: None,
            fade_out: None,
            curve: None,
        },
    );
    assert!(e.contains("Example"), "example in error: {e}");

    // fade_in + fade_out > len → error naming the max (clip len).
    let e = err(
        &mut core,
        Command::SetClipFades {
            clip: clip.clone(),
            fade_in: Some(1920),
            fade_out: Some(1),
            curve: None,
        },
    );
    assert!(e.contains("1920"), "max named: {e}");

    // Unknown curve → error lists the valid ids.
    let e = err(
        &mut core,
        Command::SetClipFades {
            clip: clip.clone(),
            fade_in: None,
            fade_out: None,
            curve: Some("wobbly".to_string()),
        },
    );
    for want in ["linear", "equal_power", "exponential"] {
        assert!(e.contains(want), "lists {want}: {e}");
    }

    // A pattern clip id errors saying it is a pattern clip.
    let track2 = add_track(&mut core);
    let (_, slot) = create_pattern(&mut core, &track2);
    let pclip = add_clip(&mut core, &track2, &slot, 0, None);
    let e = err(
        &mut core,
        Command::SetClipFades {
            clip: pclip,
            fade_in: Some(48),
            fade_out: None,
            curve: None,
        },
    );
    assert!(e.contains("pattern clip"), "says pattern clip: {e}");

    // A valid partial set lands and merges with the current values.
    let v = dispatch(
        &mut core,
        Command::SetClipFades {
            clip: clip.clone(),
            fade_in: Some(48),
            fade_out: None,
            curve: Some("equal_power".to_string()),
        },
    );
    assert_eq!(v["fade_in"], 48);
    assert_eq!(v["fade_out"], 0);
    assert_eq!(v["curve"], "equal_power");
    assert_eq!(
        audio_clip(&core, &track, &clip),
        (0.0, 48, 0, "equal_power".to_string())
    );

    dispatch(&mut core, Command::Undo {});
    assert_eq!(
        audio_clip(&core, &track, &clip),
        (0.0, 0, 0, "linear".to_string()),
        "undo restores the defaults"
    );
}

#[test]
fn set_clip_gain_same_value_no_undo_step() {
    let dir = tempfile::TempDir::new().unwrap();
    let wav = write_wav(dir.path(), "tone", 24_000);
    let mut core = Core::new_empty();
    let (_track, clip) = audio_fixture(&mut core, &wav); // gain_db already 0

    let undo_before = core.undo_count();
    let r = core
        .dispatch(
            Command::SetClipGain {
                clip: clip.clone(),
                gain_db: 0.0,
            },
            user(),
        )
        .expect("same-value set");
    assert!(!r.changed, "setting the current value is a no-op");
    assert_eq!(
        core.undo_count(),
        undo_before,
        "a same-value set pushes no undo entry"
    );

    // Same for fades: writing the defaults is a no-op too.
    let r = core
        .dispatch(
            Command::SetClipFades {
                clip,
                fade_in: Some(0),
                fade_out: Some(0),
                curve: Some("linear".to_string()),
            },
            user(),
        )
        .expect("same-value fades");
    assert!(!r.changed);
    assert_eq!(core.undo_count(), undo_before);
}

// ─── C-146 M7-5: normalize_clips + strip_silence + delete_range ─────

/// A mono i16 WAV at `dir/<name>.wav` from f32 samples (−1..=1) at 48 kHz.
fn write_wav_samples(dir: &std::path::Path, name: &str, samples: &[f32]) -> std::path::PathBuf {
    let path = dir.join(format!("{name}.wav"));
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(&path, spec).unwrap();
    for &s in samples {
        w.write_sample((s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)
            .unwrap();
    }
    w.finalize().unwrap();
    path
}

/// Three 0.5 s 440 Hz bursts (amplitude 0.5) separated by 0.5 s of
/// silence — the "tone-burst" shape the hero-2 clean-up works on.
fn three_bursts() -> Vec<f32> {
    let rate = 48_000usize;
    let mut x = vec![0.0f32; rate * 5 / 2]; // 2.5 s
    for span in [0..rate / 2, rate..rate * 3 / 2, rate * 2..rate * 5 / 2] {
        for i in span {
            x[i] = 0.5 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / rate as f32).sin();
        }
    }
    x
}

fn peak_db_of(samples: &[f32]) -> f64 {
    let peak = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    20.0 * f64::from(peak).log10()
}

/// The materialized track row (a clone — `project()` is a snapshot).
fn track_row(core: &Core, track: &str) -> Track {
    core.project()
        .tracks
        .iter()
        .find(|t| t.id == track)
        .expect("track")
        .clone()
}

/// `(start, len, src_offset_sec, gain_db, fade_in, fade_out)` of an audio clip.
fn audio_clip_state(core: &Core, track: &str, clip: &str) -> (u64, u64, f64, f32, u64, u64) {
    core.project()
        .tracks
        .iter()
        .find(|t| t.id == track)
        .expect("track")
        .clips
        .iter()
        .find(|c| matches!(c, Clip::AudioClip { id, .. } if id == clip))
        .map(|c| {
            let Clip::AudioClip {
                start,
                len,
                takes,
                active,
                gain_db,
                fade_in,
                fade_out,
                ..
            } = c.clone()
            else {
                unreachable!("filtered to audio clips")
            };
            (
                start,
                len,
                takes[active].src_offset_sec,
                gain_db,
                fade_in,
                fade_out,
            )
        })
        .expect("audio clip")
}

/// Audio track + imported wav + clip with `len: None` (the file's
/// length in ticks at the current tempo) → `(track, clip, audio)`.
fn full_audio_fixture(core: &mut Core, wav: &std::path::Path) -> (String, String, String) {
    let audio = dispatch(
        core,
        Command::ImportAudio {
            path: wav.to_string_lossy().into_owned(),
        },
    )["audio_id"]
        .as_str()
        .expect("audio_id")
        .to_string();
    let track = add_audio_track(core);
    let clip = dispatch(
        core,
        Command::AddAudioClip {
            track: track.clone(),
            audio: audio.clone(),
            start: 0,
            len: None,
        },
    )["clip_id"]
        .as_str()
        .expect("clip_id")
        .to_string();
    (track, clip, audio)
}

#[test]
fn normalize_clips_hits_target_peak_in_one_undo() {
    let dir = tempfile::TempDir::new().unwrap();
    // 1 s of 440 Hz at amplitude 0.5 → peak ≈ −6.02 dBFS.
    let rate = 48_000usize;
    let samples: Vec<f32> = (0..rate)
        .map(|i| 0.5 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / rate as f32).sin())
        .collect();
    let wav = write_wav_samples(dir.path(), "tone", &samples);
    let mut core = Core::new_empty();
    let (track, clip, audio) = full_audio_fixture(&mut core, &wav);
    let blob = core.audio_path(&audio).expect("blob");
    let blob_bytes = std::fs::read(&blob).unwrap();

    let v = dispatch(
        &mut core,
        Command::NormalizeClips {
            ids: vec![clip.clone()],
            target_db: None,
        },
    );
    let g = v["normalized"][0]["gain_db"].as_f64().expect("gain_db");
    let measured = peak_db_of(&samples);
    assert!(
        (measured + g - -1.0).abs() <= 0.1,
        "region peak {measured:.2} dB + gain {g:.2} dB must land −1 dBFS ±0.1"
    );
    let (_, _, _, gain, _, _) = audio_clip_state(&core, &track, &clip);
    assert!(
        (f64::from(gain) - g).abs() < 0.01,
        "stored gain {gain} matches the computed {g}"
    );
    // Non-destructive: the blob bytes are identical.
    assert_eq!(std::fs::read(&blob).unwrap(), blob_bytes);

    // One undo step restores gain 0.
    dispatch(&mut core, Command::Undo {});
    assert_eq!(audio_clip(&core, &track, &clip).0, 0.0);
}

#[test]
fn normalize_clips_errors_teach_the_fix() {
    let dir = tempfile::TempDir::new().unwrap();
    let wav = write_wav(dir.path(), "tone", 24_000);
    let mut core = Core::new_empty();
    let (track, clip) = audio_fixture(&mut core, &wav);

    // Empty list → needs at least one id.
    let e = err(
        &mut core,
        Command::NormalizeClips {
            ids: vec![],
            target_db: None,
        },
    );
    assert!(e.contains("at least one"), "empty ids: {e}");

    // Unknown id → lists the valid audio clip ids.
    let e = err(
        &mut core,
        Command::NormalizeClips {
            ids: vec!["ghost".to_string()],
            target_db: None,
        },
    );
    assert!(e.contains(&clip), "lists valid clip: {e}");

    // A pattern clip id errors saying it needs an audio clip.
    let track2 = add_track(&mut core);
    let (_, slot) = create_pattern(&mut core, &track2);
    let pclip = add_clip(&mut core, &track2, &slot, 0, None);
    let e = err(
        &mut core,
        Command::NormalizeClips {
            ids: vec![pclip],
            target_db: None,
        },
    );
    assert!(e.contains("pattern clip"), "says pattern clip: {e}");

    // Out-of-range / non-finite targets name the valid range.
    for bad in [1.0, -61.0, f64::NAN] {
        let e = err(
            &mut core,
            Command::NormalizeClips {
                ids: vec![clip.clone()],
                target_db: Some(bad),
            },
        );
        assert!(e.contains("-60") && e.contains("0"), "range for {bad}: {e}");
    }

    // A fully silent region is named — nothing to aim at.
    let silent_wav = write_wav_samples(dir.path(), "silence", &vec![0.0f32; 24_000]);
    let (_, quiet, _) = full_audio_fixture(&mut core, &silent_wav);
    let e = err(
        &mut core,
        Command::NormalizeClips {
            ids: vec![quiet.clone()],
            target_db: None,
        },
    );
    assert!(e.contains(&quiet), "names the silent clip: {e}");
    assert!(e.contains("silent"), "says why: {e}");
    let _ = track;
}

#[test]
fn strip_silence_splits_bursts_with_min_fades_at_any_tempo() {
    for bpm in [60.0, 200.0] {
        let dir = tempfile::TempDir::new().unwrap();
        let wav = write_wav_samples(dir.path(), "vox", &three_bursts());
        let before = std::fs::read(&wav).unwrap();
        let mut core = Core::new_empty();
        dispatch(&mut core, Command::SetTempo { bpm });
        let (track, clip, _audio) = full_audio_fixture(&mut core, &wav);
        let orig_len = audio_clip_state(&core, &track, &clip).1;

        let v = dispatch(
            &mut core,
            Command::StripSilence {
                ids: vec![clip.clone()],
                threshold_db: None,
                min_silence_ms: None,
                pad_ms: None,
                fade_ms: None,
            },
        );
        assert_eq!(v["stripped"][0]["clip"], serde_json::json!(clip));
        let new_ids: Vec<String> = v["stripped"][0]["clip_ids"]
            .as_array()
            .expect("clip_ids")
            .iter()
            .map(|x| x.as_str().unwrap().to_string())
            .collect();
        assert_eq!(new_ids.len(), 3, "one clip per burst at {bpm} BPM");

        let t = track_row(&core, &track);
        assert_eq!(t.clips.len(), 3, "source clip replaced by 3");
        let tick_sec = 60.0 / (bpm * 960.0); // seconds per tick
        for (i, id) in new_ids.iter().enumerate() {
            let (start, len, off, _, fi, fo) = audio_clip_state(&core, &track, id);
            // Timeline order and coverage: the played region contains
            // burst i = [i.0, i.1] seconds of the source file.
            let (b0, b1) = ([0.0, 1.0, 2.0][i], [0.5, 1.5, 2.5][i]);
            let start_sec = start as f64 * tick_sec;
            assert!(
                off <= b0 + 0.002 && off + len as f64 * tick_sec >= b1 - 0.002,
                "clip {id} covers burst {i}: off {off}, end {:.4}, burst [{b0},{b1}]",
                off + len as f64 * tick_sec
            );
            assert!(
                (off - start_sec).abs() < 1e-9,
                "take offset equals the clip's timeline position ({off} vs {start_sec})"
            );
            // Every cut edge fades ≥ 5 ms at this tempo.
            for (name, f) in [("fade_in", fi), ("fade_out", fo)] {
                let ms = f as f64 * tick_sec * 1000.0;
                assert!(
                    ms >= 5.0 - 1e-9,
                    "{name} on clip {id} is {ms:.3} ms < 5 ms at {bpm} BPM"
                );
            }
            assert!(fi + fo <= len, "fades fit inside len {len}");
        }
        // Non-destructive: the source WAV is byte-identical.
        assert_eq!(std::fs::read(&wav).unwrap(), before);

        // One undo step restores the single original clip.
        dispatch(&mut core, Command::Undo {});
        assert_eq!(track_row(&core, &track).clips.len(), 1);
        let (start, len, off, _, fi, fo) = audio_clip_state(&core, &track, &clip);
        assert_eq!((start, len, off, fi, fo), (0, orig_len, 0.0, 0, 0));
    }
}

#[test]
fn strip_silence_noops_and_refuses_all_silent() {
    let dir = tempfile::TempDir::new().unwrap();
    let mut core = Core::new_empty();
    // A constant-tone file has no silence → clip untouched, changed:false.
    let wav = write_wav(dir.path(), "tone", 24_000);
    let (track, clip) = audio_fixture(&mut core, &wav);
    let undo_before = core.undo_count();
    let r = core
        .dispatch(
            Command::StripSilence {
                ids: vec![clip.clone()],
                threshold_db: None,
                min_silence_ms: None,
                pad_ms: None,
                fade_ms: None,
            },
            user(),
        )
        .expect("strip");
    assert!(!r.changed, "nothing silent → no-op");
    assert_eq!(core.undo_count(), undo_before);
    assert_eq!(track_row(&core, &track).clips.len(), 1);

    // An all-silent file → the command refuses and deletes nothing.
    let silent_wav = write_wav_samples(dir.path(), "silent", &vec![0.0f32; 48_000]);
    let (track2, quiet, _) = full_audio_fixture(&mut core, &silent_wav);
    let e = err(
        &mut core,
        Command::StripSilence {
            ids: vec![quiet.clone()],
            threshold_db: None,
            min_silence_ms: None,
            pad_ms: None,
            fade_ms: None,
        },
    );
    assert!(e.contains(&quiet), "names the silent clip: {e}");
    assert!(e.contains("refuses"), "says it refuses: {e}");
    assert_eq!(track_row(&core, &track2).clips.len(), 1, "clip kept");

    // Bad ranges name themselves.
    for (cmd, want) in [
        (
            Command::StripSilence {
                ids: vec![clip.clone()],
                threshold_db: Some(5.0),
                min_silence_ms: None,
                pad_ms: None,
                fade_ms: None,
            },
            "threshold_db",
        ),
        (
            Command::StripSilence {
                ids: vec![clip.clone()],
                threshold_db: None,
                min_silence_ms: Some(0.0),
                pad_ms: None,
                fade_ms: None,
            },
            "min_silence_ms",
        ),
        (
            Command::StripSilence {
                ids: vec![clip.clone()],
                threshold_db: None,
                min_silence_ms: None,
                pad_ms: Some(-1.0),
                fade_ms: None,
            },
            "pad_ms",
        ),
        (
            Command::StripSilence {
                ids: vec![clip.clone()],
                threshold_db: None,
                min_silence_ms: None,
                pad_ms: None,
                fade_ms: Some(2.0),
            },
            "fade_ms",
        ),
    ] {
        let e = err(&mut core, cmd);
        assert!(e.contains(want), "names {want}: {e}");
    }
}

#[test]
fn delete_range_inside_crossing_spanning_and_no_ripple() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core);
    let (_, slot) = create_pattern(&mut core, &track); // pattern len 3840
    let inside = add_clip(&mut core, &track, &slot, 5760, Some(1920)); // [5760,7680]
    let left = add_clip(&mut core, &track, &slot, 1920, Some(2880)); // [1920,4800]
    let span = add_clip(&mut core, &track, &slot, 960, Some(9600)); // [960,10560]
    let right = add_clip(&mut core, &track, &slot, 9120, Some(2880)); // [9120,12000]
    let after = add_clip(&mut core, &track, &slot, 12480, Some(1920)); // [12480,14400]
    let track2 = add_track(&mut core);
    let (_, slot2) = create_pattern(&mut core, &track2);
    let other = add_clip(&mut core, &track2, &slot2, 5760, Some(1920));

    let v = dispatch(
        &mut core,
        Command::DeleteRange {
            start: 3840,
            end: 9600,
            tracks: Some(vec![track.clone()]),
        },
    );
    assert_eq!(v["deleted"], serde_json::json!([inside]));
    let created: Vec<String> = v["created"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_string())
        .collect();
    assert_eq!(created.len(), 1, "one split tail");
    for id in [&left, &span, &right] {
        assert!(
            v["trimmed"]
                .as_array()
                .unwrap()
                .contains(&serde_json::json!(id)),
            "trimmed lists {id}"
        );
    }

    // Fully inside → gone.
    let e = err(
        &mut core,
        Command::TrimClip {
            clip: inside.clone(),
            start: None,
            len: Some(240),
        },
    );
    assert!(e.contains(&span), "inside is gone, others listed: {e}");
    // Crossing the left edge → kept [1920, 3840).
    assert_eq!(
        clip(&core, &track, &left),
        (1920, 1920, 0, false, slot.clone())
    );
    // Spanning → head [960, 3840) + tail [9600, 10560) with the offset
    // advanced (9600−960) % 3840 = 960.
    assert_eq!(
        clip(&core, &track, &span),
        (960, 2880, 0, false, slot.clone())
    );
    assert_eq!(
        clip(&core, &track, &created[0]),
        (9600, 960, 960, false, slot.clone())
    );
    // Crossing the right edge → kept [9600, 12000), offset +480.
    assert_eq!(
        clip(&core, &track, &right),
        (9600, 2400, 480, false, slot.clone())
    );
    // No ripple: later clips never move.
    assert_eq!(clip(&core, &track, &after).0, 12480);
    // Filtered-out track untouched.
    assert_eq!(clip(&core, &track2, &other), (5760, 1920, 0, false, slot2));

    // One undo step restores the whole range.
    dispatch(&mut core, Command::Undo {});
    assert_eq!(clip_count(&core, &track), 5);
    assert_eq!(
        clip(&core, &track, &span),
        (960, 9600, 0, false, slot.clone())
    );
    assert_eq!(clip(&core, &track, &inside), (5760, 1920, 0, false, slot));
}

#[test]
fn delete_range_audio_clip_splits_takes_and_fades() {
    let dir = tempfile::TempDir::new().unwrap();
    let wav = write_wav(dir.path(), "tone", 96_000); // 2 s → 2880 ticks at 90 BPM
    let mut core = Core::new_empty(); // 90 BPM: 960 ticks = 0.6667 s
    let (track, clip, _a) = full_audio_fixture(&mut core, &wav); // len: None → 2880
    dispatch(
        &mut core,
        Command::SetClipFades {
            clip: clip.clone(),
            fade_in: Some(100),
            fade_out: Some(200),
            curve: None,
        },
    );
    // A second clip crossing the range's right edge: [2400, 4320).
    let audio = core.project().audio.keys().next().unwrap().clone();
    let cross = dispatch(
        &mut core,
        Command::AddAudioClip {
            track: track.clone(),
            audio,
            start: 2400,
            len: Some(1920),
        },
    )["clip_id"]
        .as_str()
        .unwrap()
        .to_string();
    dispatch(
        &mut core,
        Command::SetClipFades {
            clip: cross.clone(),
            fade_in: Some(50),
            fade_out: Some(60),
            curve: None,
        },
    );

    // [0,2880) spans [480,960); use range [480,960) for the spanning case.
    let v = dispatch(
        &mut core,
        Command::DeleteRange {
            start: 480,
            end: 960,
            tracks: None,
        },
    );
    let tail = v["created"][0].as_str().unwrap().to_string();
    // Head [0,480): fade_in kept, fade_out cut.
    assert_eq!(
        audio_clip_state(&core, &track, &clip),
        (0, 480, 0.0, 0.0, 100, 0)
    );
    // Tail [960,2880): fade_in cut, fade_out kept; takes advanced by
    // 960 ticks = 0.6667 s at 90 BPM.
    let (ts, tl, to, _, tfi, tfo) = audio_clip_state(&core, &track, &tail);
    assert_eq!((ts, tl, tfi, tfo), (960, 1920, 0, 200));
    assert!((to - 0.6667).abs() < 0.001, "tail take offset: {to}");

    // Now delete [960, 3000): the tail [960,2880) is inside → deleted;
    // `cross` [2400,4320) crosses the right edge → kept [3000,4320)
    // with takes advanced 600 ticks = 0.4167 s and its left edge cut.
    let v = dispatch(
        &mut core,
        Command::DeleteRange {
            start: 960,
            end: 3000,
            tracks: None,
        },
    );
    assert_eq!(v["deleted"], serde_json::json!([tail]));
    let (s, l, o, _, fi, fo) = audio_clip_state(&core, &track, &cross);
    assert_eq!((s, l, fi, fo), (3000, 1320, 0, 60));
    assert!((o - 0.4167).abs() < 0.001, "cross take offset: {o}");
    assert_eq!(v["created"].as_array().unwrap().len(), 0);

    // Two undos restore both original clips — one step per call.
    dispatch(&mut core, Command::Undo {});
    dispatch(&mut core, Command::Undo {});
    assert_eq!(track_row(&core, &track).clips.len(), 2);
    assert_eq!(
        audio_clip_state(&core, &track, &clip),
        (0, 2880, 0.0, 0.0, 100, 200)
    );
}

#[test]
fn delete_range_validates_bounds_and_tracks() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core);

    for (start, end) in [(960, 960), (1920, 960)] {
        let e = err(
            &mut core,
            Command::DeleteRange {
                start,
                end,
                tracks: None,
            },
        );
        assert!(e.contains("end must be > start"), "{e}");
    }
    // An unknown track id lists the valid tracks.
    let e = err(
        &mut core,
        Command::DeleteRange {
            start: 0,
            end: 960,
            tracks: Some(vec!["ghost".to_string()]),
        },
    );
    assert!(e.contains(&track), "lists track id: {e}");
    // A range covering nothing is a no-op.
    let r = core
        .dispatch(
            Command::DeleteRange {
                start: 480,
                end: 960,
                tracks: None,
            },
            user(),
        )
        .expect("empty range");
    assert!(!r.changed);
}

#[test]
fn split_clip_splits_fades_across_the_cut() {
    let dir = tempfile::TempDir::new().unwrap();
    let wav = write_wav(dir.path(), "tone", 24_000);
    let mut core = Core::new_empty();
    let (track, clip) = audio_fixture(&mut core, &wav); // len 1920
    dispatch(
        &mut core,
        Command::SetClipFades {
            clip: clip.clone(),
            fade_in: Some(100),
            fade_out: Some(200),
            curve: None,
        },
    );

    let v = dispatch(
        &mut core,
        Command::SplitClip {
            clip: clip.clone(),
            at: 960,
        },
    );
    let tail = v["clip_ids"][1].as_str().unwrap().to_string();
    let (_, fi, fo, _) = audio_clip(&core, &track, &clip);
    assert_eq!((fi, fo), (100, 0), "head keeps fade_in, loses fade_out");
    let (_, fi, fo, _) = audio_clip(&core, &track, &tail);
    assert_eq!((fi, fo), (0, 200), "tail keeps fade_out, loses fade_in");

    // Undo restores both fades on the single clip in one step.
    dispatch(&mut core, Command::Undo {});
    let (_, fi, fo, _) = audio_clip(&core, &track, &clip);
    assert_eq!((fi, fo), (100, 200));
}

#[test]
fn trim_clip_clamps_fades_into_the_new_len() {
    let dir = tempfile::TempDir::new().unwrap();
    let wav = write_wav(dir.path(), "tone", 24_000);
    let mut core = Core::new_empty();
    let (track, clip) = audio_fixture(&mut core, &wav); // len 1920
    dispatch(
        &mut core,
        Command::SetClipFades {
            clip: clip.clone(),
            fade_in: Some(1000),
            fade_out: Some(900),
            curve: None,
        },
    );

    // Shrinking below the fade sum clamps: fade_in wins, fade_out
    // takes what remains (1500 − 1000 = 500).
    dispatch(
        &mut core,
        Command::TrimClip {
            clip: clip.clone(),
            start: None,
            len: Some(1500),
        },
    );
    let (_, fi, fo, _) = audio_clip(&core, &track, &clip);
    assert_eq!((fi, fo), (1000, 500), "fade_in+fade_out ≤ len");

    // Undo restores both original fades in one step.
    dispatch(&mut core, Command::Undo {});
    let (_, fi, fo, _) = audio_clip(&core, &track, &clip);
    assert_eq!((fi, fo), (1000, 900));
}

#[test]
fn duplicate_range_copies_multi_track_trims_edges_and_undoes_in_one_step() {
    let dir = tempfile::TempDir::new().unwrap();
    let wav = write_wav(dir.path(), "loop", 192_000); // 4 s = 8 beats at 120 BPM
    let mut core = Core::new_empty();
    dispatch(&mut core, Command::SetTempo { bpm: 120.0 });

    // Track 1: pattern clips — one crossing left edge, one inside, one crossing right edge,
    // plus an existing clip at the destination that must be left untouched.
    let t1 = add_track(&mut core);
    let (_pat, slot) = create_pattern(&mut core, &t1);
    let _c_left = add_clip(&mut core, &t1, &slot, 0, Some(BAR_TICKS)); // [0, 3840)
    let _c_right = add_clip(&mut core, &t1, &slot, BAR_TICKS, Some(BAR_TICKS)); // [3840, 7680)
    let c_dest = add_clip(&mut core, &t1, &slot, 4 * BAR_TICKS, Some(BAR_TICKS)); // existing at target

    // Track 2: audio clip crossing both edges of [960, 4800) with fades on both ends.
    let (t2, a_clip) = audio_fixture(&mut core, &wav);
    dispatch(
        &mut core,
        Command::TrimClip {
            clip: a_clip.clone(),
            start: None,
            len: Some(2 * BAR_TICKS),
        },
    );
    dispatch(
        &mut core,
        Command::SetClipFades {
            clip: a_clip.clone(),
            fade_in: Some(120),
            fade_out: Some(120),
            curve: None,
        },
    );

    // Copy [960, 4800) (1 bar = 3840 ticks) to bar 5 (4 * BAR_TICKS = 15360).
    let range_start = 960;
    let range_end = BAR_TICKS + 960;
    let target = 4 * BAR_TICKS;
    let v = dispatch(
        &mut core,
        Command::DuplicateRange {
            start: range_start,
            end: range_end,
            to: target,
            tracks: None,
        },
    );
    let new_ids: Vec<String> = v["clip_ids"]
        .as_array()
        .expect("clip_ids")
        .iter()
        .map(|x| x.as_str().unwrap().to_string())
        .collect();
    assert_eq!(new_ids.len(), 3, "2 pattern clips + 1 audio clip");

    // Pattern clip 1 crossed left edge: [960, 3840) -> start=target, len=2880, offset=960, linked.
    assert_eq!(
        clip(&core, &t1, &new_ids[0]),
        (target, 2880, 960, false, slot.clone())
    );
    // Pattern clip 2 crossed right edge: [3840, 4800) -> start=target+2880, len=960, offset=0, linked.
    assert_eq!(
        clip(&core, &t1, &new_ids[1]),
        (target + 2880, 960, 0, false, slot.clone())
    );
    // Existing clip at target is untouched.
    assert_eq!(
        clip(&core, &t1, &c_dest),
        (target, BAR_TICKS, 0, false, slot.clone())
    );

    // Audio clip crossed both edges: start=target, len=3840, src_offset_sec=0.5 (960 ticks @ 120 BPM),
    // both cut-edge fades cleared to 0.
    let project = core.project();
    let t2_track = project.tracks.iter().find(|t| t.id == t2).unwrap();
    let copied_audio = t2_track
        .clips
        .iter()
        .find(|c| matches!(c, Clip::AudioClip { id, .. } if id == &new_ids[2]))
        .expect("copied audio clip");
    match copied_audio {
        Clip::AudioClip {
            start,
            len,
            takes,
            fade_in,
            fade_out,
            ..
        } => {
            assert_eq!((*start, *len), (target, BAR_TICKS));
            assert!((takes[0].src_offset_sec - 0.5).abs() < 1e-9);
            assert_eq!((*fade_in, *fade_out), (0, 0));
        }
        _ => panic!("expected audio clip"),
    }

    // Undo removes all three copies in one step.
    dispatch(&mut core, Command::Undo {});
    assert_eq!(clip_count(&core, &t1), 3);
    assert_eq!(clip_count(&core, &t2), 1);

    // `tracks` filter copies only the requested track.
    let v = dispatch(
        &mut core,
        Command::DuplicateRange {
            start: range_start,
            end: range_end,
            to: target,
            tracks: Some(vec![t2.clone()]),
        },
    );
    assert_eq!(v["clip_ids"].as_array().unwrap().len(), 1);
    assert_eq!(clip_count(&core, &t1), 3);
    assert_eq!(clip_count(&core, &t2), 2);

    // Empty range is a no-op with changed: false.
    let r = core
        .dispatch(
            Command::DuplicateRange {
                start: 10 * BAR_TICKS,
                end: 12 * BAR_TICKS,
                to: 20 * BAR_TICKS,
                tracks: None,
            },
            user(),
        )
        .expect("empty range");
    assert!(!r.changed);
    assert_eq!(r.value["clip_ids"], serde_json::json!([]));
}

#[test]
fn duplicate_range_errors_teach_the_fix() {
    let mut core = Core::new_empty();
    let t1 = add_track(&mut core);
    let (_pat, slot) = create_pattern(&mut core, &t1);
    add_clip(&mut core, &t1, &slot, 0, Some(BAR_TICKS));

    let e = err(
        &mut core,
        Command::DuplicateRange {
            start: BAR_TICKS,
            end: BAR_TICKS,
            to: 2 * BAR_TICKS,
            tracks: None,
        },
    );
    assert!(e.contains("end must be greater than start"), "{e}");

    let e = err(
        &mut core,
        Command::DuplicateRange {
            start: 0,
            end: BAR_TICKS,
            to: 2 * BAR_TICKS,
            tracks: Some(vec!["ghost".to_string()]),
        },
    );
    assert!(e.contains(&t1), "unknown track should list valid id: {e}");

    let e = err(
        &mut core,
        Command::DuplicateRange {
            start: 0,
            end: BAR_TICKS,
            to: i64::MAX as u64,
            tracks: None,
        },
    );
    assert!(
        e.contains("maximum allowed \"to\""),
        "overflow should give allowed to: {e}"
    );
}
