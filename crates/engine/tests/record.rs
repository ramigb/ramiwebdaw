//! C-154: the engine recorder — a fake input source → recording ring →
//! writer thread → WAV, driven through the real `channel` control path
//! (docs/milestones.md:127).
//!
//! `request_recording_stop`/`finish_recording` are split so these tests
//! can drain the stop by hand and stay single-threaded: the combined
//! `stop_recording` blocks on the audio thread's ack.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use rdaw_core::{Command, Core, Origin, Project};
use rdaw_engine::{channel, compile, AudioRenderer, InputSource, LoopbackLine, Preview};

const SR: u32 = 48_000;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

/// A minimal project at `bpm` — the playhead still advances because the
/// engine schedules from the tempo map, not from events.
fn project_at(bpm: f64) -> Project {
    let mut core = Core::new();
    core.dispatch(Command::SetTempo { bpm }, user())
        .expect("set_tempo");
    core.project()
}

/// Render exactly `frames` output frames through `renderer`, in blocks
/// of at most 512.
fn render_frames(renderer: &mut AudioRenderer, frames: usize) {
    let mut buf = vec![0.0f32; 2 * 512];
    let mut done = 0;
    while done < frames {
        let n = (frames - done).min(512);
        renderer.render(&mut buf[..n * 2], 2);
        done += n;
    }
}

/// The WAV the writer thread produced: `(rate, mono f32 samples)`.
fn read_wav(path: &std::path::Path) -> (u32, Vec<f32>) {
    let mut reader = hound::WavReader::open(path).expect("open take");
    let spec = reader.spec();
    assert_eq!(spec.channels, 1, "takes are mono");
    assert_eq!(spec.sample_format, hound::SampleFormat::Float);
    assert_eq!(spec.bits_per_sample, 32);
    let samples = reader
        .samples::<f32>()
        .collect::<Result<Vec<_>, _>>()
        .expect("read take samples");
    (spec.sample_rate, samples)
}

/// The recorder pulls the installed fake input in lockstep and the
/// writer thread lands every frame bit-exact — nothing dropped, nothing
/// resampled.
#[test]
fn recorder_captures_fake_input_bit_exact() {
    let (handle, mut renderer) = channel(SR);
    // A non-trivial pattern, distinct values per frame.
    let input: Vec<f32> = (0..96_000)
        .map(|i| ((i * 7919) % 4001) as f32 / 4000.0 - 0.5)
        .collect();
    handle
        .set_input(InputSource::Buffer(Arc::from(input.as_slice())))
        .expect("set_input");

    let dir = tempfile::tempdir().expect("tempdir");
    let wav = dir.path().join("take.wav");
    let rec = handle.start_recording(&wav, 0).expect("start_recording");

    // The first render drains SetInput + StartRecording — every frame
    // rendered from then on is captured.
    render_frames(&mut renderer, 12_345);
    handle.request_recording_stop().expect("request stop");
    // This render drains the stop: capture ends BEFORE its first frame.
    render_frames(&mut renderer, 512);
    let report = handle
        .finish_recording(rec, Duration::from_secs(2))
        .expect("finish");

    assert_eq!(
        report.frames, 12_345,
        "ack == frames rendered while recording"
    );
    assert_eq!(report.dropped_frames, 0, "no frames lost to the ring");
    let (rate, samples) = read_wav(&wav);
    assert_eq!(rate, SR);
    assert_eq!(
        samples,
        &input[..12_345],
        "the file holds the input frames bit-exact"
    );
}

/// The audio thread stamps the playhead tick of the FIRST captured
/// frame — where the take lands, not when the control call was made.
#[test]
fn stamps_playhead_at_first_captured_frame() {
    let (handle, mut renderer) = channel(SR);
    handle
        .set_project(Arc::new(compile(&project_at(120.0), SR)))
        .expect("set_project");
    handle.set_playhead(3_840).expect("set_playhead");
    // Stopped: the seek drains, the playhead parks at bar 2's frame.
    render_frames(&mut renderer, 512);

    let input = vec![0.0f32; 4_800];
    handle
        .set_input(InputSource::Buffer(Arc::from(input.as_slice())))
        .expect("set_input");
    let dir = tempfile::tempdir().expect("tempdir");
    let wav = dir.path().join("take.wav");
    let rec = handle.start_recording(&wav, 0).expect("start_recording");
    render_frames(&mut renderer, 512);
    handle.request_recording_stop().expect("request stop");
    render_frames(&mut renderer, 512);
    let report = handle
        .finish_recording(rec, Duration::from_secs(2))
        .expect("finish");

    // 120 BPM at 48 kHz: tick 3 840 is frame 96 000 — the first
    // captured frame rendered from exactly there.
    assert_eq!(report.start_tick, Some(3_840), "stamped at bar 2");
    assert_eq!(report.frames, 512);
}

/// `stop_recording` (the combined send + wait + join path) blocks until
/// the audio thread acks — so a live output thread must drive renders
/// meanwhile. The ack equals the frames actually captured and the file
/// holds exactly that many.
#[test]
fn stop_recording_acks_and_joins_the_writer() {
    let (handle, renderer) = channel(SR);
    // Large enough that the free-running render thread below can never
    // reach its end in the test's few dozen ms.
    let input = vec![0.25f32; 8_000_000];
    handle
        .set_input(InputSource::Buffer(Arc::from(input.as_slice())))
        .expect("set_input");
    let dir = tempfile::tempdir().expect("tempdir");
    let wav = dir.path().join("take.wav");
    let rec = handle.start_recording(&wav, 0).expect("start_recording");

    // Drive the audio side like an output backend until told to stop.
    let quit = Arc::new(AtomicBool::new(false));
    let render_quit = Arc::clone(&quit);
    let render = thread::spawn(move || {
        let mut renderer = renderer;
        let mut buf = vec![0.0f32; 512];
        while !render_quit.load(Ordering::Relaxed) {
            renderer.render(&mut buf, 2);
        }
        renderer
    });
    // Let a few blocks through so capture is underway.
    thread::sleep(Duration::from_millis(30));
    let report = handle.stop_recording(rec).expect("stop_recording");
    quit.store(true, Ordering::Relaxed);
    render.join().expect("render thread");

    let (rate, samples) = read_wav(&wav);
    assert_eq!(rate, SR);
    assert!(report.frames > 0, "some frames captured: {report:?}");
    assert_eq!(
        report.frames as usize,
        samples.len(),
        "the ack count is exactly what the writer wrote"
    );
    assert_eq!(report.dropped_frames, 0);
    assert!(samples.iter().all(|&s| s == 0.25), "fake input captured");
}

/// Missing input records as silence — a take with no source installed
/// still produces a full-length file of zeros.
#[test]
fn missing_input_records_silence() {
    let (handle, mut renderer) = channel(SR);
    let dir = tempfile::tempdir().expect("tempdir");
    let wav = dir.path().join("take.wav");
    let rec = handle.start_recording(&wav, 0).expect("start_recording");
    render_frames(&mut renderer, 1_000);
    handle.request_recording_stop().expect("request stop");
    render_frames(&mut renderer, 512);
    let report = handle
        .finish_recording(rec, Duration::from_secs(2))
        .expect("finish");

    assert_eq!(report.frames, 1_000);
    let (_, samples) = read_wav(&wav);
    assert!(samples.iter().all(|&s| s == 0.0), "silence, not garbage");
}

/// Dropping a `Recording` without stopping aborts honestly: the writer
/// is told to stop and joined — the file is finalized, not torn.
#[test]
fn dropped_recording_still_finalizes_the_file() {
    let (handle, mut renderer) = channel(SR);
    let input = vec![0.5f32; 96_000];
    handle
        .set_input(InputSource::Buffer(Arc::from(input.as_slice())))
        .expect("set_input");
    let dir = tempfile::tempdir().expect("tempdir");
    let wav = dir.path().join("take.wav");
    {
        let _rec = handle.start_recording(&wav, 0).expect("start_recording");
        render_frames(&mut renderer, 700);
    } // drop: aborts the writer, which drains + finalizes
    let (rate, samples) = read_wav(&wav);
    assert_eq!(rate, SR);
    assert_eq!(samples.len(), 700);
    assert!(samples.iter().all(|&s| s == 0.5));
}

/// C-162: dropping a `Recording` mid-take also ends the AUDIO-side
/// capture promptly — `abort` queues a take-targeted `StopRecording`,
/// so the next render's drain retires the capture instead of letting
/// it push into an abandoned ring until some later control happens
/// by.
#[test]
fn recording_abort_sends_stop() {
    let (handle, mut renderer) = channel(SR);
    let input = vec![0.5f32; 96_000];
    handle
        .set_input(InputSource::Buffer(Arc::from(input.as_slice())))
        .expect("set_input");
    let dir = tempfile::tempdir().expect("tempdir");
    let wav = dir.path().join("take.wav");
    let rec = handle.start_recording(&wav, 0).expect("start_recording");
    render_frames(&mut renderer, 700);
    assert_eq!(renderer.capture_frames(), Some(700));
    drop(rec); // abort: queues the take-targeted stop, joins the writer
               // The next render drains the stop: the captured count stops
               // growing because the capture itself is gone — no
               // `stop_recording` call was needed.
    render_frames(&mut renderer, 512);
    assert_eq!(
        renderer.capture_frames(),
        None,
        "the abort ended the renderer's capture"
    );
    // The ended capture retired home through the return ring.
    assert!(
        handle.collect_garbage() >= 1,
        "the retired capture came home"
    );
}

/// C-162: the abort's stop is take-targeted — a stale `Recording`
/// dropped after a NEWER take was armed (its `StartRecording` still
/// queued) must never stop the new take: the audio side matches the
/// take id.
#[test]
fn stale_recording_abort_never_stops_newer_take() {
    let (handle, mut renderer) = channel(SR);
    let input = vec![0.5f32; 96_000];
    handle
        .set_input(InputSource::Buffer(Arc::from(input.as_slice())))
        .expect("set_input");
    let dir = tempfile::tempdir().expect("tempdir");
    let rec1 = handle
        .start_recording(&dir.path().join("take1.wav"), 0)
        .expect("start take 1");
    render_frames(&mut renderer, 512);
    // Arm take 2, then drop take 1 BEFORE the arm drains: the ring
    // holds StartRecording(2) then StopRecording(take 1) — in one
    // drain pass the arm replaces take 1's capture and the stale
    // stop misses the new take by id.
    let rec2 = handle
        .start_recording(&dir.path().join("take2.wav"), 0)
        .expect("start take 2");
    drop(rec1);
    render_frames(&mut renderer, 512);
    render_frames(&mut renderer, 1_024);
    assert_eq!(
        rec2.captured_frames(),
        512 + 1_024,
        "take 2 captured straight through the stale abort's stop"
    );
    handle.request_recording_stop().expect("request stop");
    render_frames(&mut renderer, 512);
    let report = handle
        .finish_recording(rec2, Duration::from_secs(2))
        .expect("finish");
    assert_eq!(report.frames, 512 + 1_024);
    let (_, samples) = read_wav(&dir.path().join("take2.wav"));
    assert_eq!(samples.len(), 512 + 1_024);
}

/// A single full-scale impulse through the preview voice — the
/// calibration click.
fn click() -> Preview {
    Preview {
        buffer: Arc::from(&[1.0f32][..]),
        gain: 1.0,
        pan_l: 1.0,
        pan_r: 1.0,
        rate: 1.0,
        start: 0,
        end: 1,
        attack: 0,
        decay: 0,
        sustain: 1.0,
        release: 0,
        cuts: true,
    }
}

/// C-149: `InputSource::Loopback` feeds the engine's own output back
/// as input delayed exactly `delay` frames — a click on output frame 0
/// comes back on captured frame `delay`.
#[test]
fn loopback_returns_output_delayed_exactly() {
    let (handle, mut renderer) = channel(SR);
    let delay = 480u64;
    handle
        .set_input(InputSource::Loopback(LoopbackLine::new(delay)))
        .expect("set_input");

    let dir = tempfile::tempdir().expect("tempdir");
    let wav = dir.path().join("take.wav");
    // start_calibration bundles capture + click into one control: the
    // click fires on captured frame 0, the loopback returns it `delay`
    // frames in.
    let rec = handle.start_calibration(&wav, click()).expect("start");
    render_frames(&mut renderer, 4_800);
    handle.request_recording_stop().expect("request stop");
    render_frames(&mut renderer, 512);
    let report = handle
        .finish_recording(rec, Duration::from_secs(2))
        .expect("finish");

    assert_eq!(report.frames, 4_800);
    let (_, samples) = read_wav(&wav);
    let onset = samples
        .iter()
        .position(|s| s.abs() > 0.5)
        .expect("the click came back through the loopback");
    assert_eq!(onset, delay as usize, "delayed exactly {delay} frames");
    assert!(
        samples[..delay as usize].iter().all(|&s| s == 0.0),
        "silence before the delayed click"
    );
}

/// C-149: `start_recording`'s `skip` discards the first D captured
/// frames — with a loopback delayed by exactly D the take's file
/// frame 0 is the click itself (latency compensation at write time).
#[test]
fn skip_frames_compensates_loopback_delay() {
    let (handle, mut renderer) = channel(SR);
    let delay = 480u64;
    handle
        .set_input(InputSource::Loopback(LoopbackLine::new(delay)))
        .expect("set_input");
    // Queued before the first render, preview and capture drain in
    // the same pass: the click lands on output/captured frame 0.
    handle.preview(click()).expect("preview");

    let dir = tempfile::tempdir().expect("tempdir");
    let wav = dir.path().join("take.wav");
    let rec = handle
        .start_recording(&wav, delay)
        .expect("start_recording");
    render_frames(&mut renderer, 4_800);
    handle.request_recording_stop().expect("request stop");
    render_frames(&mut renderer, 512);
    let report = handle
        .finish_recording(rec, Duration::from_secs(2))
        .expect("finish");

    // 4 800 rendered − 480 skipped = 4 320 file frames.
    assert_eq!(report.frames, 4_800 - delay);
    let (_, samples) = read_wav(&wav);
    assert_eq!(samples.len(), 4_800 - delay as usize);
    assert_eq!(samples[0], 1.0, "the skipped take starts on the click");
}

/// C-158: `start_recording` and the follow-up `play` are TWO control
/// messages — a real output callback can drain between them (the M7
/// flake: one chunk of pre-play dead air shifted the whole take one
/// block late). Arming a take rolls the transport itself, so the take
/// begins on the first rolling frame no matter when the second
/// control drains: the stamped tick and the first captured frame
/// always agree.
#[test]
fn record_stamp_matches_first_captured_frame_across_chunk_boundary() {
    const DELAY: u64 = 480;
    let (handle, mut renderer) = channel(SR);
    // Metronome on: the downbeat click sounds at playing frame 0 —
    // the loopback returns it `DELAY` frames into an aligned take.
    let mut core = Core::new();
    core.dispatch(Command::SetTempo { bpm: 120.0 }, user())
        .expect("set_tempo");
    core.dispatch(Command::SetMetronome { enabled: true }, user())
        .expect("set_metronome");
    handle
        .set_project(Arc::new(compile(&core.project(), SR)))
        .expect("set_project");
    handle
        .set_input(InputSource::Loopback(LoopbackLine::new(DELAY)))
        .expect("set_input");

    let dir = tempfile::tempdir().expect("tempdir");
    let wav = dir.path().join("take.wav");
    let rec = handle.start_recording(&wav, 0).expect("start_recording");
    // One block renders between the two control messages — the
    // production interleave that used to bank dead air. With the arm
    // rolling the transport itself this is a no-op for alignment.
    render_frames(&mut renderer, 256);
    handle.play().expect("play");
    render_frames(&mut renderer, 4_800);
    handle.request_recording_stop().expect("request stop");
    render_frames(&mut renderer, 512);
    let report = handle
        .finish_recording(rec, Duration::from_secs(2))
        .expect("finish");

    assert_eq!(report.start_tick, Some(0), "the take starts at tick 0");
    assert_eq!(report.frames, 256 + 4_800);
    let (_, samples) = read_wav(&wav);
    assert!(
        samples[..DELAY as usize].iter().all(|&s| s == 0.0),
        "nothing can precede the delayed first rolling frame"
    );
    assert!(
        samples[DELAY as usize..DELAY as usize + 16]
            .iter()
            .any(|&s| s.abs() > 0.5),
        "the downbeat click returns exactly {DELAY} frames in"
    );
}
