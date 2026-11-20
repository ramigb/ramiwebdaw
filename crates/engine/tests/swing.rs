//! M2-2 acceptance tests: a pattern's `swing` (set via `set_swing`)
//! delays every 2nd 16th at playback — sample-exact, per-pattern,
//! never baked into the document notes (docs/milestones.md:59-67).
//!
//! Curve: within each 8th-note cell (480 ticks from the pattern start)
//! `[0,240]→[0,240+d]`, `[240,480]→[240+d,480]`, `d = swing × 80`.
//! At 120 BPM / 48 kHz one tick is exactly 25 frames, so swing 0.5
//! delays an odd 16th by 40 ticks = 1 000 frames.

use rdaw_core::{Command, Core, NewNote, Origin, Query, BAR_TICKS, STEP_TICKS};
use rdaw_engine::{compile, render_offline};

const SR: u32 = 48_000;
/// Samples per tick at 120 BPM / 48 kHz.
const SPT: f64 = 25.0;
/// Closed hat on the starter kit (GM 42): a 4 800-sample hit whose
/// first sample is 37% of peak and whose tail drops under 5% well
/// before the minimum 5 000-frame gap used here.
const HAT: u64 = 42;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

/// One Drums track (starter kit), a 1-bar pattern of closed hats on
/// every 16th, one clip from tick 0 of `clip_len` ticks — all through
/// real commands. `swing` is applied via `set_swing` when `Some`.
/// Returns the core (kept by the caller so queries/commands can
/// follow) and the pattern id.
fn hat_project(clip_len: Option<u64>, swing: Option<f64>) -> (Core, String) {
    let mut core = Core::new();
    core.dispatch(Command::SetTempo { bpm: 120.0 }, user())
        .expect("set_tempo");
    let r = core
        .dispatch(
            Command::AddTrack {
                kind: "instrument".to_string(),
                instrument_preset: Some("starter_kit".to_string()),
                name: None,
                index: None,
            },
            user(),
        )
        .expect("add_track");
    let track = r.value["track_id"].as_str().expect("track_id").to_string();

    let r = core
        .dispatch(
            Command::CreatePattern {
                track: track.clone(),
                name: None,
                length_ticks: None,
            },
            user(),
        )
        .expect("create_pattern");
    let pattern = r.value["pattern_id"]
        .as_str()
        .expect("pattern_id")
        .to_string();
    let slot = r.value["slot_id"].as_str().expect("slot_id").to_string();

    core.dispatch(
        Command::AddNotes {
            pattern: pattern.clone(),
            notes: (0..16u64)
                .map(|step| NewNote {
                    key: HAT,
                    start: step * STEP_TICKS,
                    len: STEP_TICKS,
                    vel: None,
                    detune: None,
                })
                .collect(),
        },
        user(),
    )
    .expect("add_notes");

    if let Some(amount) = swing {
        core.dispatch(
            Command::SetSwing {
                pattern: pattern.clone(),
                amount,
            },
            user(),
        )
        .expect("set_swing");
    }

    core.dispatch(
        Command::AddPatternClip {
            track,
            slot: Some(slot),
            pattern: None,
            start: 0,
            len: clip_len,
        },
        user(),
    )
    .expect("add_pattern_clip");
    (core, pattern)
}

/// Left channel of an interleaved stereo buffer.
fn mono(stereo: &[f32]) -> Vec<f32> {
    stereo.chunks_exact(2).map(|frame| frame[0]).collect()
}

/// Onset detector for closed hats at ≥5 000-frame spacing: an onset is
/// the first sample whose |x| rises above 30% of the signal peak while
/// armed — the hat's first sample is 37% of peak, so that index IS the
/// hit's start frame. Armed starts true and re-arms after |x| stays
/// below 5% of peak for ≥500 consecutive samples (the tail drops under
/// 5% by ~2 800, the smallest gap here is 5 000); a 4 800-sample
/// refractory blocks any double-trigger inside one hit.
fn hat_onsets(x: &[f32]) -> Vec<usize> {
    let peak = x.iter().fold(0.0f32, |a, b| a.max(b.abs()));
    let hi = peak * 0.3;
    let lo = peak * 0.05;
    let mut onsets = Vec::new();
    let mut armed = true;
    let mut quiet = usize::MAX;
    let mut last = 0usize;
    for (i, &v) in x.iter().enumerate() {
        let a = v.abs();
        if a < lo {
            quiet = quiet.saturating_add(1);
        } else {
            quiet = 0;
        }
        if quiet >= 500 {
            armed = true;
        }
        if armed && a > hi && (onsets.is_empty() || i - last > 4800) {
            onsets.push(i);
            last = i;
            armed = false;
        }
    }
    onsets
}

/// Expected event frame for 16th `step` in pattern repeat `rep` when
/// odd 16ths are delayed `delay_ticks` ticks (40 at swing 0.5, 80 at
/// swing 1.0): `(rep·BAR + step·STEP [+ delay]) × 25`, rounded as
/// `tick_to_frame` does.
fn expected_frame(rep: u64, step: u64, delay_ticks: f64) -> u64 {
    let tick = (rep * BAR_TICKS + step * STEP_TICKS) as f64
        + if step % 2 == 1 { delay_ticks } else { 0.0 };
    (tick * SPT).round() as u64
}

/// Assert `onsets` is exactly `expected` (in frames), each within ±1
/// sample — tighter than the ±1 ms used elsewhere: "exact".
fn assert_onsets_exact(onsets: &[usize], expected: &[u64]) {
    assert_eq!(onsets.len(), expected.len(), "onsets: {onsets:?}");
    for (i, (&got, &want)) in onsets.iter().zip(expected.iter()).enumerate() {
        assert!(
            got.abs_diff(want as usize) <= 1,
            "onset {i}: got {got}, want {want} (±1)"
        );
    }
}

/// M2 "swing 50% timing is exact": 16 hats on every 16th at 120 BPM,
/// swing 0.5 → even 16ths at `step×6 000` frames, odd 16ths at
/// `step×6 000 + 1 000` (40 ticks × 25). The scheduled frames must be
/// exactly right and the rendered onsets within ±1 sample.
#[test]
fn swing_50_percent_timing_is_exact() {
    let (core, _pattern) = hat_project(Some(BAR_TICKS), Some(0.5));
    let ep = compile(&core.project(), SR);

    let expected: Vec<u64> = (0..16).map(|s| expected_frame(0, s, 40.0)).collect();
    let frames: Vec<u64> = ep.events.iter().map(|e| e.frame).collect();
    assert_eq!(frames, expected, "scheduled event frames");

    let audio = render_offline(&ep, SR, 100_000, 333);
    assert_onsets_exact(&hat_onsets(&mono(&audio)), &expected);
}

/// Swing 0 (the default) schedules straight 16ths: `step×6 000`.
#[test]
fn swing_zero_is_straight() {
    let (core, _pattern) = hat_project(Some(BAR_TICKS), None);
    let ep = compile(&core.project(), SR);

    let expected: Vec<u64> = (0..16).map(|s| expected_frame(0, s, 0.0)).collect();
    let frames: Vec<u64> = ep.events.iter().map(|e| e.frame).collect();
    assert_eq!(frames, expected, "scheduled event frames");

    let audio = render_offline(&ep, SR, 100_000, 333);
    assert_onsets_exact(&hat_onsets(&mono(&audio)), &expected);
}

/// Swing is a scheduling property: `set_swing` must not rewrite the
/// pattern's note starts in the document.
#[test]
fn swing_does_not_change_doc_notes() {
    let (mut core, pattern) = hat_project(Some(BAR_TICKS), None);
    let note_starts = |core: &Core| -> Vec<u64> {
        let v = core
            .query(Query::GetPattern {
                pattern: pattern.clone(),
            })
            .expect("get_pattern");
        v["pattern"]["notes"]
            .as_array()
            .expect("notes array")
            .iter()
            .map(|n| n["start"].as_u64().expect("note start"))
            .collect()
    };

    let before = note_starts(&core);
    core.dispatch(
        Command::SetSwing {
            pattern: pattern.clone(),
            amount: 0.7,
        },
        user(),
    )
    .expect("set_swing");
    let after = note_starts(&core);

    assert_eq!(after, before, "set_swing rewrote doc notes");
    assert_eq!(
        after,
        (0..16u64).map(|s| s * STEP_TICKS).collect::<Vec<_>>(),
        "notes no longer on the 16ths"
    );
}

/// A two-bar clip over a one-bar swung pattern unrolls the warp per
/// repeat: bar 2's offbeats are delayed exactly like bar 1's.
#[test]
fn swing_applies_per_pattern_repeat() {
    let (core, _pattern) = hat_project(Some(2 * BAR_TICKS), Some(0.5));
    let ep = compile(&core.project(), SR);

    let expected: Vec<u64> = (0..2u64)
        .flat_map(|rep| (0..16u64).map(move |s| expected_frame(rep, s, 40.0)))
        .collect();
    let frames: Vec<u64> = ep.events.iter().map(|e| e.frame).collect();
    assert_eq!(frames, expected, "scheduled event frames");

    let audio = render_offline(&ep, SR, 200_000, 333);
    assert_onsets_exact(&hat_onsets(&mono(&audio)), &expected);
}
