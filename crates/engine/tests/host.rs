//! C-37 host tests: the lock-free control channel, off-thread freeing
//! of retired projects, and the wall-clock `NullOutput`
//! (docs/milestones.md:46-55).

use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use rdaw_core::{Command, Core, Origin, Project};
use rdaw_engine::{channel, compile, NullOutput};

const SR: u32 = 48_000;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

/// A minimal project at `bpm` — no tracks; the playhead still advances
/// because the engine schedules from the tempo map, not from events.
fn project_at(bpm: f64) -> Project {
    let mut core = Core::new();
    core.dispatch(Command::SetTempo { bpm }, user())
        .expect("set_tempo");
    core.project()
}

#[test]
fn retired_projects_are_freed_off_thread() {
    let (handle, mut renderer) = channel(SR);
    let mut out = vec![0.0f32; 256 * 2];

    let p1 = Arc::new(compile(&project_at(120.0), SR));
    handle.set_project(Arc::clone(&p1)).expect("set_project");
    renderer.render(&mut out, 2);
    // test's clone + the engine's clone.
    assert_eq!(Arc::strong_count(&p1), 2);

    let p2 = Arc::new(compile(&project_at(60.0), SR));
    handle.set_project(p2).expect("set_project");
    renderer.render(&mut out, 2);
    // p1 was retired into the return ring during render — not dropped
    // on the audio path, so the count holds.
    assert_eq!(Arc::strong_count(&p1), 2);

    // The retired project plus the mixer scratch, FX state and live
    // strip-graph copy it displaced — all four go home through the
    // same ring (C-178/C-179/C-182).
    assert_eq!(
        handle.collect_garbage(),
        4,
        "retired project + scratch + fx states + live graph"
    );
    assert_eq!(Arc::strong_count(&p1), 1, "only the test's clone is left");
}

#[test]
fn null_output_moves_playhead() {
    let (handle, renderer) = channel(SR);
    let out = NullOutput::start(renderer, 256);
    handle
        .set_project(Arc::new(compile(&project_at(120.0), SR)))
        .expect("set_project");
    handle.play().expect("play");
    sleep(Duration::from_millis(300));
    // 300 ms at 120 BPM / 48 kHz is 576 ticks; wall-clock pacing gets a
    // wide window (the block is ~5.3 ms).
    let ticks = handle.playhead_ticks();
    assert!(
        (150..=2000).contains(&ticks),
        "playhead {ticks} after 300 ms of null output"
    );
    handle.stop().expect("stop");
    // is_playing reads what the renderer publishes — allow one block.
    sleep(Duration::from_millis(50));
    assert!(!handle.is_playing());
    let _renderer = out.close();
}

#[test]
fn set_project_keeps_playhead_tick_across_tempo_change() {
    let (handle, mut renderer) = channel(SR);
    let mut out = vec![0.0f32; 256 * 2];

    handle
        .set_project(Arc::new(compile(&project_at(120.0), SR)))
        .expect("set_project");
    handle.set_playhead(1920).expect("set_playhead");
    renderer.render(&mut out, 2);
    assert_eq!(handle.playhead_ticks(), 1920);

    // 120 → 60 BPM doubles samples_per_tick; the tick must survive.
    handle
        .set_project(Arc::new(compile(&project_at(60.0), SR)))
        .expect("set_project");
    renderer.render(&mut out, 2);
    assert_eq!(
        handle.playhead_ticks(),
        1920,
        "the playhead tick must survive a tempo change"
    );
}
