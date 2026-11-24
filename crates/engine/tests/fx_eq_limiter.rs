//! C-179 M9-5 acceptance tests: the `eq` insert processes audio (RBJ
//! biquads — low-cut, shelf, peaks) and the `limiter` holds its
//! ceiling with a zero-latency stereo-linked peak detector; per-slot
//! DSP state is preallocated off the audio thread and survives
//! project swaps.
//!
//! Test tones are generated mono i16 WAVs (hound) fed through real
//! commands (`import_audio`, `add_audio_clip`, `add_effect`,
//! `set_effect_param`, `set_effect_bypass`) and rendered through the
//! real graph (`compile_with_audio` + `render_offline`), like
//! `audio_clips.rs`. Projects run at 120 BPM / 48 kHz.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rdaw_core::{Command, Core, DispatchOk, Origin};
use rdaw_engine::{compile_with_audio, decode_mono, render_offline, AudioBuffers, Engine};

const SR: u32 = 48_000;
/// Master limiter ceiling, linear (ceiling_db = −0.3).
fn ceil_lin() -> f32 {
    10f32.powf(-0.3 / 20.0)
}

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

/// Audio track playing `wav` at tick 0; returns
/// `(core, track_id, clip_id)`.
fn tone_project(wav: &Path) -> (Core, String, String) {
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
    let clip = dispatch(
        &mut core,
        Command::AddAudioClip {
            track: track.clone(),
            audio,
            start: 0,
            len: None,
        },
    )
    .value["clip_id"]
        .as_str()
        .expect("clip_id")
        .to_string();
    (core, track, clip)
}

/// Add an `eq` to `track`; returns the effect id.
fn add_eq(core: &mut Core, track: &str) -> String {
    dispatch(
        core,
        Command::AddEffect {
            track: track.to_string(),
            kind: "eq".to_string(),
            index: None,
        },
    )
    .value["effect_id"]
        .as_str()
        .expect("effect_id")
        .to_string()
}

fn set_effect_param(core: &mut Core, track: &str, effect: &str, param: &str, value: f64) {
    dispatch(
        core,
        Command::SetEffectParam {
            track: track.to_string(),
            effect: effect.to_string(),
            param: param.to_string(),
            value,
        },
    );
}

fn set_effect_bypass(core: &mut Core, track: &str, effect: &str, bypass: bool) {
    dispatch(
        core,
        Command::SetEffectBypass {
            track: track.to_string(),
            effect: effect.to_string(),
            bypass,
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

/// M9-5 done-when: hpf_hz 200 → a 50 Hz sine drops ≥ 12 dB RMS vs
/// the bypassed slot; a 2 kHz sine (well past the edge) changes < 1 dB.
#[test]
fn eq_low_cut_attenuates_50hz_12db() {
    let dir = tempfile::tempdir().unwrap();
    let wav50 = sine_wav(dir.path(), "t50.wav", 50.0, 0.5, 1.0);
    let wav2k = sine_wav(dir.path(), "t2k.wav", 2000.0, 0.5, 1.0);
    let frames = 24_000; // half a second of each render

    for (wav, min_drop) in [(wav50, 12.0), (wav2k, -1.0)] {
        let (mut on_core, track, _) = tone_project(&wav);
        let eq = add_eq(&mut on_core, &track);
        set_effect_param(&mut on_core, &track, &eq, "hpf_hz", 200.0);
        let on = render(&on_core, frames);

        // Same chain with the EQ bypassed.
        let (mut off_core, off_track, _) = tone_project(&wav);
        let eq2 = add_eq(&mut off_core, &off_track);
        set_effect_param(&mut off_core, &off_track, &eq2, "hpf_hz", 200.0);
        set_effect_bypass(&mut off_core, &off_track, &eq2, true);
        let off = render(&off_core, frames);

        // Steady window — skip the HPF's first ~50 ms of ring-in.
        let w = frames / 10..frames;
        let diff = db(rms(&on[w.clone()]), rms(&off[w.clone()]));
        if min_drop > 0.0 {
            assert!(
                diff <= -min_drop,
                "50 Hz through hpf_hz=200 should lose ≥ {min_drop} dB RMS, got {diff:.2} dB"
            );
        } else {
            assert!(
                diff.abs() < 1.0,
                "2 kHz through hpf_hz=200 should stay within 1 dB, got {diff:.2} dB"
            );
        }
    }
}

/// peak1 +12 dB at 1 kHz boosts a 1 kHz sine by 12 dB ±1.
#[test]
fn eq_peak_boosts_at_center() {
    let dir = tempfile::tempdir().unwrap();
    let wav = sine_wav(dir.path(), "t1k.wav", 1000.0, 0.05, 1.0);
    let (mut core, track, _) = tone_project(&wav);
    let eq = add_eq(&mut core, &track);
    set_effect_param(&mut core, &track, &eq, "peak1_hz", 1000.0);
    set_effect_param(&mut core, &track, &eq, "peak1_db", 12.0);
    let on = render(&core, 24_000);

    let (mut dry_core, dry_track, _) = tone_project(&wav);
    let eq2 = add_eq(&mut dry_core, &dry_track);
    set_effect_bypass(&mut dry_core, &dry_track, &eq2, true);
    let dry = render(&dry_core, 24_000);

    let w = 4_800..24_000;
    let gain = db(rms(&on[w.clone()]), rms(&dry[w.clone()]));
    assert!(
        (gain - 12.0).abs() < 1.0,
        "peak1 +12 dB at 1 kHz should give +12 dB ±1 at 1 kHz, got {gain:.2} dB"
    );
}

/// A track pushed to +6 dB with hot material: every output sample
/// stays ≤ the −0.3 dBFS master ceiling (+1e-6).
#[test]
fn limiter_output_never_exceeds_ceiling() {
    let dir = tempfile::tempdir().unwrap();
    let wav = sine_wav(dir.path(), "hot.wav", 440.0, 0.9, 0.5);
    let (mut core, track, _) = tone_project(&wav);
    dispatch(
        &mut core,
        Command::SetTrackVolume {
            track,
            volume_db: 6.0,
        },
    );
    // ~1.79 peak at the master insert — the limiter has to work.
    let out = render(&core, 24_000);
    let worst = out.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
    assert!(
        worst <= ceil_lin() + 1e-6,
        "every sample must hold ≤ −0.3 dBFS ({}); peak {worst}",
        ceil_lin()
    );
    assert!(
        worst > ceil_lin() - 0.05,
        "the limiter should actually engage (peak {worst} vs ceiling {})",
        ceil_lin()
    );
}

/// −20 dBFS material passes the limiter essentially untouched
/// (< 0.1 dB RMS), and the Phase-0 slot is zero-latency — the
/// limited render is sample-aligned with the bypassed one.
#[test]
fn limiter_transparent_below_ceiling() {
    let dir = tempfile::tempdir().unwrap();
    // ~0.1 = −20 dBFS.
    let wav = sine_wav(dir.path(), "quiet.wav", 1000.0, 0.1, 0.5);

    let (core, ..) = tone_project(&wav);
    let limited = render(&core, 24_000);

    // Same project with the master limiter bypassed (the default
    // master strip carries exactly one effect).
    let (mut dry_core, ..) = tone_project(&wav);
    let lim_id = dry_core.project().master.fx[0].id.clone();
    set_effect_bypass(&mut dry_core, "master", &lim_id, true);
    let dry = render(&dry_core, 24_000);

    // Zero latency: the limited clip's first sounding frame sits at
    // exactly the dry clip's.
    let first = |x: &[f32]| x.iter().position(|&s| s.abs() > 1e-4).unwrap_or(usize::MAX);
    assert_eq!(
        first(&limited),
        first(&dry),
        "the limiter should not delay its bus"
    );

    // Sample-aligned RMS — < 0.1 dB change.
    let change = db(rms(&limited), rms(&dry));
    assert!(
        change.abs() < 0.1,
        "−20 dBFS through the limiter should change < 0.1 dB RMS, got {change:.3} dB"
    );
}

/// A mid-render swap where only an EQ gain changed: the slot's DSP
/// state carries over (same effect id + kind), so the samples around
/// the swap stay continuous — no click.
#[test]
fn fx_state_survives_param_swap() {
    let dir = tempfile::tempdir().unwrap();
    // 300 Hz / 0.3 amp: the natural per-sample slope is ~0.012, far
    // under the 0.05 click bound.
    let wav = sine_wav(dir.path(), "smooth.wav", 300.0, 0.3, 1.0);
    let (mut core, track, _) = tone_project(&wav);
    let eq = add_eq(&mut core, &track);
    set_effect_param(&mut core, &track, &eq, "peak1_hz", 1000.0);
    set_effect_param(&mut core, &track, &eq, "peak1_db", 6.0);

    let bufs = buffers(&core);
    let project_a = core.project();
    let ep_a = compile_with_audio(&project_a, SR, &bufs);

    // B: identical doc, only peak1_db 6 → 20 — the same effect id.
    let mut project_b = project_a.clone();
    let fx = &mut project_b.tracks[0].strip.fx;
    let i = fx
        .iter()
        .position(|e| e.id == eq)
        .expect("eq on track strip");
    fx[i].params.insert("peak1_db".to_string(), 20.0);
    let ep_b = compile_with_audio(&project_b, SR, &bufs);

    let mut engine = Engine::new(SR);
    engine.set_project(Arc::new(ep_a));
    engine.play();
    let frames = 4_800usize;
    let mut pre = vec![0.0f32; frames * 2];
    engine.process(&mut pre);

    // Swap mid-play: only peak1_db changed; the slot keeps its state.
    engine.set_project(Arc::new(ep_b));
    let mut post = vec![0.0f32; frames * 2];
    engine.process(&mut post);

    // The largest sample-to-sample jump: the boundary delta plus every
    // delta inside the post block must stay in the sine's natural
    // slope — coefficients ease over ~2 ms, a state reset would jump
    // immediately.
    let mut worst = (post[0] - pre[pre.len() - 1]).abs();
    for w in post.windows(2) {
        worst = worst.max((w[1] - w[0]).abs());
    }
    assert!(
        worst < 0.05,
        "param-only swap should be click-free; largest sample jump {worst}"
    );
}

/// A mono i16 synthesized kick: a `hz` sine under an exponential
/// decay of time constant `tau` seconds, unit peak.
fn kick_wav(dir: &Path, name: &str, hz: f64, tau: f64, secs: f64) -> PathBuf {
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
        let t = f64::from(i) / f64::from(SR);
        let v = (2.0 * std::f64::consts::PI * hz * t).sin() * (-t / tau).exp();
        w.write_sample((v.clamp(-1.0, 1.0) * f64::from(i16::MAX)).round() as i16)
            .unwrap();
    }
    w.finalize().unwrap();
    path
}

/// Amplitude of `x` at `hz` by a single-bin rectangular DFT — exact
/// when `x` spans a whole number of `hz` periods.
fn dft_amp(x: &[f32], hz: f64) -> f64 {
    let w = -2.0 * std::f64::consts::PI * hz / f64::from(SR);
    let (mut re, mut im) = (0.0f64, 0.0f64);
    for (i, &s) in x.iter().enumerate() {
        let a = w * i as f64;
        re += f64::from(s) * a.cos();
        im += f64::from(s) * a.sin();
    }
    2.0 * (re * re + im * im).sqrt() / x.len() as f64
}

/// C-195 baseline: pin the Phase-0 limiter's distortion so a future
/// look-ahead limiter can be judged against it. The stock master
/// limiter (ceiling −0.3 dBFS, 50 ms release, zero-latency per-frame
/// detector) is fed +12 dBFS of steady 100 Hz sine — deep into
/// limiting — and a synthesized kick at +18 dBFS.
///
/// Measured 2026-11-24: THD(2..10) = 0.0299, kick crest = 3.804
/// (peak 0.9661, rms 0.2539). The Phase-0 detector reads the current
/// frame: its instant per-sample attack pins only the rising shoulder
/// at the ceiling; the 50 ms release then holds the gain down through
/// the rest of the half-cycle, so the waveform is a clipped-ascent +
/// gain-reduced tail — an ideal hard clipper at this drive would read
/// ~35.7% THD instead.
#[test]
fn limiter_distortion_baseline() {
    const THD_BASELINE: f64 = 0.0299;
    const CREST_BASELINE: f64 = 3.804;
    let dir = tempfile::tempdir().unwrap();

    // (a) THD: a steady hot sine. 100 Hz at 48 kHz → a 43 200-sample
    // window holds exactly 90 periods of the fundamental and every
    // harmonic 2..10 lands on its own bin.
    let wav = sine_wav(dir.path(), "hot100.wav", 100.0, 1.0, 1.0);
    let (mut core, _track, clip) = tone_project(&wav);
    dispatch(
        &mut core,
        Command::SetClipGain {
            clip,
            gain_db: 12.0,
        },
    );
    let out = render(&core, SR as usize);
    // The bypassed twin proves the drive really is ~+12 dBFS into
    // the limiter input (measured dry peak 3.98).
    let (mut dry, .., dclip) = tone_project(&wav);
    dispatch(
        &mut dry,
        Command::SetClipGain {
            clip: dclip,
            gain_db: 12.0,
        },
    );
    let lim_id = dry.project().master.fx[0].id.clone();
    set_effect_bypass(&mut dry, "master", &lim_id, true);
    let dry_out = render(&dry, SR as usize);
    let dry_peak = dry_out.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
    assert!(
        (dry_peak - 3.98).abs() < 0.1,
        "the limiter input should sit ~+12 dBFS, dry peak {dry_peak:.3}"
    );
    // Skip the first 100 ms — the envelope's attack/settle — then
    // measure the steady clipped waveform.
    let x = &out[4_800..4_800 + 43_200];
    let a1 = dft_amp(x, 100.0);
    assert!(a1 > 0.5, "fundamental should survive clipping (A1={a1:.3})");
    let h2: f64 = (2..=10)
        .map(|k| {
            let a = dft_amp(x, 100.0 * f64::from(k));
            a * a
        })
        .sum();
    let thd = h2.sqrt() / a1;
    assert!(
        thd > 0.01,
        "the limiter must really act — a bypassed chain reads ~3e-5, thd={thd:.4}"
    );
    assert!(
        thd <= THD_BASELINE * 1.2,
        "THD {thd:.4} exceeds baseline {THD_BASELINE} + 20%"
    );

    // (b) hot kick: 55 Hz decaying sine (tau = 60 ms) at +18 dB clip
    // gain — the onset lands ~7.9 linear, far over the ceiling.
    let kick = kick_wav(dir.path(), "kick.wav", 55.0, 0.06, 1.0);
    let (mut kcore, _t, kclip) = tone_project(&kick);
    dispatch(
        &mut kcore,
        Command::SetClipGain {
            clip: kclip,
            gain_db: 18.0,
        },
    );
    let kout = render(&kcore, SR as usize);
    let peak = kout.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
    assert!(
        peak <= ceil_lin() + 1e-6,
        "kick peak {peak} must hold ≤ ceiling {}",
        ceil_lin()
    );
    let crest = f64::from(peak) / rms(&kout);
    assert!(
        (crest - CREST_BASELINE).abs() <= CREST_BASELINE * 0.2,
        "kick crest {crest:.3} outside ±20% of baseline {CREST_BASELINE}"
    );
}
