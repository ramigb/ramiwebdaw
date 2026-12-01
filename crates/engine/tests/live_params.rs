//! Runtime-only continuous-control previews (`preview_param`'s engine
//! fast path): a live strip/synth value moves the sounding graph without
//! recompiling or writing the document, using the same fixed-capacity
//! live copies as automation.

use std::sync::Arc;

use rdaw_core::{Command, Core, Instrument, NewNote, Origin, Project, TrackKind, BAR_TICKS};
use rdaw_engine::{compile, Engine, LiveParam, SynthField};

const SR: u32 = 48_000;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

/// One synth-basic track holding a two-bar sustained A4 at 120 BPM.
fn sustained_synth_project() -> (Project, String) {
    let mut core = Core::new_empty();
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
    let len = 2 * BAR_TICKS;
    let r = core
        .dispatch(
            Command::CreatePattern {
                track: track.clone(),
                name: None,
                length_ticks: Some(len),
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
                key: 69,
                start: 0,
                len,
                vel: Some(0.8),
                detune: None,
            }],
        },
        user(),
    )
    .expect("add_notes");
    core.dispatch(
        Command::AddPatternClip {
            track: track.clone(),
            slot: Some(slot),
            pattern: None,
            start: 0,
            len: Some(len),
        },
        user(),
    )
    .expect("add_pattern_clip");
    (core.project(), track)
}

fn block(engine: &mut Engine, frames: usize) -> Vec<f32> {
    let mut out = vec![0.0; frames * 2];
    engine.process(&mut out);
    out
}

fn rms(stereo: &[f32]) -> f64 {
    (stereo
        .iter()
        .map(|x| f64::from(*x) * f64::from(*x))
        .sum::<f64>()
        / stereo.len() as f64)
        .sqrt()
}

fn db_ratio(before: f64, after: f64) -> f64 {
    20.0 * (before.max(1e-12) / after.max(1e-12)).log10()
}

#[test]
fn live_strip_volume_moves_the_sounding_graph_without_recompile() {
    let (project, track) = sustained_synth_project();
    let track_index = project
        .tracks
        .iter()
        .position(|t| t.id == track)
        .expect("track index") as u32;
    let ep = compile(&project, SR);
    let mut engine = Engine::new(SR);
    engine.set_project(Arc::new(ep));
    engine.play();

    // Warm past the attack, then measure a steady sustain block.
    for _ in 0..4 {
        block(&mut engine, 2048);
    }
    let before = rms(&block(&mut engine, 4096));
    assert!(before > 1e-4, "the sustained synth is sounding");

    engine.apply_live_param(LiveParam::StripVolume {
        bus: track_index,
        value: -24.0,
    });
    // The first block is the intended click-free ramp; the next one is
    // the settled preview value.
    let _ = block(&mut engine, 4096);
    let after = rms(&block(&mut engine, 4096));
    let drop_db = db_ratio(before, after);
    assert!(
        (18.0..=30.0).contains(&drop_db),
        "−24 dB live preview dropped by {drop_db:.1} dB (before {before}, after {after})"
    );
}

#[test]
fn live_synth_param_moves_new_and_sounding_voices_without_recompile() {
    let (project, track) = sustained_synth_project();
    let track_index = project
        .tracks
        .iter()
        .position(|t| t.id == track)
        .expect("track index");
    assert!(matches!(
        project.tracks[track_index].kind,
        TrackKind::Instrument {
            instrument: Instrument::Synth { .. }
        }
    ));
    let ep = compile(&project, SR);
    assert_eq!(ep.synth_track_patches[track_index], Some(0));
    let mut engine = Engine::new(SR);
    engine.set_project(Arc::new(ep));
    engine.play();

    for _ in 0..4 {
        block(&mut engine, 2048);
    }
    let before = rms(&block(&mut engine, 4096));
    assert!(before > 1e-4, "the sustained synth is sounding");

    engine.apply_live_param(LiveParam::SynthParam {
        patch: 0,
        field: SynthField::CutoffHz,
        value: 40.0,
    });
    let _ = block(&mut engine, 4096);
    let after = rms(&block(&mut engine, 4096));
    let drop_db = db_ratio(before, after);
    assert!(
        drop_db > 6.0,
        "closing the live cutoff lost {drop_db:.1} dB (before {before}, after {after})"
    );
}
