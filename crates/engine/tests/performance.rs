//! The performance layer sounds (docs/ideas/player-plan.md): GM notes follow
//! bend and timing gestures, `on: false` is byte-identical to no
//! performance, and renders are deterministic.

use rdaw_core::{
    Command, Core, NewNote, NoteGestures, NotePerformance, Origin, Project, BAR_TICKS, PPQ,
};
use rdaw_engine::{compile, render_offline};

const SR: u32 = 48_000;

fn user() -> Origin {
    Origin::User("test".to_string())
}

/// One GM flute A4 (440 Hz) quarter note at 120 bpm, optionally performed.
fn project(gestures: Option<NotePerformance>, on: bool) -> Project {
    let mut core = Core::new_empty();
    core.dispatch(Command::SetTempo { bpm: 120.0 }, user())
        .unwrap();
    let track = core
        .dispatch(
            Command::AddTrack {
                kind: "instrument".into(),
                instrument_preset: Some("gm_073".into()),
                name: None,
                index: None,
            },
            user(),
        )
        .unwrap()
        .value["track_id"]
        .as_str()
        .unwrap()
        .to_string();
    let r = core
        .dispatch(
            Command::CreatePattern {
                track: track.clone(),
                name: None,
                length_ticks: Some(BAR_TICKS),
            },
            user(),
        )
        .unwrap();
    let pattern = r.value["pattern_id"].as_str().unwrap().to_string();
    let slot = r.value["slot_id"].as_str().unwrap().to_string();
    let id = core
        .dispatch(
            Command::AddNotes {
                pattern: pattern.clone(),
                notes: vec![NewNote {
                    key: 69,
                    start: 0,
                    len: u64::from(PPQ),
                    vel: None,
                    detune: None,
                }],
            },
            user(),
        )
        .unwrap()
        .value["note_ids"][0]
        .as_str()
        .unwrap()
        .to_string();
    if let Some(g) = gestures {
        core.dispatch(
            Command::SetPerformance {
                pattern,
                notes: vec![NoteGestures {
                    id,
                    gestures: Some(g),
                }],
                on: Some(on),
            },
            user(),
        )
        .unwrap();
    }
    core.dispatch(
        Command::AddPatternClip {
            track,
            slot: Some(slot),
            pattern: None,
            start: 0,
            len: Some(BAR_TICKS),
        },
        user(),
    )
    .unwrap();
    core.project()
}

fn render(p: &Project) -> Vec<f32> {
    render_offline(&compile(p, SR), SR, SR as usize, 256)
}

/// Left channel of interleaved stereo.
fn left(s: &[f32]) -> Vec<f32> {
    s.iter().step_by(2).copied().collect()
}

/// Strongest autocorrelation period in 1–5 ms → Hz, over `[a, b)` frames.
fn pitch_hz(x: &[f32], a: usize, b: usize) -> f64 {
    let seg = &x[a..b];
    let (lo, hi) = (SR as usize / 1000, SR as usize / 200);
    let n = seg.len() - hi;
    let score = |lag: usize| {
        (0..n)
            .map(|i| f64::from(seg[i] * seg[i + lag]))
            .sum::<f64>()
    };
    let best = (lo..hi)
        .max_by(|&l, &m| score(l).total_cmp(&score(m)))
        .unwrap();
    f64::from(SR) / best as f64
}

fn onset(x: &[f32]) -> usize {
    x.iter().position(|v| v.abs() > 0.01).expect("audible")
}

fn octave_up() -> NotePerformance {
    NotePerformance {
        bend: vec![[0.0, 1200.0]],
        ..Default::default()
    }
}

#[test]
fn bypass_is_byte_identical_and_performance_changes_the_sound() {
    let plain = render(&project(None, true));
    assert_eq!(
        render(&project(Some(octave_up()), false)),
        plain,
        "on:false = no performance"
    );
    let performed = render(&project(Some(octave_up()), true));
    assert_ne!(performed, plain);
    assert_eq!(
        render(&project(Some(octave_up()), true)),
        performed,
        "deterministic"
    );
}

#[test]
fn gm_follows_the_bend_curve() {
    let (a, b) = (SR as usize / 10, SR as usize * 4 / 10);
    let flat = pitch_hz(&left(&render(&project(None, true))), a, b);
    let up = pitch_hz(&left(&render(&project(Some(octave_up()), true))), a, b);
    assert!(
        (flat - 440.0).abs() < 15.0,
        "flat A4 near 440 Hz, got {flat}"
    );
    assert!(
        (up - 880.0).abs() < 30.0,
        "+1200 cents is an octave up, got {up}"
    );
}

#[test]
fn a_note_shifted_past_its_neighbour_still_plays() {
    // Note A (written at 0) is pushed 300 ms late, past note B (written at
    // 250 ms): both onsets must sound, in played order.
    let mut core = Core::new_empty();
    core.dispatch(Command::SetTempo { bpm: 120.0 }, user())
        .unwrap();
    let track = core
        .dispatch(
            Command::AddTrack {
                kind: "instrument".into(),
                instrument_preset: Some("gm_073".into()),
                name: None,
                index: None,
            },
            user(),
        )
        .unwrap()
        .value["track_id"]
        .as_str()
        .unwrap()
        .to_string();
    let r = core
        .dispatch(
            Command::CreatePattern {
                track: track.clone(),
                name: None,
                length_ticks: Some(BAR_TICKS),
            },
            user(),
        )
        .unwrap();
    let pattern = r.value["pattern_id"].as_str().unwrap().to_string();
    let slot = r.value["slot_id"].as_str().unwrap().to_string();
    let quarter = u64::from(PPQ);
    let ids = core
        .dispatch(
            Command::AddNotes {
                pattern: pattern.clone(),
                notes: vec![
                    NewNote {
                        key: 69,
                        start: 0,
                        len: quarter / 4,
                        vel: None,
                        detune: None,
                    },
                    NewNote {
                        key: 81,
                        start: quarter / 2,
                        len: quarter / 4,
                        vel: None,
                        detune: None,
                    },
                ],
            },
            user(),
        )
        .unwrap()
        .value["note_ids"]
        .clone();
    core.dispatch(
        Command::SetPerformance {
            pattern,
            notes: vec![NoteGestures {
                id: ids[0].as_str().unwrap().into(),
                gestures: Some(NotePerformance {
                    shift_ms: 300.0,
                    ..Default::default()
                }),
            }],
            on: None,
        },
        user(),
    )
    .unwrap();
    core.dispatch(
        Command::AddPatternClip {
            track,
            slot: Some(slot),
            pattern: None,
            start: 0,
            len: Some(BAR_TICKS),
        },
        user(),
    )
    .unwrap();
    let x = left(&render(&core.project()));
    let b = onset(&x);
    assert!(
        // Within 30 ms: the flute's attack takes ~17 ms to cross the onset level.
        b.abs_diff(SR as usize / 4) < SR as usize * 3 / 100,
        "B (A5) first, at 250 ms: {b}"
    );
    let a = SR as usize * 3 / 10;
    assert!(
        (pitch_hz(&x, a + 2400, a + 9600) - 440.0).abs() < 15.0,
        "A4 sounds after its shift"
    );
}

#[test]
fn shift_moves_the_onset_and_keeps_the_written_note() {
    let late = NotePerformance {
        shift_ms: 100.0,
        ..Default::default()
    };
    let p = project(Some(late), true);
    let plain = onset(&left(&render(&project(None, true))));
    let moved = onset(&left(&render(&p)));
    let want = SR as usize / 10;
    assert!(
        moved.abs_diff(plain + want) < 64,
        "plain {plain}, moved {moved}, want +{want}"
    );
    assert_eq!(p.patterns.values().next().unwrap().notes[0].start, 0);
}
