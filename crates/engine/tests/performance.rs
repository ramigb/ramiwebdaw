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
    let q = u64::from(PPQ);
    build("gm_073", &[], &[(69, 0, q, gestures)], on)
}

/// One track of `preset` (with instrument `params`) playing `notes`
/// (key, start, len, gestures) at 120 bpm.
fn build(
    preset: &str,
    params: &[(&str, f64)],
    notes: &[(u8, u64, u64, Option<NotePerformance>)],
    on: bool,
) -> Project {
    let mut core = Core::new_empty();
    core.dispatch(Command::SetTempo { bpm: 120.0 }, user())
        .unwrap();
    let track = core
        .dispatch(
            Command::AddTrack {
                kind: "instrument".into(),
                instrument_preset: Some(preset.into()),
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
    for (param, v) in params {
        core.dispatch(
            Command::SetInstrumentParam {
                track: track.clone(),
                param: (*param).into(),
                value: (*v).into(),
            },
            user(),
        )
        .unwrap();
    }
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
    let ids = core
        .dispatch(
            Command::AddNotes {
                pattern: pattern.clone(),
                notes: notes
                    .iter()
                    .map(|&(key, start, len, _)| NewNote {
                        key: key.into(),
                        start,
                        len,
                        vel: None,
                        detune: None,
                    })
                    .collect(),
            },
            user(),
        )
        .unwrap()
        .value["note_ids"]
        .clone();
    let performed: Vec<NoteGestures> = notes
        .iter()
        .enumerate()
        .filter_map(|(i, n)| {
            n.3.clone().map(|g| NoteGestures {
                id: ids[i].as_str().unwrap().into(),
                gestures: Some(g),
            })
        })
        .collect();
    if !performed.is_empty() {
        core.dispatch(
            Command::SetPerformance {
                pattern,
                notes: performed,
                on: Some(on),
                phrase: None,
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
    // The shortest lag close to the strongest: a saw scores as high one
    // period further, which would read an octave low.
    let scores: Vec<f64> = (lo..=hi).map(score).collect();
    let max = scores.iter().copied().fold(f64::MIN, f64::max);
    let best = (1..scores.len() - 1)
        .find(|&i| {
            scores[i] >= 0.9 * max && scores[i] >= scores[i - 1] && scores[i] >= scores[i + 1]
        })
        .unwrap_or(0)
        + lo;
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
            phrase: None,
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

fn rms(x: &[f32]) -> f64 {
    (x.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
}

/// Synth, Osmium (phase 2): an octave bend sounds an octave up, flat is
/// byte-identical to no performance, and expr scales loudness.
#[test]
fn synth_and_osmium_follow_bend_and_expr() {
    let q = u64::from(PPQ);
    let (a, b) = (SR as usize / 10, SR as usize * 4 / 10);
    for preset in ["synth_basic", "osmium"] {
        let one = |g: Option<NotePerformance>, on| build(preset, &[], &[(69, 0, q, g)], on);
        let plain = left(&render(&one(None, true)));
        assert_eq!(
            left(&render(&one(Some(octave_up()), false))),
            plain,
            "{preset}: flat = no performance"
        );
        let up = left(&render(&one(Some(octave_up()), true)));
        let ratio = pitch_hz(&up, a, b) / pitch_hz(&plain, a, b);
        assert!(
            (ratio - 2.0).abs() < 0.06,
            "{preset}: octave up, got ×{ratio}"
        );
        let half = NotePerformance {
            expr: vec![[0.0, 0.5]],
            ..Default::default()
        };
        let quiet = left(&render(&one(Some(half), true)));
        let db = 20.0 * (rms(&quiet[a..b]) / rms(&plain[a..b])).log10();
        assert!(
            (db + 6.02).abs() < 0.5,
            "{preset}: expr 0.5 is −6 dB, got {db}"
        );
    }
}

/// A mono legato handoff plays the new note's gestures, not the old ones.
#[test]
fn mono_legato_swaps_to_the_new_notes_gestures() {
    let q = u64::from(PPQ);
    let bend = |cents: f32| {
        Some(NotePerformance {
            bend: vec![[0.0, cents]],
            ..Default::default()
        })
    };
    // A4 +700 = E5 (659 Hz); C5 −1200 = C4 (262 Hz), overlapping → legato.
    let p = build(
        "synth_basic",
        &[("mono", 1.0), ("glide_ms", 0.0)],
        &[(69, 0, q, bend(700.0)), (72, q / 2, q, bend(-1200.0))],
        true,
    );
    let x = left(&render(&p));
    let ms = |m: usize| SR as usize * m / 1000;
    let first = pitch_hz(&x, ms(50), ms(200));
    let second = pitch_hz(&x, ms(300), ms(450));
    assert!((first - 659.3).abs() < 20.0, "first note E5, got {first}");
    assert!(
        (second - 261.6).abs() < 10.0,
        "second note C4, got {second}"
    );
}

/// Resynth (phase 2): partials follow the bend; flat is byte-identical.
#[test]
fn resynth_follows_the_bend() {
    use rdaw_core::{Instrument, Performance, ResynthModel, ResynthPartial, TrackKind};
    let partials = (1..=6)
        .map(|k| ResynthPartial {
            freq_ratio: k as f32,
            gain: 1.0,
            env: vec![0.4 / k as f32; 8],
        })
        .collect();
    let model = ResynthModel {
        source_name: "test".into(),
        f0_hz: 261.6256,
        root_key: 60,
        duration_sec: 1.0,
        partials,
        noise_bands: Vec::new(),
        attack_audio: None,
        attack_ms: 0.0,
        brightness: 0.0,
        decay_stretch: 1.0,
        freeze_sec: Some(0.2),
        morph_amount: 0.0,
        morph_target: None,
    };
    let q = u64::from(PPQ);
    let with = |g: Option<NotePerformance>, on: bool| {
        let mut p = build("synth_basic", &[], &[(60, 0, 2 * q, None)], true);
        p.tracks[0].kind = TrackKind::Instrument {
            instrument: Instrument::Resynth {
                model: model.clone(),
            },
        };
        let pat = p.patterns.values_mut().next().unwrap();
        let id = pat.notes[0].id.clone();
        pat.performance = Performance {
            on,
            notes: g.into_iter().map(|g| (id.clone(), g)).collect(),
        };
        left(&render(&p))
    };
    let plain = with(None, true);
    assert_eq!(
        with(Some(octave_up()), false),
        plain,
        "flat = no performance"
    );
    let (a, b) = (SR as usize / 10, SR as usize * 4 / 10);
    let flat = pitch_hz(&plain, a, b);
    let up = pitch_hz(&with(Some(octave_up()), true), a, b);
    assert!((flat - 261.6).abs() < 8.0, "flat C4, got {flat}");
    assert!((up - 523.3).abs() < 16.0, "octave up, got {up}");
}

/// A slurred pair renders as one GM note (one attack) that bends to the
/// second pitch; with the performance off it is two notes again.
#[test]
fn slur_joins_two_notes_into_one_attack() {
    let e = u64::from(PPQ) / 2;
    let slur = NotePerformance {
        slur: true,
        ..Default::default()
    };
    let notes = [(69, 0, e, None), (76, e, e, Some(slur))];
    let on = compile(&build("gm_073", &[], &notes, true), SR);
    let off = compile(&build("gm_073", &[], &notes, false), SR);
    assert_eq!(on.events.len(), 1, "one attack for the slurred line");
    assert_eq!(off.events.len(), 2, "flat: two attacks");
    let x = left(&render(&build("gm_073", &[], &notes, true)));
    // 120 bpm: the second note starts at 250 ms; read it after the ramp.
    let f = pitch_hz(&x, SR as usize * 300 / 1000, SR as usize * 450 / 1000);
    assert!((f - 659.3).abs() < 15.0, "bent to E5, got {f} Hz");
    assert_eq!(
        render(&build("gm_073", &[], &notes, true)),
        render(&build("gm_073", &[], &notes, true)),
        "deterministic"
    );
}

/// Slurs only join notes the clip plays (a split or trimmed clip keeps its
/// notes), and a Synth plays a slurred line as one voice.
#[test]
fn slur_follows_the_clip_window_and_synths() {
    let e = u64::from(PPQ) / 2;
    let slur = NotePerformance {
        slur: true,
        ..Default::default()
    };
    let notes = [
        (69, 0, e, None),
        (76, e, e, Some(slur.clone())),
        (72, 2 * e, e, Some(slur)),
    ];
    let synth = compile(&build("synth_basic", &[], &notes, true), SR);
    assert_eq!(synth.synth_events.len(), 1, "one synth voice for the line");
    let window = |offset: u64, len: u64, on: bool| {
        let mut p = build("gm_073", &[], &notes, on);
        for c in &mut p.tracks[0].clips {
            if let rdaw_core::Clip::PatternClip {
                offset: o, len: l, ..
            } = c
            {
                *o = offset;
                *l = len;
            }
        }
        compile(&p, SR).events
    };
    assert_eq!(
        window(e, BAR_TICKS - e, true).len(),
        1,
        "clip starting at the 2nd note still plays the rest of the line"
    );
    let head = window(0, e, true);
    let flat = window(0, e, false);
    assert_eq!(head.len(), 1);
    assert_eq!(
        head[0].end, flat[0].end,
        "cut line: head keeps its written length"
    );
}
