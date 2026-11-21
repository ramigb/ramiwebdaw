//! C-102 M5-2 acceptance tests: clip commands — `move_clips`,
//! `trim_clip`, `split_clip`, `duplicate_clips`, `delete_clips`,
//! `set_clip_muted` and `make_slot_unique` — covering every error
//! path, linked-slot semantics, pattern offsets and undo
//! (docs/milestones.md:93-100).

use rdaw_core::{Clip, Command, Core, NewNote, Origin, BAR_TICKS};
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
            delta: Some(BAR_TICKS),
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
