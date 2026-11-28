//! Dice moves are audible: rendering the beat before and after each
//! named move gives clearly different audio (Rami: "too timid"). Lives
//! here because rdaw-engine depends on rdaw-core (see history_render.rs).

use rdaw_core::{dice::DiceMove, Command, Core, NewNote, Origin};
use rdaw_engine::{compile, render_offline};
use serde_json::Value;

const SR: u32 = 48_000;
const FRAMES: usize = 3 * SR as usize;
const BLOCK: usize = 512;

fn dispatch(core: &mut Core, cmd: Command) -> Value {
    core.dispatch(cmd, Origin::User("t".to_string()))
        .expect("command")
        .value
}

fn note(key: u64, start: u64, len: u64) -> NewNote {
    NewNote {
        key,
        start,
        len,
        vel: Some(0.8),
        detune: None,
    }
}

/// A track with one bar of notes placed at bar 1; returns the slot.
fn track_with(core: &mut Core, preset: Option<&str>, notes: Vec<NewNote>) -> String {
    let track = dispatch(
        core,
        Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: preset.map(str::to_string),
            name: None,
            index: None,
        },
    )["track_id"]
        .as_str()
        .unwrap()
        .to_string();
    let r = dispatch(
        core,
        Command::CreatePattern {
            track: track.clone(),
            name: None,
            length_ticks: None,
        },
    );
    let pattern = r["pattern_id"].as_str().unwrap().to_string();
    let slot = r["slot_id"].as_str().unwrap().to_string();
    dispatch(core, Command::AddNotes { pattern, notes });
    dispatch(
        core,
        Command::AddPatternClip {
            track,
            slot: Some(slot.clone()),
            pattern: None,
            start: 0,
            len: None,
        },
    );
    slot
}

fn energy(x: &[f32]) -> f64 {
    x.iter().map(|s| f64::from(*s).powi(2)).sum()
}

/// Energy of (after − before) relative to the original's energy.
fn change(core: &Core, before: &[f32]) -> f64 {
    let after = render_offline(&compile(&core.project(), SR), SR, FRAMES, BLOCK);
    let diff: Vec<f32> = before.iter().zip(&after).map(|(a, b)| a - b).collect();
    energy(&diff) / energy(before).max(1e-9)
}

fn roll(core: &mut Core, slot: &str, mv: DiceMove) {
    dispatch(
        core,
        Command::Dice {
            slot: slot.to_string(),
            clip: None,
            strength: 0.5,
            seed: Some(11),
            focus: None,
            use_taste: None,
            variation: Some(mv.as_str().to_string()),
        },
    );
}

fn flip_back(core: &mut Core, slot: &str) {
    dispatch(
        core,
        Command::SetActiveAlternative {
            slot: Some(slot.to_string()),
            clip: None,
            index: 0,
            quantize: Some("now".to_string()),
        },
    );
}

#[test]
fn every_drum_move_changes_the_render() {
    let mut core = Core::new_empty();
    dispatch(&mut core, Command::SetTempo { bpm: 120.0 });
    let mut notes = Vec::new();
    for s in [0, 8] {
        notes.push(note(36, s * 240, 240));
    }
    for s in [4, 12] {
        notes.push(note(38, s * 240, 240));
    }
    for s in (0..16).step_by(2) {
        notes.push(note(42, s * 240, 240));
    }
    let slot = track_with(&mut core, None, notes);
    let before = render_offline(&compile(&core.project(), SR), SR, FRAMES, BLOCK);
    assert!(energy(&before) > 1.0, "the beat makes sound");
    for &mv in DiceMove::DRUMS {
        roll(&mut core, &slot, mv);
        let c = change(&core, &before);
        eprintln!("{mv:?}: {c:.3}");
        assert!(c > 0.05, "{mv:?} is audible: change {c:.4}");
        flip_back(&mut core, &slot);
    }
}

#[test]
fn every_melodic_move_changes_the_render() {
    let mut core = Core::new_empty();
    dispatch(&mut core, Command::SetTempo { bpm: 120.0 });
    let line = [60u64, 63, 67, 65, 63, 62, 60, 58];
    let notes = line
        .iter()
        .enumerate()
        .map(|(i, &k)| note(k, i as u64 * 480, 480))
        .collect();
    let slot = track_with(&mut core, Some("synth_basic"), notes);
    let before = render_offline(&compile(&core.project(), SR), SR, FRAMES, BLOCK);
    assert!(energy(&before) > 1.0, "the line makes sound");
    for &mv in DiceMove::MELODIC {
        roll(&mut core, &slot, mv);
        let c = change(&core, &before);
        eprintln!("{mv:?}: {c:.3}");
        assert!(c > 0.05, "{mv:?} is audible: change {c:.4}");
        flip_back(&mut core, &slot);
    }
}
