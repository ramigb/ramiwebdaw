//! C-156: live `InputSource::Ring` draining + input monitoring
//! (docs/milestones.md:123-129 — the M7 Windows check records from the
//! real mic).
//!
//! A live ring is drained every rendered chunk — recording or not —
//! so a take never starts with audio that piled up while idle; and an
//! audio track with `arm && monitor` in the document passes that same
//! chunk's input through its channel into the output (mono into both
//! sides, under the same mute/solo rules as its clips). All offline:
//! no device is touched.

use std::sync::Arc;
use std::time::Duration;

use rdaw_core::{Command, Core, Origin, Project};
use rdaw_engine::{channel, compile, AudioRenderer, InputSource};

const SR: u32 = 48_000;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

/// A project with one audio track carrying the given arm/monitor/mute
/// document state — compiled, those flags decide the monitor route.
fn audio_project(arm: bool, monitor: bool, mute: bool) -> Project {
    let mut core = Core::new();
    let track = core
        .dispatch(
            Command::AddTrack {
                kind: "audio".to_string(),
                instrument_preset: None,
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
    if arm {
        core.dispatch(
            Command::SetTrackArm {
                track: track.clone(),
                arm: true,
            },
            user(),
        )
        .expect("set_track_arm");
    }
    if monitor {
        core.dispatch(
            Command::SetTrackMonitor {
                track: track.clone(),
                monitor: true,
            },
            user(),
        )
        .expect("set_track_monitor");
    }
    if mute {
        core.dispatch(
            Command::SetTrackMute {
                track: track.clone(),
                mute: true,
            },
            user(),
        )
        .expect("set_track_mute");
    }
    core.project()
}

/// Render `frames` output frames in ≤ 512-frame blocks; returns the
/// interleaved stereo output.
fn render_frames(renderer: &mut AudioRenderer, frames: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; frames * 2];
    let mut done = 0;
    while done < frames {
        let n = (frames - done).min(512);
        renderer.render(&mut out[done * 2..(done + n) * 2], 2);
        done += n;
    }
    out
}

/// The WAV the writer thread produced: `(rate, mono f32 samples)`.
fn read_wav(path: &std::path::Path) -> (u32, Vec<f32>) {
    let mut reader = hound::WavReader::open(path).expect("open take");
    let spec = reader.spec();
    assert_eq!(spec.channels, 1, "takes are mono");
    let samples = reader
        .samples::<f32>()
        .collect::<Result<Vec<_>, _>>()
        .expect("read take samples");
    (spec.sample_rate, samples)
}

/// A live ring is drained every chunk even while idle: audio pushed
/// before a take is heard by nothing — the recording starts on what
/// the input produced after the idle renders.
#[test]
fn live_ring_drained_while_idle() {
    let (handle, mut renderer) = channel(SR);
    let (mut tx, rx) = rtrb::RingBuffer::<f32>::new(1 << 16);
    handle.set_input(InputSource::Ring(rx)).expect("set_input");

    // A second of "mic" audio arrives while nothing is recording —
    // stale input a take must never see.
    for _ in 0..SR as usize {
        tx.push(0.9).expect("push stale");
    }
    let _ = render_frames(&mut renderer, SR as usize);

    // Now the fresh input, then a take.
    for _ in 0..2_000 {
        tx.push(0.25).expect("push fresh");
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let wav = dir.path().join("take.wav");
    let rec = handle.start_recording(&wav, 0).expect("start_recording");
    let _ = render_frames(&mut renderer, 4_800);
    handle.request_recording_stop().expect("request stop");
    let _ = render_frames(&mut renderer, 512);
    let report = handle
        .finish_recording(rec, Duration::from_secs(2))
        .expect("finish");

    assert_eq!(report.frames, 4_800);
    let (_, samples) = read_wav(&wav);
    assert!(
        samples[..2_000].iter().all(|&s| s == 0.25),
        "the take starts with the fresh input"
    );
    assert!(
        samples.iter().all(|&s| s != 0.9),
        "the idle backlog was drained, not recorded"
    );
    assert!(
        samples[2_000..].iter().all(|&s| s == 0.0),
        "then silence — nothing stale"
    );
}

/// An armed+monitored audio track passes the live ring input through
/// its channel — the mono input on both sides — even while stopped.
#[test]
fn monitor_passes_input_on_armed_monitored_track() {
    let (handle, mut renderer) = channel(SR);
    handle
        .set_project(Arc::new(compile(&audio_project(true, true, false), SR)))
        .expect("set_project");
    let (mut tx, rx) = rtrb::RingBuffer::<f32>::new(1 << 16);
    handle.set_input(InputSource::Ring(rx)).expect("set_input");
    // Drain SetProject + SetInput.
    let _ = render_frames(&mut renderer, 512);

    for _ in 0..4_800 {
        tx.push(0.5).expect("push");
    }
    let out = render_frames(&mut renderer, 4_800);
    let rms = (out.iter().map(|s| s * s).sum::<f32>() / out.len() as f32).sqrt();
    assert!(
        (rms - 0.5).abs() < 0.01,
        "monitored input at full level, rms {rms}"
    );
    for pair in out.chunks_exact(2) {
        assert!(
            (pair[0] - pair[1]).abs() < 1e-6,
            "mono input lands equally on both channels"
        );
    }
}

/// Monitoring needs BOTH document flags: an armed-but-not-monitored
/// track and a monitored-but-not-armed track each stay silent.
#[test]
fn no_monitor_when_not_armed_or_not_monitored() {
    for (arm, monitor) in [(true, false), (false, true)] {
        let (handle, mut renderer) = channel(SR);
        handle
            .set_project(Arc::new(compile(&audio_project(arm, monitor, false), SR)))
            .expect("set_project");
        let (mut tx, rx) = rtrb::RingBuffer::<f32>::new(1 << 16);
        handle.set_input(InputSource::Ring(rx)).expect("set_input");
        let _ = render_frames(&mut renderer, 512);
        for _ in 0..2_400 {
            tx.push(0.5).expect("push");
        }
        let out = render_frames(&mut renderer, 2_400);
        assert!(
            out.iter().all(|&s| s == 0.0),
            "arm={arm} monitor={monitor} must stay silent"
        );
    }
}

/// A muted track monitors nothing — the same compile-time filter that
/// silences its clips silences the input pass-through.
#[test]
fn monitor_respects_track_mute() {
    let (handle, mut renderer) = channel(SR);
    handle
        .set_project(Arc::new(compile(&audio_project(true, true, true), SR)))
        .expect("set_project");
    let (mut tx, rx) = rtrb::RingBuffer::<f32>::new(1 << 16);
    handle.set_input(InputSource::Ring(rx)).expect("set_input");
    let _ = render_frames(&mut renderer, 512);
    for _ in 0..2_400 {
        tx.push(0.5).expect("push");
    }
    let out = render_frames(&mut renderer, 2_400);
    assert!(
        out.iter().all(|&s| s == 0.0),
        "a muted armed+monitored track must stay silent"
    );
}
