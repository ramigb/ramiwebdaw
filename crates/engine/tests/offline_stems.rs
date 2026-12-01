//! Single-pass offline stem tap tests: verifies bit-identical master output
//! against `render_offline` and exact additive decomposition of tracks + returns
//! into `pre_master_fx`.

use rdaw_core::{Command, Core, Origin, BAR_TICKS};
use rdaw_engine::{compile, render_offline, render_offline_stems};

const SR: u32 = 48_000;

#[test]
fn offline_stems_match_master_and_sum_to_pre_master() {
    let mut core = Core::new();
    let origin = Origin::User("test".into());
    core.dispatch(Command::SetTempo { bpm: 120.0 }, origin.clone())
        .unwrap();

    // Default project already has a Drums track with a 1-bar pattern + clip.
    let project = core.project();
    let drums_pat = project.patterns.keys().next().unwrap().clone();
    // Kick on 1 & 3, snare on 2 & 4.
    for &(key, step) in &[(36u64, 0u64), (38, 4), (36, 8), (38, 12)] {
        core.dispatch(
            Command::ToggleStep {
                pattern: drums_pat.clone(),
                key,
                step,
                vel: Some(0.9),
                detune: None,
            },
            origin.clone(),
        )
        .unwrap();
    }

    // Add a synth bass track so we have 2 active tracks + return buses.
    let bass = core
        .dispatch(
            Command::AddTrack {
                kind: "instrument".into(),
                instrument_preset: Some("808".into()),
                name: Some("Bass".into()),
                index: None,
            },
            origin.clone(),
        )
        .unwrap();
    let bass_track = bass.value["track_id"].as_str().unwrap().to_owned();
    let bass_pat = core
        .dispatch(
            Command::CreatePattern {
                track: bass_track.clone(),
                name: Some("Bass".into()),
                length_ticks: Some(BAR_TICKS),
            },
            origin.clone(),
        )
        .unwrap();
    let bass_pat_id = bass_pat.value["pattern_id"].as_str().unwrap().to_owned();
    let bass_slot_id = bass_pat.value["slot_id"].as_str().unwrap().to_owned();
    core.dispatch(
        Command::AddNotes {
            pattern: bass_pat_id,
            notes: vec![rdaw_core::NewNote {
                key: 36,
                start: 0,
                len: 960,
                vel: Some(0.8),
                detune: None,
            }],
        },
        origin.clone(),
    )
    .unwrap();
    core.dispatch(
        Command::AddPatternClip {
            track: bass_track.clone(),
            slot: Some(bass_slot_id),
            pattern: None,
            start: 0,
            len: Some(BAR_TICKS),
        },
        origin.clone(),
    )
    .unwrap();

    // Send drums to the first return (reverb) so returns are non-silent too.
    let project = core.project();
    let drums_id = project.tracks[0].id.clone();
    if let Some(ret) = project.returns.first() {
        core.dispatch(
            Command::SetSend {
                track: drums_id,
                return_id: ret.id.clone(),
                level_db: Some(-6.0),
            },
            origin,
        )
        .unwrap();
    }

    let project = core.project();
    let ep = compile(&project, SR);
    let frames = ep.tick_to_frame(BAR_TICKS) as usize;

    let plain = render_offline(&ep, SR, frames, 512);
    let stems = render_offline_stems(&ep, SR, 0, frames, 512, &|_| true, true);

    assert_eq!(stems.master, plain, "stems master must be bit-identical");
    assert_eq!(stems.tracks.len(), project.tracks.len());
    assert_eq!(stems.returns.len(), project.returns.len());

    // Every track and return should sum back to pre_master_fx (master fader is 0 dB).
    let mut max_err = 0.0f32;
    let mut drums_energy = 0.0f64;
    let mut bass_energy = 0.0f64;
    for i in 0..frames * 2 {
        let mut sum = 0.0f32;
        for t in &stems.tracks {
            sum += t[i];
        }
        for r in &stems.returns {
            sum += r[i];
        }
        max_err = max_err.max((sum - stems.pre_master_fx[i]).abs());
        drums_energy += f64::from(stems.tracks[0][i]).powi(2);
        bass_energy += f64::from(stems.tracks[1][i]).powi(2);
    }
    assert!(
        max_err < 1e-5,
        "sum of tracks + returns must equal pre_master_fx (max_err={max_err})"
    );
    assert!(drums_energy > 1.0, "drums stem should be audible");
    assert!(bass_energy > 1.0, "bass stem should be audible");

    // Tapping one bus gives that bus bit-identical and leaves the rest empty.
    let one = render_offline_stems(&ep, SR, 0, frames, 512, &|b| b == 1, false);
    assert_eq!(one.master, plain);
    assert_eq!(one.tracks[1], stems.tracks[1]);
    assert!(one.tracks[0].is_empty() && one.pre_master_fx.is_empty());
    assert!(one.returns.iter().all(Vec::is_empty));
}
