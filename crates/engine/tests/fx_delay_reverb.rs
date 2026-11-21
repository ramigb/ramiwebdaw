//! C-180 M9-6 acceptance tests: the `delay` insert echoes at the
//! tempo-synced time (or `time_ms` free), ping-pong crosses the
//! feedback between channels, and the `reverb` FDN's tail decays at
//! its RT60 while staying stable at max params.
//!
//! Test sources are generated mono i16 WAVs (hound) — an impulse for
//! timing/decay, deterministic noise for stability — fed through real
//! commands (`import_audio`, `add_audio_clip`, `add_effect`,
//! `set_effect_param`, `set_effect_bypass`) and rendered through the
//! real graph (`compile_with_audio` + `render_offline`), like
//! `fx_eq_limiter.rs`. Projects run at 120 BPM / 48 kHz; the master
//! limiter is bypassed so the measurements read the raw effect
//! output.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rdaw_core::{Command, Core, DispatchOk, Origin};
use rdaw_engine::{compile_with_audio, decode_mono, render_offline, AudioBuffers};

const SR: u32 = 48_000;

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

/// A mono i16 WAV holding a single `amp` impulse at frame 0.
fn impulse_wav(dir: &Path, name: &str, amp: f32) -> PathBuf {
    let path = dir.join(name);
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: SR,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(&path, spec).unwrap();
    w.write_sample((amp * f32::from(i16::MAX)).round() as i16)
        .unwrap();
    for _ in 1..24_000 {
        w.write_sample(0i16).unwrap();
    }
    w.finalize().unwrap();
    path
}

/// A mono i16 WAV of deterministic ±`amp` noise (xorshift64 — no
/// rand dependency needed for a fixed-seed test source).
fn noise_wav(dir: &Path, name: &str, amp: f32, secs: f64) -> PathBuf {
    let frames = (f64::from(SR) * secs) as u32;
    let path = dir.join(name);
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: SR,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(&path, spec).unwrap();
    let mut s = 0x9E37_79B9_7F4A_7C15u64;
    for _ in 0..frames {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        // [0,1) → [-1,1)
        let u = (s >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0;
        let v = (amp as f64 * u) as f32;
        w.write_sample((v.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16)
            .unwrap();
    }
    w.finalize().unwrap();
    path
}

/// Audio track playing `wav` at tick 0; returns `(core, track_id)`.
fn clip_project(wav: &Path) -> (Core, String) {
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

/// Add an effect of `kind` to `track`; returns the effect id.
fn add_fx(core: &mut Core, track: &str, kind: &str) -> String {
    dispatch(
        core,
        Command::AddEffect {
            track: track.to_string(),
            kind: kind.to_string(),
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

/// Bypass the stock master limiter so measurements read the raw
/// effect output (no ceiling clamp, no envelope pumping).
fn bypass_master_limiter(core: &mut Core) {
    let lim = core.project().master.fx[0].id.clone();
    dispatch(
        core,
        Command::SetEffectBypass {
            track: "master".to_string(),
            effect: lim,
            bypass: true,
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

/// Offline render → interleaved stereo.
fn render(core: &Core, frames: usize) -> Vec<f32> {
    let project = core.project();
    let bufs = buffers(core);
    let ep = compile_with_audio(&project, SR, &bufs);
    render_offline(&ep, SR, frames, 512)
}

/// Channel `ch` (0 = L, 1 = R) deinterleaved.
fn chan(out: &[f32], ch: usize) -> Vec<f32> {
    out.chunks_exact(2).map(|f| f[ch]).collect()
}

/// (position, amplitude) of the largest |sample| in `x[lo..hi)`.
fn peak(x: &[f32], lo: usize, hi: usize) -> (usize, f32) {
    let (i, v) = x[lo..hi.min(x.len())]
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
        .expect("non-empty peak window");
    (lo + i, v.abs())
}

fn rms(x: &[f32]) -> f64 {
    let sum: f64 = x.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
    (sum / x.len().max(1) as f64).sqrt()
}

/// 20·log10 ratio of `a` to `b` RMS.
fn db(a: f64, b: f64) -> f64 {
    20.0 * (a / b.max(1e-12)).log10()
}

/// M9-6 done-when "Delay at the synced time": 120 BPM, `sync` 1,
/// `time_div` 0.5 beats (an 8th = 250 ms), feedback 0.5, ping-pong
/// off, fully wet. The first echo peak lands at 250 ms ± 1 ms after
/// the impulse, the second at 500 ms with lower level.
#[test]
fn delay_echo_at_synced_time() {
    let dir = tempfile::tempdir().unwrap();
    let wav = impulse_wav(dir.path(), "imp.wav", 0.8);
    let (mut core, track) = clip_project(&wav);
    let fx = add_fx(&mut core, &track, "delay");
    set_effect_param(&mut core, &track, &fx, "sync", 1.0);
    set_effect_param(&mut core, &track, &fx, "time_div", 0.5);
    set_effect_param(&mut core, &track, &fx, "feedback", 0.5);
    set_effect_param(&mut core, &track, &fx, "ping_pong", 0.0);
    set_effect_param(&mut core, &track, &fx, "filter_hz", 20_000.0);
    set_effect_param(&mut core, &track, &fx, "mix", 1.0);
    bypass_master_limiter(&mut core);

    let out = render(&core, SR as usize);
    let l = chan(&out, 0);
    let tol = (SR / 1_000) as usize; // ±1 ms

    // 0.5 beats at 120 BPM = 0.25 s = 12 000 frames.
    let (p1, a1) = peak(&l, 1_000, 20_000);
    assert!(
        (p1 as i64 - 12_000).abs() <= tol as i64,
        "first echo should land at 12 000 ± {tol} frames (250 ms), got {p1}"
    );
    let (p2, a2) = peak(&l, 20_000, 30_000);
    assert!(
        (p2 as i64 - 24_000).abs() <= tol as i64,
        "second echo should land at 24 000 ± {tol} frames (500 ms), got {p2}"
    );
    assert!(
        a2 < a1 * 0.8 && a2 > a1 * 0.1,
        "echo 2 should be a feedback-reduced copy of echo 1 ({a1:.3} → {a2:.3})"
    );
}

/// `sync` 0 takes `time_ms` literally: 100 ms = 4 800 frames.
#[test]
fn delay_unsynced_uses_time_ms() {
    let dir = tempfile::tempdir().unwrap();
    let wav = impulse_wav(dir.path(), "imp.wav", 0.8);
    let (mut core, track) = clip_project(&wav);
    let fx = add_fx(&mut core, &track, "delay");
    set_effect_param(&mut core, &track, &fx, "sync", 0.0);
    set_effect_param(&mut core, &track, &fx, "time_ms", 100.0);
    set_effect_param(&mut core, &track, &fx, "feedback", 0.5);
    set_effect_param(&mut core, &track, &fx, "ping_pong", 0.0);
    set_effect_param(&mut core, &track, &fx, "mix", 1.0);
    bypass_master_limiter(&mut core);

    let out = render(&core, SR as usize / 2);
    let l = chan(&out, 0);
    let tol = (SR / 1_000) as usize;
    let (p1, _) = peak(&l, 1_000, 12_000);
    assert!(
        (p1 as i64 - 4_800).abs() <= tol as i64,
        "free delay should echo at 4 800 ± {tol} frames (100 ms), got {p1}"
    );
}

/// `ping_pong` 1: mono input enters the left line and feedback
/// crosses channels — the first echo is dominant on the left, the
/// next on the right.
#[test]
fn delay_ping_pong_alternates() {
    let dir = tempfile::tempdir().unwrap();
    let wav = impulse_wav(dir.path(), "imp.wav", 0.8);
    let (mut core, track) = clip_project(&wav);
    let fx = add_fx(&mut core, &track, "delay");
    set_effect_param(&mut core, &track, &fx, "sync", 0.0);
    set_effect_param(&mut core, &track, &fx, "time_ms", 100.0);
    set_effect_param(&mut core, &track, &fx, "feedback", 0.7);
    set_effect_param(&mut core, &track, &fx, "ping_pong", 1.0);
    set_effect_param(&mut core, &track, &fx, "filter_hz", 20_000.0);
    set_effect_param(&mut core, &track, &fx, "mix", 1.0);
    bypass_master_limiter(&mut core);

    let out = render(&core, SR as usize / 2);
    let (l, r) = (chan(&out, 0), chan(&out, 1));
    // Echo 1 at 4 800 (left line), echo 2 at 9 600 (right line).
    let (w1, w2) = (4_600..5_000, 9_400..9_800);
    let (l1, r1) = (rms(&l[w1.clone()]), rms(&r[w1]));
    let (l2, r2) = (rms(&l[w2.clone()]), rms(&r[w2]));
    assert!(
        l1 > 4.0 * r1.max(1e-9),
        "first echo should be left-dominant (L {l1:.4} vs R {r1:.4})"
    );
    assert!(
        r2 > 4.0 * l2.max(1e-9),
        "second echo should be right-dominant (R {r2:.4} vs L {l2:.4})"
    );
}

/// M9-6 done-when "Reverb decays": an impulse into the fully-wet
/// FDN (decay_s 1.0) — the 100–200 ms window is louder than
/// 600–700 ms, which is louder than 1.2–1.3 s, and the tail at ~3 s
/// sits < −60 dB relative to the early window; output stays finite.
#[test]
fn reverb_tail_decays() {
    let dir = tempfile::tempdir().unwrap();
    let wav = impulse_wav(dir.path(), "imp.wav", 0.8);
    let (mut core, track) = clip_project(&wav);
    let fx = add_fx(&mut core, &track, "reverb");
    set_effect_param(&mut core, &track, &fx, "size", 0.5);
    set_effect_param(&mut core, &track, &fx, "decay_s", 1.0);
    set_effect_param(&mut core, &track, &fx, "damping", 0.3);
    set_effect_param(&mut core, &track, &fx, "predelay_ms", 0.0);
    set_effect_param(&mut core, &track, &fx, "mix", 1.0);
    bypass_master_limiter(&mut core);

    let out = render(&core, 4 * SR as usize);
    assert!(
        out.iter().all(|s| s.is_finite()),
        "reverb output must stay finite"
    );
    let l = chan(&out, 0);
    let f = |ms: f64| (ms * f64::from(SR) / 1_000.0) as usize;
    let (early, mid, late, tail) = (
        rms(&l[f(100.0)..f(200.0)]),
        rms(&l[f(600.0)..f(700.0)]),
        rms(&l[f(1_200.0)..f(1_300.0)]),
        rms(&l[f(3_000.0)..f(3_100.0)]),
    );
    assert!(
        early > mid && mid > late,
        "the tail should decay monotonically: {early:.5} > {mid:.5} > {late:.5}"
    );
    let drop = db(tail, early);
    assert!(
        drop < -60.0,
        "tail at 3 s should be < −60 dB vs the early window, got {drop:.1} dB"
    );
}

/// Max params must stay stable: size 1, decay_s 20 (loop gains → 1),
/// damping 0 — 10 s of noise input produces no NaN/inf and a bounded
/// peak.
#[test]
fn reverb_stable_at_max_params() {
    let dir = tempfile::tempdir().unwrap();
    let wav = noise_wav(dir.path(), "noise.wav", 0.5, 10.0);
    let (mut core, track) = clip_project(&wav);
    let fx = add_fx(&mut core, &track, "reverb");
    set_effect_param(&mut core, &track, &fx, "size", 1.0);
    set_effect_param(&mut core, &track, &fx, "decay_s", 20.0);
    set_effect_param(&mut core, &track, &fx, "damping", 0.0);
    set_effect_param(&mut core, &track, &fx, "predelay_ms", 0.0);
    set_effect_param(&mut core, &track, &fx, "mix", 1.0);
    bypass_master_limiter(&mut core);

    let out = render(&core, 10 * SR as usize);
    assert!(
        out.iter().all(|s| s.is_finite()),
        "reverb at max params must never produce NaN/inf"
    );
    let worst = out.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
    assert!(
        worst < 4.0,
        "reverb at max params should stay bounded, peak {worst}"
    );
}
