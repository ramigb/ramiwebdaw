//! C-296: preset gain staging — at default levels each stock preset's
//! typical part alone renders ≈ −18 LUFS with peak ≤ −6 dBFS, so a
//! drums+808+synth project lands near −14 LUFS without the master
//! limiter (−0.3 dBFS ceiling) working. Levels come from the preset
//! data only: synth `gain_db` overrides and the kit WAVs' own staged
//! peaks (`assets/kit/generate` STAGE_DB) — never the engine DSP.

use rdaw_core::{Command, Core, NewNote, Origin};
use rdaw_headless::dispatch::{Dispatcher, OriginKind};
use serde_json::{json, Value};

fn dispatch(core: &mut Core, cmd: Command) -> Value {
    core.dispatch(cmd, Origin::User("test-user".to_string()))
        .expect("command")
        .value
}

fn note(key: u64, start: u64, len: u64) -> NewNote {
    NewNote {
        key,
        start,
        len,
        vel: None,
        detune: None,
    }
}

/// One instrument track carrying a two-bar clip of `notes` (a one-bar
/// pattern looped twice — 2 bars at the default 90 BPM, 7680 ticks).
/// `preset` is `add_track`'s `instrument_preset` (`None` = starter
/// kit). Returns the track id.
fn part_track(core: &mut Core, preset: Option<&str>, notes: Vec<NewNote>) -> String {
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
        .expect("track_id")
        .to_string();
    let r = dispatch(
        core,
        Command::CreatePattern {
            track: track.clone(),
            name: None,
            length_ticks: None,
        },
    );
    let pattern = r["pattern_id"].as_str().expect("pattern_id").to_string();
    let slot = r["slot_id"].as_str().expect("slot_id").to_string();
    dispatch(core, Command::AddNotes { pattern, notes });
    dispatch(
        core,
        Command::AddPatternClip {
            track: track.clone(),
            slot: Some(slot),
            pattern: None,
            start: 0,
            len: Some(7680),
        },
    );
    track
}

/// The three "typical parts": a starter-kit beat (kick every beat,
/// snare on 2+4, closed hat every 8th), an 808 holding one root note
/// per bar and a synth_basic minor chord held one bar per bar — each
/// on its own track at default track volume.
fn three_part_dispatcher() -> (Dispatcher, [String; 3]) {
    let mut core = Core::new_empty();
    let drums = part_track(
        &mut core,
        None,
        vec![
            // Kick on every beat.
            note(36, 0, 240),
            note(36, 960, 240),
            note(36, 1920, 240),
            note(36, 2880, 240),
            // Snare on beats 2 and 4.
            note(38, 960, 240),
            note(38, 2880, 240),
            // Closed hat on every 8th.
            note(42, 0, 240),
            note(42, 480, 240),
            note(42, 960, 240),
            note(42, 1440, 240),
            note(42, 1920, 240),
            note(42, 2400, 240),
            note(42, 2880, 240),
            note(42, 3360, 240),
        ],
    );
    let bass808 = part_track(&mut core, Some("808"), vec![note(36, 0, 3840)]);
    let synth = part_track(
        &mut core,
        Some("synth_basic"),
        vec![note(60, 0, 3840), note(63, 0, 3840), note(67, 0, 3840)],
    );
    (
        Dispatcher::new(core, None, OriginKind::Agent),
        [drums, bass808, synth],
    )
}

#[test]
fn preset_parts_are_gain_staged() {
    let (mut d, tracks) = three_part_dispatcher();
    let v = d
        .call(
            "render_and_analyze",
            json!({"features": ["lufs", "peak_db"], "per_track": true}),
        )
        .expect("render_and_analyze")
        .value;

    let pt = v["per_track"].as_array().expect("per_track array");
    assert_eq!(pt.len(), 3, "one row per track: {pt:?}");
    let mut by_track = std::collections::HashMap::new();
    for row in pt {
        by_track.insert(row["track"].as_str().unwrap().to_string(), row);
    }
    let mut levels = Vec::new();
    for (id, label, lufs_lo, lufs_hi) in [
        // The drum part peaks ≈ −6 dBFS; its LUFS is whatever the
        // kick's crest factor leaves under that cap (−24..=−15).
        (&tracks[0], "drums", -24.0, -15.0),
        (&tracks[1], "808", -21.0, -15.0),
        (&tracks[2], "synth", -21.0, -15.0),
    ] {
        let row = by_track[id.as_str()];
        let lufs = row["lufs"].as_f64().expect("track lufs");
        let peak = row["peak_db"].as_f64().expect("track peak_db");
        eprintln!("{label}: lufs={lufs:.2} peak_db={peak:.2}");
        levels.push((label, lufs, peak, lufs_lo, lufs_hi));
    }
    let mix_lufs = v["lufs"].as_f64().expect("mix lufs");
    let mix_peak = v["peak_db"].as_f64().expect("mix peak_db");
    eprintln!("mix: lufs={mix_lufs:.2} peak_db={mix_peak:.2}");

    for (label, lufs, peak, lo, hi) in levels {
        assert!(
            (lo..=hi).contains(&lufs),
            "{label} alone should read ≈ −18 LUFS ({lo}..={hi}), got {lufs}"
        );
        assert!(
            peak <= -6.0,
            "{label} alone must peak ≤ −6 dBFS, got {peak}"
        );
    }
    assert!(
        (-17.0..=-11.0).contains(&mix_lufs),
        "the three parts together should land near −14 LUFS (−17..=−11), got {mix_lufs}"
    );
    assert!(
        mix_peak <= -0.5,
        "the mix must stay under the −0.3 dBFS limiter ceiling, got peak {mix_peak}"
    );
}
