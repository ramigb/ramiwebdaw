//! Sound sculpt Phase 2 tests:
//! - Playing an `Instrument::Resynth` 7 semitones up produces the right f0
//!   AND preserves the source's spectral envelope (formant shape).
//! - Attack splice crossfades the derived first ~30 ms into the rebuilt body.

use std::collections::BTreeMap;
use std::sync::Arc;

use rdaw_core::{
    Clip, Instrument, Note, Pattern, PatternOrigin, Project, ResynthModel, ResynthPartial, Slot,
    Strip, Track, TrackKind, TrackRole, BAR_TICKS,
};
use rdaw_engine::{compile_with_audio, render_offline, AudioBuffers};

const SR: u32 = 48_000;

fn project_with_resynth(model: ResynthModel, key: u8, len_ticks: u64) -> Project {
    let mut patterns = BTreeMap::new();
    patterns.insert(
        "p1".to_string(),
        Pattern {
            id: "p1".to_string(),
            name: "P1".to_string(),
            length_ticks: BAR_TICKS,
            swing: 0.0,
            row_lengths: BTreeMap::new(),
            notes: vec![Note {
                id: "n1".to_string(),
                key,
                start: 0,
                len: len_ticks,
                vel: 0.9,
                detune: 0.0,
            }],
            origin: PatternOrigin::Manual,
            performance: Default::default(),
        },
    );
    let mut slots = BTreeMap::new();
    slots.insert(
        "s1".to_string(),
        Slot {
            id: "s1".to_string(),
            track: "t1".to_string(),
            variants: vec!["p1".to_string()],
            active: 0,
            keeper: None,
        },
    );
    Project {
        tempo_bpm: 120.0,
        tracks: vec![Track {
            id: "t1".to_string(),
            name: "Resynth".to_string(),
            color: 0,
            role: TrackRole::Lead,
            kind: TrackKind::Instrument {
                instrument: Instrument::Resynth { model },
            },
            clips: vec![Clip::PatternClip {
                id: "c1".to_string(),
                slot: "s1".to_string(),
                start: 0,
                len: BAR_TICKS,
                offset: 0,
                muted: false,
            }],
            strip: Strip::default(),
            automation: Vec::new(),
            mute: false,
            solo: false,
        }],
        patterns,
        slots,
        ..Project::default()
    }
}

#[test]
fn transposed_seven_semitones_keeps_f0_and_formant_shape() {
    // Build a C4 (261.63 Hz, MIDI 60) model with a strong resonant formant peak
    // centered at 1000 Hz (partial 4 ≈ 1046 Hz is loud; 500 Hz & 2000 Hz quiet).
    let f0 = 261.6256f32;
    let partials: Vec<ResynthPartial> = (1..=10)
        .map(|k| {
            let fk = k as f32 * f0;
            // Gaussian formant in log-frequency centered at 1000 Hz.
            let dist_oct = (fk / 1000.0).log2();
            let formant = (-0.5 * (dist_oct / 0.35).powi(2)).exp();
            // Keep fundamental audible enough for pitch detection + strong formant at 1kHz.
            let amp = (0.12 + 0.75 * formant).min(0.9);
            ResynthPartial {
                freq_ratio: k as f32,
                gain: 1.0,
                env: vec![amp, amp * 0.9, amp * 0.8, amp * 0.6],
            }
        })
        .collect();

    let model = ResynthModel {
        source_name: "formant_c4".to_string(),
        f0_hz: f0,
        root_key: 60,
        duration_sec: 1.0,
        partials,
        noise_bands: Vec::new(),
        attack_audio: None,
        attack_ms: 0.0,
        brightness: 0.0,
        decay_stretch: 1.0,
        freeze_sec: None,
        morph_amount: 0.0,
        morph_target: None,
    };

    // Play 7 semitones up: G4 (MIDI 67, 391.995 Hz).
    let project = project_with_resynth(model, 67, 1920);
    let ep = compile_with_audio(&project, SR, &AudioBuffers::default());
    let stereo = render_offline(&ep, SR, (SR / 2) as usize, 256);
    let mono: Vec<f32> = stereo
        .chunks_exact(2)
        .map(|c| 0.5 * (c[0] + c[1]))
        .collect();

    // 1. Check fundamental pitch is G4 (392.0 Hz) within 1%.
    let p = rdaw_analysis::pitch(&mono, SR).expect("pitch detected on G4");
    let expected_f0 = f64::from(f0) * 2.0f64.powf(7.0 / 12.0);
    let err = (p.hz - expected_f0).abs() / expected_f0;
    assert!(
        err < 0.01,
        "expected G4 ({expected_f0:.2} Hz), got {:.2} Hz (err {:.2}%)",
        p.hz,
        err * 100.0
    );

    // 2. Check spectral envelope: 1 kHz band (index 5) still dominates 2 kHz band (index 6)
    // and 500 Hz band (index 4), proving the formant stayed at ~1000 Hz.
    let bands = rdaw_analysis::spectrum_bands(&mono, SR);
    assert!(
        bands[5] > bands[6] + 4.0,
        "expected 1kHz formant ({:.1} dB) to dominate 2kHz ({:.1} dB); bands={bands:?}",
        bands[5],
        bands[6]
    );
    assert!(
        bands[5] > bands[4] + 3.0,
        "expected 1kHz formant ({:.1} dB) to dominate 500Hz ({:.1} dB); bands={bands:?}",
        bands[5],
        bands[4]
    );
}

#[test]
fn attack_splice_plays_real_attack_then_crossfades_into_body() {
    let model = ResynthModel {
        source_name: "spliced".to_string(),
        f0_hz: 261.6256,
        root_key: 60,
        duration_sec: 0.5,
        partials: vec![ResynthPartial {
            freq_ratio: 1.0,
            gain: 1.0,
            env: vec![0.4, 0.4, 0.4, 0.4],
        }],
        noise_bands: Vec::new(),
        attack_audio: Some("atk1".to_string()),
        attack_ms: 30.0,
        brightness: 0.0,
        decay_stretch: 1.0,
        freeze_sec: None,
        morph_amount: 0.0,
        morph_target: None,
    };

    // Distinctive constant +0.6 pulse for the 30 ms attack blob.
    let atk_len = (0.030 * SR as f32) as usize;
    let atk_buf: Arc<[f32]> = Arc::from(vec![0.6f32; atk_len]);
    let mut audio = AudioBuffers::default();
    audio.insert("atk1".to_string(), atk_buf);

    let project = project_with_resynth(model, 60, 1920);
    let ep = compile_with_audio(&project, SR, &audio);
    let stereo = render_offline(&ep, SR, (SR / 4) as usize, 256);
    let mono: Vec<f32> = stereo
        .chunks_exact(2)
        .map(|c| 0.5 * (c[0] + c[1]))
        .collect();

    // During the first 10 ms (well before crossfade), output should be positive attack transient.
    let early_mean: f32 = mono[10..400].iter().sum::<f32>() / 390.0;
    assert!(
        early_mean > 0.3,
        "expected attack splice in first 10 ms, got mean {early_mean:.3}"
    );

    // After 50 ms, output should be pure pitched C4 body (zero DC, clear pitch).
    let body = &mono[2400..];
    let body_dc: f32 = body.iter().sum::<f32>() / body.len() as f32;
    assert!(
        body_dc.abs() < 0.05,
        "expected zero-DC body, got {body_dc:.3}"
    );
    let p = rdaw_analysis::pitch(body, SR).expect("body pitch");
    assert!((p.hz - 261.6256).abs() < 3.0, "body pitch={:.2}", p.hz);
}

fn render_mono(model: ResynthModel, key: u8, dur_frames: usize) -> Vec<f32> {
    let project = project_with_resynth(model, key, BAR_TICKS);
    let ep = compile_with_audio(&project, SR, &AudioBuffers::default());
    let stereo = render_offline(&ep, SR, dur_frames, 256);
    stereo
        .chunks_exact(2)
        .map(|c| 0.5 * (c[0] + c[1]))
        .collect()
}

fn base_harmonic_model() -> ResynthModel {
    // 8 harmonics of C4 (261.63 Hz) with exponential decay tau = 0.25 s.
    let dur = 1.0f32;
    let n_env = 16usize;
    let partials: Vec<ResynthPartial> = (1..=8)
        .map(|k| {
            let amp0 = 0.5 / (k as f32).powf(0.8);
            let env: Vec<f32> = (0..n_env)
                .map(|i| {
                    let t = (i as f32 / (n_env - 1) as f32) * dur;
                    amp0 * (-t / 0.25).exp()
                })
                .collect();
            ResynthPartial {
                freq_ratio: k as f32,
                gain: 1.0,
                env,
            }
        })
        .collect();
    ResynthModel {
        source_name: "base".to_string(),
        f0_hz: 261.6256,
        root_key: 60,
        duration_sec: dur,
        partials,
        noise_bands: Vec::new(),
        attack_audio: None,
        attack_ms: 0.0,
        brightness: 0.0,
        decay_stretch: 1.0,
        freeze_sec: None,
        morph_amount: 0.0,
        morph_target: None,
    }
}

/// Measure RMS of a slice.
fn rms(x: &[f32]) -> f32 {
    if x.is_empty() {
        return 0.0;
    }
    (x.iter().map(|&s| s * s).sum::<f32>() / x.len() as f32).sqrt()
}

/// Measure exponential decay time constant `tau` from windowed RMS over `[t_lo, t_hi]`.
fn measure_decay_tau(x: &[f32], t_lo: f32, t_hi: f32) -> f32 {
    let win = (0.02 * SR as f32) as usize;
    let mut sx = 0.0f64;
    let mut sy = 0.0f64;
    let mut sxx = 0.0f64;
    let mut sxy = 0.0f64;
    let mut cnt = 0.0f64;
    let mut pos = (t_lo * SR as f32) as usize;
    let end = ((t_hi * SR as f32) as usize).min(x.len().saturating_sub(win));
    while pos < end {
        let r = rms(&x[pos..pos + win]);
        if r > 1e-4 {
            let t = (pos + win / 2) as f64 / f64::from(SR);
            let y = f64::from(r).ln();
            sx += t;
            sy += y;
            sxx += t * t;
            sxy += t * y;
            cnt += 1.0;
        }
        pos += win;
    }
    let slope = (cnt * sxy - sx * sy) / (cnt * sxx - sx * sx);
    (-1.0 / slope) as f32
}

#[test]
fn sculpt_per_partial_gain_changes_partial_energy() {
    let orig = base_harmonic_model();
    let mut boosted = orig.clone();
    // Boost partial 8 (2093 Hz, in the 2 kHz band) by 4x and mute partials 1..7.
    for (i, p) in boosted.partials.iter_mut().enumerate() {
        p.gain = if i == 7 { 3.5 } else { 0.05 };
    }
    let y_orig = render_mono(orig, 60, SR as usize / 2);
    let y_boost = render_mono(boosted, 60, SR as usize / 2);
    let b_orig = rdaw_analysis::spectrum_bands(&y_orig, SR);
    let b_boost = rdaw_analysis::spectrum_bands(&y_boost, SR);
    // 2 kHz band (index 6) vs 250 Hz band (index 3) jumps dramatically.
    let diff_orig = b_orig[6] - b_orig[3];
    let diff_boost = b_boost[6] - b_boost[3];
    assert!(
        diff_boost > diff_orig + 15.0,
        "per-partial gain should boost 2kHz over 250Hz: orig={diff_orig:.1} dB, boost={diff_boost:.1} dB"
    );
}

#[test]
fn sculpt_brightness_tilt_boosts_high_partials() {
    let orig = base_harmonic_model();
    let mut bright = orig.clone();
    bright.brightness = 9.0; // +9 dB/octave
    let y_orig = render_mono(orig, 60, SR as usize / 2);
    let y_bright = render_mono(bright, 60, SR as usize / 2);
    let b_orig = rdaw_analysis::spectrum_bands(&y_orig, SR);
    let b_bright = rdaw_analysis::spectrum_bands(&y_bright, SR);
    // 2 kHz band (3 octaves above 250 Hz) should gain > 12 dB relative to 250 Hz.
    let tilt_orig = b_orig[6] - b_orig[3];
    let tilt_bright = b_bright[6] - b_bright[3];
    assert!(
        tilt_bright > tilt_orig + 12.0,
        "brightness +9 dB/oct should raise 2kHz-250Hz tilt: orig={tilt_orig:.1}, bright={tilt_bright:.1}"
    );
}

#[test]
fn sculpt_decay_stretch_doubles_measured_decay() {
    let orig = base_harmonic_model();
    let mut stretched = orig.clone();
    stretched.decay_stretch = 2.0;

    let y_orig = render_mono(orig, 60, SR as usize);
    let y_stretch = render_mono(stretched, 60, SR as usize);

    let tau_orig = measure_decay_tau(&y_orig, 0.05, 0.55);
    let tau_stretch = measure_decay_tau(&y_stretch, 0.05, 0.90);
    let ratio = tau_stretch / tau_orig;
    assert!(
        (ratio - 2.0).abs() < 0.25,
        "decay_stretch=2.0 should double tau: orig={tau_orig:.3}s, stretch={tau_stretch:.3}s (ratio={ratio:.2})"
    );
}

#[test]
fn sculpt_freeze_holds_spectrum_constant() {
    let orig = base_harmonic_model();
    let mut frozen = orig.clone();
    frozen.freeze_sec = Some(0.05);

    let y_orig = render_mono(orig, 60, SR as usize);
    let y_frozen = render_mono(frozen, 60, SR as usize);

    let early_orig = rms(&y_orig[4800..9600]);
    let late_orig = rms(&y_orig[28800..33600]);
    let early_frozen = rms(&y_frozen[4800..9600]);
    let late_frozen = rms(&y_frozen[28800..33600]);

    assert!(
        late_orig < early_orig * 0.3,
        "unfrozen note should decay: early={early_orig:.3}, late={late_orig:.3}"
    );
    assert!(
        (late_frozen - early_frozen).abs() < early_frozen * 0.1,
        "frozen note should hold steady: early={early_frozen:.3}, late={late_frozen:.3}"
    );
}

#[test]
fn sculpt_morph_blends_toward_second_model() {
    use rdaw_core::ResynthMorphTarget;

    let orig = base_harmonic_model();
    let mut morphed = orig.clone();
    // Target has strong energy at partial 8 (2093 Hz) and near-zero at fundamental.
    let target_partials: Vec<ResynthPartial> = (1..=8)
        .map(|k| ResynthPartial {
            freq_ratio: k as f32,
            gain: 1.0,
            env: vec![if k == 8 { 0.8 } else { 0.02 }; 16],
        })
        .collect();
    morphed.morph_target = Some(Box::new(ResynthMorphTarget {
        source_name: "bright_target".to_string(),
        partials: target_partials,
        noise_bands: Vec::new(),
    }));
    morphed.morph_amount = 0.85;

    let y_orig = render_mono(orig, 60, SR as usize / 2);
    let y_morph = render_mono(morphed, 60, SR as usize / 2);
    let b_orig = rdaw_analysis::spectrum_bands(&y_orig, SR);
    let b_morph = rdaw_analysis::spectrum_bands(&y_morph, SR);
    let ratio_orig = b_orig[6] - b_orig[3];
    let ratio_morph = b_morph[6] - b_morph[3];
    assert!(
        ratio_morph > ratio_orig + 12.0,
        "morph toward bright target should raise 2kHz-250Hz: orig={ratio_orig:.1}, morph={ratio_morph:.1}"
    );
}
