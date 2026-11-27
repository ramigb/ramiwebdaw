//! C-102 M5-2 acceptance tests: clip editing rendered, not just
//! stored — every project change goes through `Core::dispatch`, the
//! render through `compile` + `render_offline` (docs/milestones.md:98:
//! "a linked slot edit changes all clips, and after unique only one";
//! looping render-tested).
//!
//! All tests: kit track, 1-bar pattern, 120 BPM / 48 kHz (SPT = 25
//! frames/tick). Kit kick rings ~864 ticks, snare ~576 — every
//! assertion window keeps clear margins around the tails.

use rdaw_core::{Command, Core, DispatchOk, NewNote, Origin, BAR_TICKS};
use rdaw_engine::{compile, render_offline};

const SR: u32 = 48_000;
/// Samples per tick at 120 BPM / 48 kHz.
const SPT: f64 = 25.0;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

fn dispatch(core: &mut Core, cmd: Command) -> DispatchOk {
    core.dispatch(cmd, user()).expect("command")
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

/// Kit track + 1-bar pattern on one slot carrying `notes`.
/// Returns `(core, track, pattern, slot)`.
fn kit_project(notes: &[NewNote]) -> (Core, String, String, String) {
    let mut core = Core::new_empty();
    dispatch(&mut core, Command::SetTempo { bpm: 120.0 });
    let track = dispatch(
        &mut core,
        Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: Some("starter_kit".to_string()),
            name: None,
            index: None,
        },
    )
    .value["track_id"]
        .as_str()
        .expect("track_id")
        .to_string();
    let r = dispatch(
        &mut core,
        Command::CreatePattern {
            track: track.clone(),
            name: None,
            length_ticks: Some(BAR_TICKS),
        },
    );
    let pattern = r.value["pattern_id"]
        .as_str()
        .expect("pattern_id")
        .to_string();
    let slot = r.value["slot_id"].as_str().expect("slot_id").to_string();
    if !notes.is_empty() {
        dispatch(
            &mut core,
            Command::AddNotes {
                pattern: pattern.clone(),
                notes: notes.to_vec(),
            },
        );
    }
    (core, track, pattern, slot)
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
    )
    .value["clip_id"]
        .as_str()
        .expect("clip_id")
        .to_string()
}

/// Offline render of `ticks` ticks of timeline → mono mixdown.
fn render(core: &Core, ticks: u64) -> Vec<f32> {
    let ep = compile(&core.project(), SR);
    let frames = (ticks as f64 * SPT).round() as usize;
    let stereo = render_offline(&ep, SR, frames, 333);
    stereo.chunks_exact(2).map(|f| f[0]).collect()
}

/// Peak |x| in `[tick−before, tick+after]` frames.
fn peak_near(x: &[f32], tick: u64, before: u64, after: u64) -> f32 {
    let f = (tick as f64 * SPT).round() as u64;
    let lo = f.saturating_sub(before) as usize;
    let hi = ((f + after) as usize).min(x.len());
    x[lo..hi].iter().fold(0.0f32, |a, b| a.max(b.abs()))
}

/// Every tick in `audible` peaks above 25 % of the render peak; every
/// tick in `silent` stays under 3 % (windows [−600,+4000] frames —
/// "was the hit scheduled", not a timing test).
fn assert_hits(x: &[f32], audible: &[u64], silent: &[u64]) {
    let peak = x.iter().fold(0.0f32, |a, b| a.max(b.abs()));
    for &t in audible {
        let p = peak_near(x, t, 600, 4000);
        assert!(
            p > 0.25 * peak,
            "expected a hit at tick {t}, window peak {p:.4} vs render peak {peak:.4}"
        );
    }
    for &t in silent {
        let p = peak_near(x, t, 600, 4000);
        assert!(
            p < 0.03 * peak,
            "expected silence at tick {t}, window peak {p:.4} vs render peak {peak:.4}"
        );
    }
}

/// Two clips sharing one slot: editing the slot's pattern lands
/// under both clips.
#[test]
fn linked_slot_edit_changes_all_clips() {
    let (mut core, track, pattern, slot) = kit_project(&[note(36, 0)]);
    add_clip(&mut core, &track, &slot, 0, Some(BAR_TICKS));
    add_clip(&mut core, &track, &slot, BAR_TICKS, Some(BAR_TICKS));

    // Only the kicks (tick 0 of each clip) before the edit; the
    // half-bar positions are empty under both.
    let before = render(&core, 2 * BAR_TICKS);
    assert_hits(&before, &[0, BAR_TICKS], &[1920, BAR_TICKS + 1920]);

    dispatch(
        &mut core,
        Command::AddNotes {
            pattern,
            notes: vec![note(38, 1920)],
        },
    );
    // The linked edit appears under BOTH clips.
    let after = render(&core, 2 * BAR_TICKS);
    assert_hits(&after, &[0, 1920, BAR_TICKS, BAR_TICKS + 1920], &[]);
}

/// After `make_slot_unique`, editing the forked pattern changes only
/// that clip's region; the linked sibling plays the old content.
#[test]
fn make_unique_then_edit_changes_only_one() {
    let (mut core, track, _pattern, slot) = kit_project(&[note(36, 0)]);
    add_clip(&mut core, &track, &slot, 0, Some(BAR_TICKS)); // clip A
    let b = add_clip(&mut core, &track, &slot, BAR_TICKS, Some(BAR_TICKS)); // clip B

    let v = dispatch(&mut core, Command::MakeSlotUnique { clip: b });
    let new_pattern = v.value["pattern_ids"][0].as_str().expect("pid").to_string();

    dispatch(
        &mut core,
        Command::AddNotes {
            pattern: new_pattern,
            notes: vec![note(38, 1920)],
        },
    );
    let x = render(&core, 2 * BAR_TICKS);
    // A still plays only its kick; B plays the copied kick + the new
    // snare at its pattern tick 1920.
    assert_hits(&x, &[0, BAR_TICKS, BAR_TICKS + 1920], &[1920]);
}

/// A 1-bar pattern in a 4-bar clip: the loop unrolls once per bar.
#[test]
fn pattern_clip_loops() {
    let (mut core, track, _pattern, slot) = kit_project(&[note(36, 0), note(38, 1920)]);
    add_clip(&mut core, &track, &slot, 0, Some(4 * BAR_TICKS));

    let ep = compile(&core.project(), SR);
    assert_eq!(ep.events.len(), 8, "2 notes × 4 loop passes: {ep:?}");

    let mut hits = Vec::new();
    let mut silences = Vec::new();
    for rep in 0..4u64 {
        hits.push(rep * BAR_TICKS); // kick
        hits.push(rep * BAR_TICKS + 1920); // snare
        silences.push(rep * BAR_TICKS + 960); // between kick and snare
        silences.push(rep * BAR_TICKS + 2880); // after the snare tail
    }
    let x = render(&core, 4 * BAR_TICKS);
    assert_hits(&x, &hits, &silences);
}

/// A mid-pattern split changes nothing audible; a left trim that cuts
/// a note still keeps every kept note at its absolute position.
#[test]
fn split_clip_renders_identically() {
    let notes = vec![note(36, 0), note(38, 960), note(36, 1920), note(38, 2880)];
    let (mut core, track, _pattern, slot) = kit_project(&notes);
    let clip = add_clip(&mut core, &track, &slot, 0, Some(2 * BAR_TICKS));

    let before = render(&core, 2 * BAR_TICKS);

    // Split 480 ticks into the clip's second loop pass.
    let v = dispatch(
        &mut core,
        Command::SplitClip {
            clip,
            at: BAR_TICKS + 480,
        },
    );
    let tail = v.value["clip_ids"][1]
        .as_str()
        .expect("tail id")
        .to_string();
    let after_split = render(&core, 2 * BAR_TICKS);
    assert_eq!(
        before, after_split,
        "a split alone must not change the render"
    );

    // Left-trim the tail by 720 (start 4320→5040): its first note
    // (pattern pos 960 → timeline 4800) is cut; the kept notes stay
    // at their absolute ticks.
    dispatch(
        &mut core,
        Command::TrimClip {
            clip: tail,
            start: Some(BAR_TICKS + 1200),
            len: None,
        },
    );
    let after_trim = render(&core, 2 * BAR_TICKS);
    let f = |t: u64| (t as f64 * SPT).round() as usize;
    // Everything up to the cut point is identical (the last head note
    // is the kick at 3840 whose ~864-tick tail ends by 4704).
    assert_eq!(
        before[..f(4700)],
        after_trim[..f(4700)],
        "head region must be unchanged"
    );
    // The cut snare's region is silent now (gap between the kick tail
    // end ~4704 and the next hit at 5760).
    assert!(
        after_trim[f(4710)..f(5760)].iter().all(|&s| s == 0.0),
        "the cut note must not sound"
    );
    // The kept tail — hits at 5760 and 6720 — is identical.
    assert_eq!(
        before[f(5760)..],
        after_trim[f(5760)..],
        "kept notes must stay in place"
    );
}

/// `duplicate_range` on a clip crossing both range edges preserves
/// content at the exact same relative position — an offline render of
/// the copied range matches the original range sample-for-sample.
#[test]
fn duplicate_range_edge_crossing_renders_identically() {
    let notes = vec![note(36, 0), note(38, 960), note(36, 1920), note(38, 2880)];
    let (mut core, track, _pattern, slot) = kit_project(&notes);
    // One 2-bar clip spanning [0, 7680). Copy [960, 4800) — crosses
    // both left and right edges — to bar 5 (15360).
    add_clip(&mut core, &track, &slot, 0, Some(2 * BAR_TICKS));

    let range_start = 960;
    let range_end = BAR_TICKS + 960;
    let target = 4 * BAR_TICKS;
    dispatch(
        &mut core,
        Command::DuplicateRange {
            start: range_start,
            end: range_end,
            to: target,
            tracks: None,
        },
    );

    // Render 6 bars (covers both the original and the copied range).
    let out = render(&core, 6 * BAR_TICKS);
    let f = |t: u64| (t as f64 * SPT).round() as usize;
    // Compare after the initial pre-range kick tail (~864 ticks from
    // tick 0) has died out — from offset 480 into the range through
    // the end of the range, the copy must match the original exactly.
    let orig = &out[f(range_start + 480)..f(range_end)];
    let copy = &out[f(target + 480)..f(target + (range_end - range_start))];
    assert_eq!(orig.len(), copy.len());
    assert!(
        orig.iter().any(|&s| s.abs() > 0.01),
        "original slice must be audible"
    );
    assert_eq!(
        orig, copy,
        "duplicated edge-crossing range must render identically to the original section"
    );
}
