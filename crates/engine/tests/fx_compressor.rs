//! C-181 M9-7 acceptance tests: the `compressor` insert really
//! compresses — feed-forward, stereo-linked peak detector in dB, soft
//! knee, attack/release one-pole smoothing, makeup gain — and a
//! sidechained compressor keys on the SOURCE track's post-insert
//! signal, so a source track whose bus index is HIGHER than the
//! target's still ducks it (the compiled `Mixer::track_order` renders
//! sources first).
//!
//! Test tones are generated mono i16 WAVs (hound) fed through real
//! commands (`import_audio`, `add_audio_clip`, `add_effect`,
//! `set_effect_param`, `set_compressor_sidechain`,
//! `set_track_volume`) and rendered through the real graph
//! (`compile_with_audio` + `render_offline`), like
//! `fx_eq_limiter.rs`. Projects run at 120 BPM / 48 kHz — exactly 25
//! frames per tick.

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

/// Import `wav` and put an audio track playing it on `core` —
/// `start`/`len` in ticks (`None` runs the whole buffer); returns
/// the track id.
fn wav_track(core: &mut Core, wav: &Path, start: u64, len: Option<u64>) -> String {
    let audio = dispatch(
        core,
        Command::ImportAudio {
            path: wav.to_string_lossy().into_owned(),
        },
    )
    .value["audio_id"]
        .as_str()
        .expect("audio_id")
        .to_string();
    let track = add_audio_track(core);
    dispatch(
        core,
        Command::AddAudioClip {
            track: track.clone(),
            audio,
            start,
            len,
        },
    );
    track
}

/// Audio track playing `wav` at tick 0 for its whole length; returns
/// `(core, track_id)`.
fn tone_project(wav: &Path) -> (Core, String) {
    let mut core = core_at_120();
    let track = wav_track(&mut core, wav, 0, None);
    (core, track)
}

/// Add an effect of `kind` to `track`; returns the effect id.
fn add_effect(core: &mut Core, track: &str, kind: &str) -> String {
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

fn compile(core: &Core) -> rdaw_engine::EngineProject {
    compile_with_audio(&core.project(), SR, &buffers(core))
}

/// Offline render → mono mixdown.
fn render(core: &Core, frames: usize) -> Vec<f32> {
    render_offline(&compile(core), SR, frames, 512)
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

/// A ~0 dBFS sine through threshold −20, ratio 4, knee 0 lands at the
/// static-curve level: `out = −20 + (in + 20)/4` dB, ±1.5.
#[test]
fn compressor_reduces_loud_tone() {
    let dir = tempfile::tempdir().unwrap();
    let amp = 0.95f32;
    let wav = sine_wav(dir.path(), "hot.wav", 440.0, amp, 1.0);
    let (mut core, track) = tone_project(&wav);
    let comp = add_effect(&mut core, &track, "compressor");
    set_effect_param(&mut core, &track, &comp, "threshold_db", -20.0);
    set_effect_param(&mut core, &track, &comp, "ratio", 4.0);
    set_effect_param(&mut core, &track, &comp, "knee_db", 0.0);
    // Fast attack so the whole measured window is steady state.
    set_effect_param(&mut core, &track, &comp, "attack_ms", 0.1);
    let out = render(&core, 48_000);

    // The detector reads the PEAK: a 0.95 sine reads −0.45 dBFS.
    let in_db = 20.0 * f64::from(amp).log10();
    let expected = -20.0 + (in_db + 20.0) / 4.0;
    let peak = out[12_000..].iter().map(|s| s.abs()).fold(0.0f32, f32::max);
    let out_db = 20.0 * f64::from(peak).log10();
    assert!(
        (out_db - expected).abs() <= 1.5,
        "output peak {out_db:.2} dB should sit within 1.5 dB of the static curve {expected:.2} dB"
    );
}

/// A −40 dB tone sits below the default −18 threshold even with the
/// default 6 dB knee — output level equals the bypassed render to
/// within 0.1 dB.
#[test]
fn compressor_below_threshold_is_unity() {
    let dir = tempfile::tempdir().unwrap();
    let wav = sine_wav(dir.path(), "quiet.wav", 440.0, 0.01, 0.5);

    let (mut core, track) = tone_project(&wav);
    let comp = add_effect(&mut core, &track, "compressor");
    set_effect_param(&mut core, &track, &comp, "threshold_db", -18.0);
    let on = render(&core, 24_000);

    let (mut off_core, off_track) = tone_project(&wav);
    let comp2 = add_effect(&mut off_core, &off_track, "compressor");
    set_effect_param(&mut off_core, &off_track, &comp2, "threshold_db", -18.0);
    set_effect_bypass(&mut off_core, &off_track, &comp2, true);
    let off = render(&off_core, 24_000);

    let change = db(rms(&on), rms(&off));
    assert!(
        change.abs() < 0.1,
        "a −40 dB tone under threshold −18 should pass within 0.1 dB, got {change:.3} dB"
    );
}

/// M9-7 done-when: "Sidechain ducks." Track A (bus 0) plays a steady
/// tone with a compressor sidechained to track B (bus 1 — a HIGHER
/// bus index). B plays a loud burst in a known window, kept out of
/// the master mix by a −120 dB fader, and carries an EQ boosting its
/// tone +12 dB — so only the compiled source-first order, which hands
/// the compressor B's POST-insert signal, produces the expected ~12
/// dB duck. Reading B's pre-insert scratch (index order) keys on 3 dB
/// less; falling back to self-keying ducks A by a constant ~3 dB in
/// every window — both fail the assertion.
#[test]
fn sidechain_ducks_target() {
    let dir = tempfile::tempdir().unwrap();
    let wav_a = sine_wav(dir.path(), "a.wav", 440.0, 0.5, 2.5);
    let wav_b = sine_wav(dir.path(), "b.wav", 200.0, 0.5, 1.5);

    let mut core = core_at_120();
    // A first → bus 0; B second → bus 1, higher than its key target.
    let track_a = wav_track(&mut core, &wav_a, 0, Some(4800)); // 0–2.5 s
    let track_b = wav_track(&mut core, &wav_b, 1920, Some(960)); // 1.0–1.5 s

    let comp = add_effect(&mut core, &track_a, "compressor");
    set_effect_param(&mut core, &track_a, &comp, "threshold_db", -10.0);
    set_effect_param(&mut core, &track_a, &comp, "ratio", 4.0);
    set_effect_param(&mut core, &track_a, &comp, "knee_db", 0.0);
    set_effect_param(&mut core, &track_a, &comp, "attack_ms", 1.0);
    set_effect_param(&mut core, &track_a, &comp, "release_ms", 120.0);
    dispatch(
        &mut core,
        Command::SetCompressorSidechain {
            track: track_a.clone(),
            effect: comp,
            source: Some(track_b.clone()),
        },
    );

    // +12 dB at B's 200 Hz on the SOURCE's insert chain: the post-
    // insert key then reads ≈ +6 dBFS during the burst → ~12 dB of
    // gain reduction, vs ~3 dB keyed on the raw signal.
    let eq = add_effect(&mut core, &track_b, "eq");
    set_effect_param(&mut core, &track_b, &eq, "peak1_hz", 200.0);
    set_effect_param(&mut core, &track_b, &eq, "peak1_db", 12.0);
    // −120 dB fader → exact 0 gain: B keys the compressor but never
    // reaches the master mix.
    dispatch(
        &mut core,
        Command::SetTrackVolume {
            track: track_b,
            volume_db: -120.0,
        },
    );

    let out = render(&core, 120_000);
    let before = rms(&out[24_000..44_000]); // 0.50–0.92 s: A alone
    let during = rms(&out[54_000..70_000]); // inside B's burst
    let after = rms(&out[96_000..116_000]); // 0.5 s after the burst

    let duck = db(during, before);
    assert!(
        duck <= -6.0,
        "B's burst should duck A ≥ 6 dB (≈12 expected), got {duck:.2} dB"
    );
    let recovered = db(after, before);
    assert!(
        recovered.abs() < 1.5,
        "A should recover after release: {recovered:.2} dB vs pre-burst"
    );
}

/// A sidechain index that does not resolve — `Some(999)` into a
/// two-bus graph, only reachable via a hand-built project — self-keys
/// the detector instead of panicking: the render is bit-identical to
/// the same slot with `sidechain: None`.
#[test]
fn sidechain_unresolved_is_self_keyed() {
    let dir = tempfile::tempdir().unwrap();
    let wav = sine_wav(dir.path(), "t.wav", 440.0, 0.9, 0.5);
    let (mut core, track) = tone_project(&wav);
    let comp = add_effect(&mut core, &track, "compressor");
    set_effect_param(&mut core, &track, &comp, "threshold_db", -20.0);
    set_effect_param(&mut core, &track, &comp, "ratio", 4.0);
    set_effect_param(&mut core, &track, &comp, "knee_db", 0.0);

    let mut ep = compile(&core);
    let slot = ep.mixer.buses[0]
        .fx
        .iter_mut()
        .find(|s| s.effect_id == comp)
        .expect("compressor slot on track bus");
    slot.sidechain = Some(999);
    let keyed = render_offline(&ep, SR, 24_000, 512)
        .chunks_exact(2)
        .map(|f| f[0])
        .collect::<Vec<_>>();

    let self_keyed = render(&core, 24_000);
    assert_eq!(
        keyed, self_keyed,
        "an out-of-range sidechain must render exactly like no sidechain"
    );
}
