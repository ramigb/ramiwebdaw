//! M9-4b (C-189): per-strip peak meters — while playing, the engine
//! publishes each mixer bus's post-fader L/R peak lock-free, and
//! `take_meters` drains "peak since last read" in `Mixer::buses` order
//! (docs/milestones.md:146). Rendered through the real strip graph like
//! `tests/mixer_graph.rs`.

use std::sync::Arc;

use rdaw_core::{Command, Core, NewNote, Origin, Project};
use rdaw_engine::{compile, Engine};

const SR: u32 = 48_000;
/// One render block — covers the kick on frame 0 and spans the
/// `MIX_CHUNK_FRAMES` sub-chunk boundary (4 096 + 2 048), so both
/// sub-chunks exercise `meters.report`.
const BLOCK: usize = 6_144;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

/// A seeded project (default "Drums" kit track, "Reverb" + "Delay"
/// returns, master limiter strip) with quarter-note kicks on key 36,
/// plus a second, empty instrument track — its bus must stay silent.
/// Bus order: kick track, empty track, Reverb, Delay, master.
fn kick_project() -> (Project, String) {
    let mut core = Core::new();
    core.dispatch(Command::SetTempo { bpm: 120.0 }, user())
        .expect("set_tempo");
    let project = core.project();
    let pattern = project
        .patterns
        .keys()
        .next()
        .expect("seeded pattern")
        .clone();
    core.dispatch(
        Command::AddNotes {
            pattern,
            notes: [0, 960, 1920, 2880]
                .into_iter()
                .map(|start| NewNote {
                    key: 36,
                    start,
                    len: 240,
                    vel: None,
                    detune: None,
                })
                .collect(),
        },
        user(),
    )
    .expect("add_notes");
    let empty_track = core
        .dispatch(
            Command::AddTrack {
                kind: "instrument".to_string(),
                instrument_preset: Some("synth_basic".to_string()),
                name: None,
                index: None,
            },
            user(),
        )
        .expect("add_track")
        .value["track_id"]
        .as_str()
        .expect("track_id")
        .to_string();
    let project = core.project();
    assert_eq!(
        project.returns.len(),
        2,
        "fresh project should seed 2 returns"
    );
    (project, empty_track)
}

/// `-40 dBFS` in linear — the "meter moved" bar.
const MOVED: f32 = 0.01;

#[test]
fn meters_move_for_playing_kick() {
    let (project, empty_track) = kick_project();
    let ep = compile(&project, SR);
    let n_buses = ep.mixer.buses.len();
    assert_eq!(n_buses, 5, "2 tracks + 2 returns + master");

    let mut engine = Engine::new(SR);
    engine.set_project(Arc::new(ep));
    engine.play();
    let mut buf = vec![0.0f32; BLOCK * 2];
    engine.process(&mut buf);

    let mut peaks = Vec::new();
    engine.take_meters(n_buses, &mut peaks);
    assert_eq!(peaks.len(), n_buses);
    // Track buses come first, in project order: kick, then empty.
    assert!(
        peaks[0].0 > MOVED && peaks[0].1 > MOVED,
        "kick track's bus should peak above -40 dBFS: {:?}",
        peaks[0]
    );
    assert_eq!(
        peaks[1],
        (0.0, 0.0),
        "empty track {empty_track} must stay silent"
    );
    // No sends are wired: both returns stay silent.
    assert_eq!(peaks[2], (0.0, 0.0), "Reverb return should be silent");
    assert_eq!(peaks[3], (0.0, 0.0), "Delay return should be silent");
    // Master is the last bus.
    assert!(
        peaks[4].0 > MOVED && peaks[4].1 > MOVED,
        "master should peak above -40 dBFS: {:?}",
        peaks[4]
    );
}

#[test]
fn meters_reset_after_read() {
    let (project, _) = kick_project();
    let ep = compile(&project, SR);
    let n_buses = ep.mixer.buses.len();

    let mut engine = Engine::new(SR);
    engine.set_project(Arc::new(ep));
    engine.play();
    let mut buf = vec![0.0f32; BLOCK * 2];
    engine.process(&mut buf);

    // First read: the kick moved the meters.
    let mut peaks = Vec::new();
    engine.take_meters(n_buses, &mut peaks);
    assert!(
        peaks.iter().any(|&(l, r)| l > 0.0 || r > 0.0),
        "first take should show the kick"
    );

    // Stop kills every voice; the next block is silence and the tap
    // was drained — a second read reports 0.0 linear on every bus.
    engine.stop();
    engine.process(&mut buf);
    engine.take_meters(n_buses, &mut peaks);
    assert_eq!(
        peaks,
        vec![(0.0, 0.0); n_buses],
        "silence after a take must read 0.0 on every strip"
    );
}
