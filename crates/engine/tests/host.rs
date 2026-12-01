//! C-37 host tests: the lock-free control channel, off-thread freeing
//! of retired projects, and the wall-clock `NullOutput`
//! (docs/milestones.md:46-55).

use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use rdaw_core::{Command, Core, Origin, Project, BAR_TICKS};
use rdaw_engine::{
    channel, compile, EngineProject, Event, FadeCurve, Mixer, NullOutput, DIRECT_BUS,
};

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

/// A minimal project holding one audio-clip event (frame 0, gated at
/// the buffer end, chaseable) that plays `buf` — the hand-built
/// counterpart of a compiled `add_audio_clip`.
fn clip_project(buf: Arc<[f32]>) -> EngineProject {
    let len = buf.len() as u64;
    EngineProject {
        tempo_bpm: 120.0,
        sample_rate: SR,
        samples_per_tick: 25.0,
        events: Vec::new(),
        synth_events: Vec::new(),
        resynth_events: Vec::new(),
        resynth_patches: Vec::new(),
        plugin_events: Vec::new(),
        plugin_instruments: Vec::new(),
        audio_events: vec![Event {
            tick: 0,
            frame: 0,
            sample: 0,
            gain: 1.0,
            pan_l: 1.0,
            pan_r: 1.0,
            rate: 1.0,
            start: 0,
            end: len as u32,
            attack: 0,
            decay: 0,
            sustain: 1.0,
            release: 0,
            choke: 0,
            group_scope: 0,
            off_frame: Some(len),
            chase: true,
            fade_in: 0,
            fade_out: 0,
            fade_curve: FadeCurve::Linear,
            bus: DIRECT_BUS,
        }],
        synth_patches: Vec::new(),
        samples: vec![buf],
        loop_region: None,
        metronome_enabled: false,
        metronome_click: 0,
        metronome_accent_click: 0,
        monitors: Vec::new(),
        mixer: Mixer::default(),
        synth_track_patches: Vec::new(),
    }
}

/// C-121: once the decode cache can evict on project swaps, a voice
/// slot may hold the last `Arc` of a buffer the sounding project no
/// longer references — re-triggering the slot must park that `Arc`
/// for the return ring so `collect_garbage` frees it on the control
/// thread, never mid-`process`.
#[test]
fn displaced_voice_buffer_retires_off_audio_thread() {
    let (handle, mut renderer) = channel(SR);
    let mut out = vec![0.0f32; 256 * 2];

    // clip_a's refs: the test's, the project's `samples` entry and —
    // after the first rendered block — the clip voice's.
    let clip_a: Arc<[f32]> = Arc::from(vec![0.5f32; 4_800].into_boxed_slice());
    handle
        .set_project(Arc::new(clip_project(Arc::clone(&clip_a))))
        .expect("set_project");
    handle.play().expect("play");
    renderer.render(&mut out, 2);
    assert_eq!(
        Arc::strong_count(&clip_a),
        3,
        "test + project samples + sounding voice"
    );

    // Swap in a project that does not reference clip_a — exactly what
    // the dispatcher's cache eviction now does to unused buffers.
    let clip_b: Arc<[f32]> = Arc::from(vec![0.25f32; 4_800].into_boxed_slice());
    handle
        .set_project(Arc::new(clip_project(Arc::clone(&clip_b))))
        .expect("swap");
    renderer.render(&mut out, 2);
    handle.collect_garbage();
    assert_eq!(
        Arc::strong_count(&clip_a),
        2,
        "the retired project freed its ref; only the voice's remains"
    );

    // Re-trigger the slot: the seek kills voices (the voice keeps its
    // Arc while inactive), then the re-scheduled clip event
    // overwrites the slot — the displaced Arc must go home through
    // the retire ring, not drop inside `process`.
    handle.set_playhead(0).expect("seek");
    renderer.render(&mut out, 2);
    assert_eq!(
        Arc::strong_count(&clip_a),
        2,
        "the displaced buffer is parked for the ring, still held"
    );
    assert!(
        handle.collect_garbage() >= 1,
        "the displaced buffer came back through the retire ring"
    );
    assert_eq!(
        Arc::strong_count(&clip_a),
        1,
        "freed on the control thread — only the test's ref is left"
    );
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

/// C-140: `EngineHandle::pending_switch_ticks` — the landing tick of a
/// pending quantized swap the audio thread publishes once per rendered
/// block (`None` = no switch queued): `None` until a block drains the
/// send, the next bar's tick while queued, `None` again once the swap
/// lands or is cancelled.
#[test]
fn pending_switch_tick_is_published_and_clears() {
    let (handle, mut renderer) = channel(SR);
    let mut out = vec![0.0f32; 256 * 2];
    let project = || Arc::new(compile(&project_at(120.0), SR));

    handle.set_project(project()).expect("set_project");
    handle.play().expect("play");
    renderer.render(&mut out, 2);
    assert_eq!(handle.pending_switch_ticks(), None);

    // Mid-bar at 120 BPM (one bar = 96 000 frames): a bar-quantized
    // swap targets the next bar line — tick 3 840.
    handle
        .set_project_quantized(project(), BAR_TICKS)
        .expect("set_project_quantized");
    // The send sits on the control ring: nothing is published until a
    // rendered block drains it.
    assert_eq!(handle.pending_switch_ticks(), None);
    renderer.render(&mut out, 2);
    assert_eq!(handle.pending_switch_ticks(), Some(3840));

    // Render across the boundary: the swap lands mid-block and the
    // publish at the block's end already reads cleared.
    let mut big = vec![0.0f32; 200_000];
    renderer.render(&mut big, 2);
    assert_eq!(
        handle.pending_switch_ticks(),
        None,
        "cleared once the swap landed"
    );

    // A cancelled switch clears the same way: `stop` flushes the
    // pending swap at once on the next block.
    handle.play().expect("play");
    renderer.render(&mut out, 2);
    handle
        .set_project_quantized(project(), BAR_TICKS)
        .expect("set_project_quantized");
    handle.stop().expect("stop");
    renderer.render(&mut out, 2);
    assert_eq!(
        handle.pending_switch_ticks(),
        None,
        "cleared once the swap was cancelled"
    );
}
