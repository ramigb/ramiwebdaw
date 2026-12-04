//! C-126 / M6-2: a quantized alternative switch while playing lands on
//! the exact sample of the next boundary — bar or beat — and never
//! clicks (docs/milestones.md: "an alternative switch requested mid-bar
//! lands exactly on the next bar's sample. No clicks").
//!
//! All projects run at 120 BPM / 48 kHz, so one tick is exactly
//! 25 frames and every expectation is frame-exact. A and B play
//! different kit hits at DISJOINT tick positions, so an onset's frame
//! alone says which project produced it — no spectral matching needed.

use std::sync::Arc;

use rdaw_core::{
    Command, Core, Instrument, NewNote, Origin, Project, SamplerMode, TrackKind, BAR_TICKS, PPQ,
    STEP_TICKS,
};
use rdaw_engine::{compile, render_offline, render_offline_with_switch, Engine, EngineProject};

const SR: u32 = 48_000;
/// Samples per tick at 120 BPM / 48 kHz.
const SPT: f64 = 25.0;

const KICK: u64 = 36;
const SNARE: u64 = 38;
const HAT: u64 = 42;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

fn tick_to_frame(tick: u64) -> u64 {
    (tick as f64 * SPT).round() as u64
}

/// A one-track starter-kit project at 120 BPM: `hits` are
/// (key, start_tick) inside a 1-bar pattern unrolled by a 4-bar clip.
/// `loop_ticks` optionally wraps playback in a `[0, n)` loop.
fn kit_project(hits: &[(u64, u64)], loop_ticks: Option<u64>) -> EngineProject {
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
    // C-296 stages the starter-kit WAVs to different peaks; these tests
    // detect onsets against a shared 30%-of-peak threshold, so the
    // fixture lifts each pad back to one common peak (−7 dBFS) — it
    // exercises switch mechanics, not levels.
    for (pad, sample) in kit_pads(&core.project(), &track) {
        let lift = match sample.as_str() {
            "kit:kick" | "kit:kick_808" => 0.0,
            "kit:tom" => 8.0,
            "kit:snare" | "kit:rim" | "kit:hat_closed" => 12.0,
            _ => 10.0,
        };
        core.dispatch(
            Command::UpdatePad {
                track: track.clone(),
                pad,
                key: None,
                sample: None,
                gain_db: Some(lift),
                pan: None,
                pitch: None,
                start: None,
                end: None,
                attack_ms: None,
                decay_ms: None,
                sustain: None,
                release_ms: None,
                choke: None,
                mode: None,
                mute: None,
                solo: None,
            },
            user(),
        )
        .expect("update_pad");
    }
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
            pattern,
            notes: hits
                .iter()
                .map(|&(key, start)| NewNote {
                    key,
                    start,
                    len: STEP_TICKS,
                    vel: None,
                    detune: None,
                })
                .collect(),
        },
        user(),
    )
    .expect("add_notes");
    core.dispatch(
        Command::AddPatternClip {
            track,
            slot: Some(slot),
            pattern: None,
            start: 0,
            len: Some(4 * BAR_TICKS),
        },
        user(),
    )
    .expect("add_pattern_clip");
    if let Some(end) = loop_ticks {
        core.dispatch(
            Command::SetLoop {
                start: Some(0),
                end: Some(end),
                clear: None,
            },
            user(),
        )
        .expect("set_loop");
    }
    compile(&core.project(), SR)
}

/// Ids of every pad on `track`'s kit.
fn kit_pads(project: &Project, track: &str) -> Vec<(String, String)> {
    let track = project
        .tracks
        .iter()
        .find(|t| t.id == track)
        .expect("track");
    let TrackKind::Instrument { instrument } = &track.kind else {
        panic!("expected an instrument track")
    };
    let Instrument::Sampler {
        mode: SamplerMode::Kit { pads },
    } = instrument
    else {
        panic!("track {} is not a kit sampler", track.id)
    };
    pads.iter()
        .map(|p| (p.id.clone(), p.sample.clone()))
        .collect()
}

/// A one-track `synth_basic` project at 120 BPM with a single sustained
/// note — for the no-click test.
fn synth_project(key: u64, start: u64, len: u64) -> EngineProject {
    let mut core = Core::new();
    core.dispatch(Command::SetTempo { bpm: 120.0 }, user())
        .expect("set_tempo");
    let r = core
        .dispatch(
            Command::AddTrack {
                kind: "instrument".to_string(),
                instrument_preset: Some("synth_basic".to_string()),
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
            pattern,
            notes: vec![NewNote {
                key,
                start,
                len,
                vel: None,
                detune: None,
            }],
        },
        user(),
    )
    .expect("add_notes");
    core.dispatch(
        Command::AddPatternClip {
            track,
            slot: Some(slot),
            pattern: None,
            start: 0,
            len: Some(4 * BAR_TICKS),
        },
        user(),
    )
    .expect("add_pattern_clip");
    compile(&core.project(), SR)
}

/// Left channel of an interleaved stereo buffer.
fn mono(stereo: &[f32]) -> Vec<f32> {
    stereo.chunks_exact(2).map(|frame| frame[0]).collect()
}

/// Onset detector in the style of swing.rs: an onset is the first
/// sample whose |x| rises above 30% of the signal peak while armed —
/// the kit hits' first samples are ≥30% of peak, so that index IS the
/// hit's start frame (±1). Re-arms after |x| stays under 5% of peak for
/// ≥500 consecutive samples; a 12 000-sample refractory is far below
/// the smallest hit spacing used here (24 000 frames).
fn onsets(x: &[f32]) -> Vec<usize> {
    let peak = x.iter().fold(0.0f32, |a, b| a.max(b.abs()));
    let hi = peak * 0.3;
    let lo = peak * 0.05;
    let mut out = Vec::new();
    let mut armed = true;
    let mut quiet = usize::MAX;
    let mut last = 0usize;
    for (i, &v) in x.iter().enumerate() {
        if v.abs() < lo {
            quiet = quiet.saturating_add(1);
        } else {
            quiet = 0;
        }
        if quiet >= 500 {
            armed = true;
        }
        if armed && v.abs() > hi && (out.is_empty() || i - last > 12_000) {
            out.push(i);
            last = i;
            armed = false;
        }
    }
    out
}

/// An onset exists within ±1 frame of `frame` (sample-exact per the
/// detector's comment, one frame of slack for rounding).
fn has_onset(onsets: &[usize], frame: u64) -> bool {
    onsets.iter().any(|&f| (f as u64).abs_diff(frame) <= 1)
}

/// No onset within ±`radius` frames of `frame`.
fn no_onset_near(onsets: &[usize], frame: u64, radius: u64) -> bool {
    !onsets.iter().any(|&f| (f as u64).abs_diff(frame) <= radius)
}

/// The M6 done-when: a switch requested mid-bar lands on the exact
/// frame of the next bar. A = kick on beats 2 and 4 (ticks 960/2880),
/// B = snare on beats 1 and 3 (ticks 0/1920) — disjoint positions, so
/// each onset's frame names its project. Requested at tick 1920
/// (mid-bar), the flip must land at frame `tick_to_frame(3840)`:
/// A's pre-switch onsets are unchanged, B's first onset is exactly
/// there, and nothing fires at A positions afterwards. Same result
/// whether the switch splits a block (512) or sits on a block edge (64).
#[test]
fn alternative_switch_lands_on_next_bar() {
    let a = kit_project(&[(KICK, 960), (KICK, 2880)], None);
    let b = kit_project(&[(SNARE, 0), (SNARE, 1920)], None);
    let switch = tick_to_frame(BAR_TICKS); // 96 000
    let frames = 250_000;

    let mut per_block = Vec::new();
    for block in [64usize, 512] {
        let audio =
            render_offline_with_switch(&a, &b, tick_to_frame(1920), BAR_TICKS, SR, frames, block);
        let on = onsets(&mono(&audio));

        // A's kicks before the switch — unchanged.
        for tick in [960u64, 2880] {
            assert!(
                has_onset(&on, tick_to_frame(tick)),
                "block {block}: missing A kick at tick {tick} — onsets {on:?}"
            );
        }
        // First B onset at exactly the switch frame (≤ 1 frame).
        let first_b = on
            .iter()
            .copied()
            .filter(|&f| f >= switch as usize)
            .min()
            .expect("a B onset after the switch");
        assert!(
            (first_b as u64).abs_diff(switch) <= 1,
            "block {block}: first B onset at {first_b}, want {switch} (±1)"
        );
        // B keeps firing on ITS positions: ticks 5760, 7680, 9600.
        for tick in [5760u64, 7680, 9600] {
            assert!(
                has_onset(&on, tick_to_frame(tick)),
                "block {block}: missing B snare at tick {tick} — onsets {on:?}"
            );
        }
        // No A onset at or after the switch: A positions are ticks
        // 960/2880 mod 3840 → 4800, 6720, 8640.
        for tick in [4800u64, 6720, 8640] {
            assert!(
                no_onset_near(&on, tick_to_frame(tick), 1_000),
                "block {block}: A-position onset at tick {tick} — onsets {on:?}"
            );
        }
        per_block.push(on);
    }
    assert_eq!(
        per_block[0], per_block[1],
        "block size must not change the scheduled onsets"
    );
}

/// `quantize:"beat"`: a switch requested at tick 1000 lands on the next
/// beat — tick 1920 → frame 48 000. A = kick on beat 2 (tick 960),
/// B = snare on beat 3 (tick 1920).
#[test]
fn alternative_switch_beat_quantum() {
    let a = kit_project(&[(KICK, 960)], None);
    let b = kit_project(&[(SNARE, 1920)], None);
    let switch = tick_to_frame(2 * u64::from(PPQ)); // 48 000
    let audio = render_offline_with_switch(
        &a,
        &b,
        tick_to_frame(1000),
        u64::from(PPQ),
        SR,
        130_000,
        512,
    );
    let on = onsets(&mono(&audio));

    assert!(has_onset(&on, tick_to_frame(960)), "A kick before: {on:?}");
    let first_b = on
        .iter()
        .copied()
        .filter(|&f| f >= switch as usize)
        .min()
        .expect("a B onset after the switch");
    assert!(
        (first_b as u64).abs_diff(switch) <= 1,
        "first B onset at {first_b}, want {switch} (±1)"
    );
    // A's next hit would have been tick 4800 — gone.
    assert!(
        no_onset_near(&on, tick_to_frame(4800), 1_000),
        "A kept playing past the switch: {on:?}"
    );
}

/// The wrap-first rule: inside a 2-beat loop the playhead wraps long
/// before the next bar, so a "bar" switch lands on the loop start
/// instead — musically the wrap IS the next bar. A = kick on beat 2,
/// B = snare on beat 1; the loop is [0, 1920) ticks = 48 000 frames.
#[test]
fn alternative_switch_lands_on_loop_wrap() {
    let a = kit_project(&[(KICK, 960), (KICK, 2880)], Some(2 * u64::from(PPQ)));
    let b = kit_project(&[(SNARE, 0), (SNARE, 1920)], Some(2 * u64::from(PPQ)));
    // Requested at tick 1 000 with "bar" → the nominal boundary is
    // 96 000, but the loop wraps at 48 000 first.
    let audio =
        render_offline_with_switch(&a, &b, tick_to_frame(1000), BAR_TICKS, SR, 200_000, 512);
    let on = onsets(&mono(&audio));

    // A's kick inside the first lap only.
    assert!(has_onset(&on, tick_to_frame(960)), "A kick: {on:?}");
    // From the first wrap (frame 48 000) B's looped beat-1 snare fires
    // every lap — 48 000 frames each.
    for frame in [48_000u64, 96_000, 144_000, 192_000] {
        assert!(
            has_onset(&on, frame),
            "B snare at loop start {frame}: {on:?}"
        );
    }
    // A's tick-960 hit would have repeated every lap — gone after 48 000.
    for tick in [2_880u64, 4_800, 6_720] {
        assert!(
            no_onset_near(&on, tick_to_frame(tick), 1_000),
            "A-position onset at tick {tick}: {on:?}"
        );
    }
}

/// M6 done-when, second half: no click at the switch. A's sustained
/// synth note crosses the boundary untouched (sounding voices finish);
/// B brings a kick that only fires at tick 4800 — outside the ±64-frame
/// window around the switch. The window's max sample-to-sample delta
/// must not exceed the same render's max away from the switch: the note
/// is periodic (a saw resets every ~184 frames), so the window can hold
/// nothing the baseline regions don't — a click would be a lone spike
/// far above it.
#[test]
fn alternative_switch_no_discontinuity() {
    let a = synth_project(60, 0, 2 * BAR_TICKS);
    let b = kit_project(&[(KICK, 960)], None);
    let switch = tick_to_frame(BAR_TICKS) as usize; // 96 000
    let audio =
        render_offline_with_switch(&a, &b, tick_to_frame(1920), BAR_TICKS, SR, 200_000, 512);
    let x = mono(&audio);
    let reference = mono(&render_offline(&a, SR, 200_000, 512));

    // The swap really happened: before the boundary the render is the
    // same deterministic signal as A alone; at tick 4 800 B's kick
    // adds a transient the A-only render never had.
    assert_eq!(
        &x[..switch - 1_000],
        &reference[..switch - 1_000],
        "the render is bit-identical to A alone before the switch"
    );
    let kick_diff = (119_500..125_000)
        .map(|i| (x[i] - reference[i]).abs())
        .fold(0.0f32, f32::max);
    assert!(
        kick_diff > 0.05,
        "B's kick sounds after the swap (max diff {kick_diff})"
    );

    let max_delta = |s: &[f32]| {
        s.windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0f32, f32::max)
    };
    let around = max_delta(&x[switch - 64..switch + 64]);
    let baseline = max_delta(&x[40_000..90_000]).max(max_delta(&x[140_000..190_000]));
    assert!(
        around <= baseline + 1e-5,
        "click at the switch: max |dx| {around} in ±64 frames vs {baseline} baseline"
    );
}

/// Stopping before the boundary flushes the pending swap: the doc
/// already names B active, so a stopped engine must not keep A armed
/// for the next `play`.
#[test]
fn stop_applies_pending_switch() {
    let a = kit_project(&[(KICK, 960), (KICK, 2880)], None);
    let b = kit_project(&[(SNARE, 0), (SNARE, 1920)], None);
    let switch = tick_to_frame(BAR_TICKS); // 96 000

    let mut engine = Engine::new(SR);
    engine.set_project(Arc::new(a));
    engine.play();
    let mut pre = vec![0.0f32; 2 * 50_000];
    engine.process(&mut pre); // playhead ≈ tick 2 000, mid-bar
    engine.set_project_quantized(Arc::new(b), BAR_TICKS);
    assert_eq!(engine.pending_switch_frame(), Some(switch));

    engine.stop();
    assert_eq!(
        engine.pending_switch_frame(),
        None,
        "stop applies the pending swap at once"
    );
    assert!(
        engine.take_retired().is_some(),
        "the retired project left through the retire slot"
    );

    engine.play();
    let mut out = vec![0.0f32; 2 * 60_000];
    engine.process(&mut out);
    // Absolute frame = index + 50 000 (the playhead held across stop).
    let on: Vec<usize> = onsets(&mono(&out))
        .into_iter()
        .map(|f| f + 50_000)
        .collect();
    // B's first hit after the resume position (tick 2 000) is its
    // beat-1 snare at tick 3 840; A's kick at tick 2 880 stays silent.
    assert!(
        has_onset(&on, tick_to_frame(3840)),
        "B's snare after resume: {on:?}"
    );
    assert!(
        no_onset_near(&on, tick_to_frame(2880), 1_000),
        "A's kick would sound if the swap had not been applied: {on:?}"
    );
}

/// A mid-bar seek flushes the pending swap too: the jump lands inside
/// the NEW project, and playback from tick 0 is B's content.
#[test]
fn seek_applies_pending_switch() {
    let a = kit_project(&[(KICK, 960), (KICK, 2880)], None);
    let b = kit_project(&[(SNARE, 0), (SNARE, 1920)], None);

    let mut engine = Engine::new(SR);
    engine.set_project(Arc::new(a));
    engine.play();
    let mut pre = vec![0.0f32; 2 * 50_000];
    engine.process(&mut pre); // playhead ≈ tick 2 000, mid-bar
    engine.set_project_quantized(Arc::new(b), BAR_TICKS);
    assert_eq!(engine.pending_switch_frame(), Some(96_000));

    engine.set_playhead(0);
    assert_eq!(
        engine.pending_switch_frame(),
        None,
        "the seek applied the pending swap"
    );
    assert!(
        engine.take_retired().is_some(),
        "the retired project left through the retire slot"
    );

    let mut out = vec![0.0f32; 2 * 150_000];
    engine.process(&mut out);
    let on = onsets(&mono(&out));
    // B from tick 0: snares on beats 1 and 3 → frames 0, 48 000, 96 000,
    // 144 000. A's kick positions (960, 2880 → 24 000, 72 000) silent.
    for frame in [0u64, 48_000, 96_000, 144_000] {
        assert!(has_onset(&on, frame), "B snare at {frame}: {on:?}");
    }
    for frame in [24_000u64, 72_000, 120_000] {
        assert!(
            no_onset_near(&on, frame, 1_000),
            "A-position onset at {frame}: {on:?}"
        );
    }
}

/// A quantized request on a stopped engine is a plain immediate swap.
#[test]
fn alternative_switch_stopped_is_immediate() {
    let a = kit_project(&[(KICK, 960), (KICK, 2880)], None);
    let b = kit_project(&[(SNARE, 0), (SNARE, 1920)], None);
    let mut engine = Engine::new(SR);
    engine.set_project(Arc::new(a));
    let retired = engine.set_project_quantized(Arc::new(b), BAR_TICKS);
    assert!(retired.is_some(), "the old project is retired");
    assert_eq!(engine.pending_switch_frame(), None, "nothing pending");

    engine.play();
    let mut buf = vec![0.0f32; 2 * 50_000];
    engine.process(&mut buf);
    let on = onsets(&mono(&buf));
    // B's beat-1 snare already sounding at frame 0; A's kick position
    // (tick 960 → frame 24 000) stays silent.
    assert!(has_onset(&on, 0), "B content from frame 0: {on:?}");
    assert!(
        no_onset_near(&on, tick_to_frame(960), 1_000),
        "A's kick would still sound if the swap had not happened: {on:?}"
    );
}

/// An unrelated project push while a quantized swap is pending becomes
/// the new pending content — the switch frame does NOT move.
#[test]
fn plain_set_project_while_pending_keeps_switch_frame() {
    let a = kit_project(&[(KICK, 960), (KICK, 1920)], None);
    let b = kit_project(&[(SNARE, 0), (SNARE, 1920)], None);
    let c = kit_project(&[(HAT, 2880)], None);
    let switch = tick_to_frame(BAR_TICKS); // 96 000

    let mut engine = Engine::new(SR);
    engine.set_project(Arc::new(a));
    engine.play();
    // Advance to mid-bar: 50 000 frames = tick 2 000.
    let mut pre = vec![0.0f32; 2 * 50_000];
    engine.process(&mut pre);

    assert!(
        engine
            .set_project_quantized(Arc::new(b), BAR_TICKS)
            .is_none(),
        "nothing was pending before"
    );
    assert_eq!(engine.pending_switch_frame(), Some(switch));

    // The unrelated edit replaces the pending content, keeps the frame.
    let displaced = engine.set_project(Arc::new(c));
    assert!(displaced.is_some(), "the replaced pending B is retired");
    assert_eq!(
        engine.pending_switch_frame(),
        Some(switch),
        "the switch frame is kept"
    );

    // Render past the boundary (playhead 50 000 → 190 000).
    let mut out = vec![0.0f32; 2 * 140_000];
    engine.process(&mut out);
    // Absolute frame = index + 50 000.
    let on: Vec<usize> = onsets(&mono(&out))
        .into_iter()
        .map(|f| f + 50_000)
        .collect();

    // No early flip: C's beat-4 hat would have fired at tick 2880.
    assert!(
        no_onset_near(&on, tick_to_frame(2880), 1_000),
        "an early flip would sound C at tick 2880: {on:?}"
    );
    // And not B either: B's positions (0/1920) are silent post-switch.
    for tick in [3840u64, 5760] {
        assert!(
            no_onset_near(&on, tick_to_frame(tick), 1_000),
            "B-position onset at tick {tick}: {on:?}"
        );
    }
    // A stopped sounding: its post-switch positions are silent.
    for tick in [4800u64, 5760, 8640] {
        assert!(
            no_onset_near(&on, tick_to_frame(tick), 1_000),
            "A-position onset at tick {tick}: {on:?}"
        );
    }
    // C's first post-switch hit lands at tick 6720 (2880 mod 3840).
    assert!(
        has_onset(&on, tick_to_frame(6720)),
        "C's hat after the switch: {on:?}"
    );
    assert_eq!(engine.pending_switch_frame(), None, "the swap landed");
}

/// C-140: `Engine::pending_switch_tick` — the publish-facing tick view
/// of a pending swap: the landing frame rounded to the sounding
/// project's ticks, or the loop START's tick when the loop wraps
/// before the switch frame (the flip lands there instead).
#[test]
fn pending_switch_tick_reports_landing() {
    let mut engine = Engine::new(SR);
    engine.set_project(Arc::new(kit_project(&[(KICK, 0)], None)));
    engine.play();
    let mut out = vec![0.0f32; 2 * 10_000];
    engine.process(&mut out); // playhead ≈ tick 400, mid-bar
    engine.set_project_quantized(Arc::new(kit_project(&[(SNARE, 0)], None)), BAR_TICKS);
    assert_eq!(engine.pending_switch_tick(), Some(BAR_TICKS));

    // A `[0, 1920)` loop wraps at frame 48 000 — before the bar-line
    // switch frame at 96 000: the swap lands on the loop start, so the
    // published tick is 0, not 3 840.
    let mut engine = Engine::new(SR);
    engine.set_project(Arc::new(kit_project(&[(KICK, 0)], Some(1920))));
    engine.play();
    engine.process(&mut out); // playhead ≈ tick 400, inside the loop
    engine.set_project_quantized(Arc::new(kit_project(&[(SNARE, 0)], None)), BAR_TICKS);
    assert_eq!(
        engine.pending_switch_tick(),
        Some(0),
        "the loop wraps before the switch frame — the swap lands on the loop start"
    );
}
