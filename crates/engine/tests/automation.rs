//! C-182 M9-8 acceptance tests: `Track.automation` lanes drive their
//! targets during playback/offline render — volume, pan, send level,
//! effect params, synth instrument params — linear between
//! breakpoints, holding outer values, smoothed over the sub-chunk
//! ramp so there is no zipper noise.
//!
//! Test tones are generated mono i16 WAVs (hound) fed through real
//! commands (`import_audio`, `add_audio_clip`, `add_automation_lane`,
//! `set_automation_points`, `add_effect`) and rendered through the
//! real graph (`compile_with_audio` + `render_offline`), like
//! `fx_eq_limiter.rs`. Projects run at 120 BPM / 48 kHz — 25 frames
//! per tick, one bar (3 840 ticks) = 96 000 frames.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rdaw_core::{
    AutomationLane, AutomationPoint, AutomationTarget, Command, Core, DispatchOk, Origin, BAR_TICKS,
};
use rdaw_engine::{compile_with_audio, decode_mono, render_offline, AudioBuffers};

const SR: u32 = 48_000;
/// Frames per output tick at 120 BPM / 48 kHz (PPQ 960):
/// `48_000·60 / (120·960)` = 25.
const TICK_FRAMES: u64 = 25;
/// One bar in output frames.
const BAR_FRAMES: usize = BAR_TICKS as usize * TICK_FRAMES as usize;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

fn dispatch(core: &mut Core, cmd: Command) -> DispatchOk {
    core.dispatch(cmd, user()).expect("command")
}

fn core_at_120() -> Core {
    let mut core = Core::new_empty();
    dispatch(&mut core, Command::SetTempo { bpm: 120.0 });
    core
}

fn add_audio_track(core: &mut Core) -> String {
    dispatch(
        core,
        Command::AddTrack {
            kind: "audio".to_string(),
            instrument_preset: None,
            name: None,
            index: None,
        },
    )
    .value["track_id"]
        .as_str()
        .expect("track_id")
        .to_string()
}

/// A mono i16 sine WAV at `dir/name`.
fn sine_wav(dir: &Path, name: &str, hz: f64, amp: f32, secs: f64) -> PathBuf {
    let frames = (f64::from(SR) * secs) as u32;
    let path = dir.join(name);
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: SR,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(&path, spec).unwrap();
    for i in 0..frames {
        let v = amp * (2.0 * std::f32::consts::PI * hz as f32 * i as f32 / SR as f32).sin();
        w.write_sample((v.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16)
            .unwrap();
    }
    w.finalize().unwrap();
    path
}

/// Audio track playing `wav` at tick 0; returns `(core, track_id)`.
fn tone_project(wav: &Path) -> (Core, String) {
    let mut core = core_at_120();
    let audio = dispatch(
        &mut core,
        Command::ImportAudio {
            path: wav.to_string_lossy().into_owned(),
        },
    )
    .value["audio_id"]
        .as_str()
        .expect("audio_id")
        .to_string();
    let track = add_audio_track(&mut core);
    dispatch(
        &mut core,
        Command::AddAudioClip {
            track: track.clone(),
            audio,
            start: 0,
            len: None,
        },
    );
    (core, track)
}

/// An automation lane on `track`; returns the lane id.
fn add_lane(core: &mut Core, track: &str, target: AutomationTarget) -> String {
    dispatch(
        core,
        Command::AddAutomationLane {
            track: track.to_string(),
            target,
        },
    )
    .value["lane_id"]
        .as_str()
        .expect("lane_id")
        .to_string()
}

fn set_points(core: &mut Core, track: &str, lane: &str, points: Vec<AutomationPoint>) {
    dispatch(
        core,
        Command::SetAutomationPoints {
            track: track.to_string(),
            lane: lane.to_string(),
            points,
        },
    );
}

/// Every `project.audio` entry decoded at the engine rate — the
/// same buffers the Dispatcher's cache hands `compile_with_audio`.
fn buffers(core: &Core) -> AudioBuffers {
    core.project()
        .audio
        .iter()
        .map(|(id, f)| {
            let buf = decode_mono(&core.audio_path(id).expect("blob on disk"), SR).expect("decode");
            (f.hash.clone(), Arc::from(buf.as_slice()))
        })
        .collect()
}

/// Offline render → mono mixdown.
fn render(core: &Core, frames: usize) -> Vec<f32> {
    let project = core.project();
    let bufs = buffers(core);
    let ep = compile_with_audio(&project, SR, &bufs);
    render_offline(&ep, SR, frames, 512)
        .chunks_exact(2)
        .map(|f| f[0])
        .collect()
}

fn rms(x: &[f32]) -> f64 {
    let sum: f64 = x.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
    (sum / x.len().max(1) as f64).sqrt()
}

/// 20·log10 ratio of `a` to `b` RMS.
fn db(a: f64, b: f64) -> f64 {
    20.0 * (a / b.max(1e-12)).log10()
}

/// M9-8 done-when: a volume ramp 0 dB at bar 1 → −24 dB at bar 3
/// lowers RMS — the last 0.25 s of the ramp lands ≥ 18 dB under the
/// first 0.25 s, and RMS over 8 equal windows inside the ramp never
/// rises (±0.5 dB).
#[test]
fn volume_ramp_lowers_rms() {
    let dir = tempfile::tempdir().unwrap();
    let wav = sine_wav(dir.path(), "tone.wav", 440.0, 0.5, 6.0);
    let (mut core, track) = tone_project(&wav);
    let lane = add_lane(&mut core, &track, AutomationTarget::Volume);
    set_points(
        &mut core,
        &track,
        &lane,
        vec![
            AutomationPoint {
                ticks: 0,
                value: 0.0,
            },
            AutomationPoint {
                ticks: 2 * BAR_TICKS,
                value: -24.0,
            },
        ],
    );

    let ramp_end = 2 * BAR_FRAMES;
    let out = render(&core, ramp_end + BAR_FRAMES / 2);
    let quarter = SR as usize / 4; // 0.25 s = 12 000 frames

    let first = rms(&out[..quarter]);
    let last = rms(&out[ramp_end - quarter..ramp_end]);
    let drop = db(last, first);
    assert!(
        drop <= -18.0,
        "the ramp's last 0.25 s should sit ≥ 18 dB under its first, got {drop:.2} dB"
    );

    // 8 equal windows across the ramp: never rising (the curve is
    // monotone −24 dB; ±0.5 dB tolerance for sine-window phasing).
    let w = ramp_end / 8;
    let mut prev_db = f64::INFINITY;
    for i in 0..8 {
        let win_db = db(rms(&out[i * w..(i + 1) * w]), first);
        assert!(
            win_db <= prev_db + 0.5,
            "window {i} rose: {win_db:.2} dB after {prev_db:.2} dB"
        );
        prev_db = win_db;
    }
}

/// A single breakpoint −12 dB holds before AND after itself: the
/// whole render sits −12 dB under the unautomated reference.
#[test]
fn automation_holds_outer_values() {
    let dir = tempfile::tempdir().unwrap();
    let wav = sine_wav(dir.path(), "tone.wav", 440.0, 0.5, 3.0);
    let (mut core, track) = tone_project(&wav);
    let lane = add_lane(&mut core, &track, AutomationTarget::Volume);
    set_points(
        &mut core,
        &track,
        &lane,
        vec![AutomationPoint {
            ticks: 960,
            value: -12.0,
        }],
    );

    let frames = BAR_FRAMES;
    let auto = render(&core, frames);

    let (ref_core, _) = tone_project(&wav);
    let reference = render(&ref_core, frames);

    let diff = db(rms(&auto), rms(&reference));
    assert!(
        (diff - -12.0).abs() <= 0.2,
        "a held −12 dB point should leave the render −12 dB vs reference, got {diff:.2} dB"
    );
}

/// A 1-tick step (0 → −40 dB) must not zipper: the fader slides
/// across the whole sub-chunk ramp — the largest sample-to-sample
/// delta stays bounded (a hard step would spike ≈ the tone's own
/// amplitude), and the transition spans far more than 5 ms.
#[test]
fn automation_is_smooth() {
    let dir = tempfile::tempdir().unwrap();
    let wav = sine_wav(dir.path(), "tone.wav", 440.0, 0.5, 3.0);
    let (mut core, track) = tone_project(&wav);
    let lane = add_lane(&mut core, &track, AutomationTarget::Volume);
    set_points(
        &mut core,
        &track,
        &lane,
        vec![
            AutomationPoint {
                ticks: 0,
                value: 0.0,
            },
            AutomationPoint {
                ticks: 1,
                value: -40.0,
            },
        ],
    );
    let out = render(&core, BAR_FRAMES);

    // The unautomated tone's own max sample-to-sample delta bounds
    // what "no jump" means — a hard gain step would add ≈ amplitude
    // on top of it.
    let (ref_core, _) = tone_project(&wav);
    let reference = render(&ref_core, BAR_FRAMES);
    let max_ref_delta = reference
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0f32, f32::max);
    let max_delta = out
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0f32, f32::max);
    assert!(
        max_delta <= max_ref_delta * 1.5,
        "sample-to-sample delta {max_delta} exceeds the smooth bound \
         (tone delta {max_ref_delta}) — a zipper step leaked through"
    );

    // Transition width: track the gain envelope (RMS over one
    // 440 Hz period ≈ 110 frames, hopped per sample relative to the
    // unautomated level) from below 90 % to below 5 % — that span is
    // the smoothed edge. 5 ms = 240 frames.
    let w = 110usize;
    let ref_rms = rms(&reference[..w * 4]);
    let env: Vec<f64> = (w..out.len())
        .map(|i| rms(&out[i - w..i]) / ref_rms.max(1e-12))
        .collect();
    let start = env.iter().position(|&g| g < 0.9);
    let end = env.iter().position(|&g| g < 0.05);
    let (start, end) = (
        start.expect("transition start"),
        end.expect("transition end"),
    );
    let span = end.saturating_sub(start);
    assert!(
        span >= (SR as usize / 200), // 5 ms = 240 frames
        "the step transition should span ≥ 5 ms, got {span} frames"
    );
}

/// An `effect_param` lane on the EQ's `hpf_hz` — 20 → 2000 Hz over
/// two bars of a 100 Hz tone — drops the tone's level at the end of
/// the sweep ≥ 12 dB under its start (the actual low-cut param id
/// from `list_effect_kinds`, resolved to the slot + descriptor index
/// at compile).
#[test]
fn effect_param_automation_moves_eq() {
    let dir = tempfile::tempdir().unwrap();
    let wav = sine_wav(dir.path(), "tone.wav", 100.0, 0.5, 6.0);
    let (mut core, track) = tone_project(&wav);
    let eq = dispatch(
        &mut core,
        Command::AddEffect {
            track: track.clone(),
            kind: "eq".to_string(),
            index: None,
        },
    )
    .value["effect_id"]
        .as_str()
        .expect("effect_id")
        .to_string();
    let lane = add_lane(
        &mut core,
        &track,
        AutomationTarget::EffectParam {
            effect: eq,
            param: "hpf_hz".to_string(),
        },
    );
    set_points(
        &mut core,
        &track,
        &lane,
        vec![
            AutomationPoint {
                ticks: 0,
                value: 20.0,
            },
            AutomationPoint {
                ticks: 2 * BAR_TICKS,
                value: 2000.0,
            },
        ],
    );

    let frames = 2 * BAR_FRAMES + BAR_FRAMES / 2;
    let out = render(&core, frames);
    let quarter = SR as usize / 4;
    let start = rms(&out[quarter..2 * quarter]); // skip the first quarter — clip start edge
    let end = rms(&out[frames - quarter..]);
    let drop = db(end, start);
    assert!(
        drop <= -12.0,
        "hpf_hz sweeping to 2000 over a 100 Hz tone should cut ≥ 12 dB, got {drop:.2} dB"
    );
}

/// A hand-built lane whose effect id does not exist drops at compile
/// — same output as no lane at all, never a panic (remote ops are
/// untrusted).
#[test]
fn unresolved_lane_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let wav = sine_wav(dir.path(), "tone.wav", 440.0, 0.5, 3.0);
    let (mut core, _track) = tone_project(&wav);

    let mut project = core.project();
    project.tracks[0].automation.push(AutomationLane {
        id: "dead-lane".to_string(),
        target: AutomationTarget::EffectParam {
            effect: "no-such-effect".to_string(),
            param: "hpf_hz".to_string(),
        },
        points: vec![
            AutomationPoint {
                ticks: 0,
                value: 2000.0,
            },
            AutomationPoint {
                ticks: BAR_TICKS,
                value: 20.0,
            },
        ],
    });
    let bufs = buffers(&core);
    let ep = compile_with_audio(&project, SR, &bufs);
    let with_lane = render_offline(&ep, SR, BAR_FRAMES, 512);

    project.tracks[0].automation.clear();
    let ep = compile_with_audio(&project, SR, &bufs);
    let no_lane = render_offline(&ep, SR, BAR_FRAMES, 512);

    assert_eq!(
        with_lane, no_lane,
        "an unresolved lane must render bit-identically to no lane"
    );

    // And an empty lane on a real target drops the same way.
    core.dispatch(
        Command::AddAutomationLane {
            track: project.tracks[0].id.clone(),
            target: AutomationTarget::Volume,
        },
        user(),
    )
    .expect("add empty lane");
    let project = core.project();
    let bufs = buffers(&core);
    let ep = compile_with_audio(&project, SR, &bufs);
    let empty_lane = render_offline(&ep, SR, BAR_FRAMES, 512);
    assert_eq!(
        empty_lane, no_lane,
        "a lane with zero points must drop at compile"
    );
}
