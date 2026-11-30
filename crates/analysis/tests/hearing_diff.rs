//! Pure-DSP validation tests for before/after perceptual edit diff
//! (`rdaw_analysis::analyze_audio_diff`).

use std::f64::consts::TAU;

use rdaw_analysis::{
    analyze_audio_diff, AudibilityTier, AuditoryConfig, AuditoryModel, FreqRegion,
};

const RATE: u32 = 48_000;

/// Synthesize a deterministic stereo pink-ish broadband signal (rich harmonic
/// stack across 60 Hz .. 8 kHz) lasting `secs` seconds.
fn broadband_stereo(secs: f64, gain: f64, low_mid_boost_lin: f64, invert: bool) -> Vec<f32> {
    let frames = (secs * f64::from(RATE)) as usize;
    let freqs: &[(f64, f64)] = &[
        (75.0, 0.20),
        (140.0, 0.16),
        (260.0, 0.14),
        (380.0, 0.12),
        (720.0, 0.11),
        (1350.0, 0.10),
        (2700.0, 0.08),
        (5400.0, 0.06),
        (9200.0, 0.04),
    ];
    let sign = if invert { -1.0 } else { 1.0 };
    let mut out = vec![0.0f32; frames * 2];
    for i in 0..frames {
        let t = i as f64 / f64::from(RATE);
        let mut s = 0.0;
        for &(f, amp) in freqs {
            let boost = if (150.0..=450.0).contains(&f) {
                low_mid_boost_lin
            } else {
                1.0
            };
            s += amp * boost * (TAU * f * t).sin();
        }
        let v = (s * gain * sign) as f32;
        out[i * 2] = v;
        out[i * 2 + 1] = v;
    }
    out
}

/// Synthesize a simple 2-second 120 BPM percussive pulse (kick on 0, 0.5, 1.0, 1.5s;
/// snare on 0.5 + snare_shift_ms, 1.5 + snare_shift_ms).
fn percussive_loop(snare_shift_ms: f64) -> Vec<f32> {
    let secs = 2.0;
    let frames = (secs * f64::from(RATE)) as usize;
    let mut out = vec![0.0f32; frames * 2];
    let rate_f = f64::from(RATE);

    // Kicks at 0.0, 0.5, 1.0, 1.5 s (80 Hz damped sine).
    for &t0 in &[0.0, 0.5, 1.0, 1.5] {
        let s0 = (t0 * rate_f) as usize;
        for j in 0..(RATE as usize / 6) {
            let idx = s0 + j;
            if idx >= frames {
                break;
            }
            let dt = j as f64 / rate_f;
            let env = (-dt / 0.035).exp();
            let v = (0.35 * env * (TAU * 80.0 * dt).sin()) as f32;
            out[idx * 2] += v;
            out[idx * 2 + 1] += v;
        }
    }

    // Snares at 0.5, 1.5 s + shift (bright 220 Hz body + 1800/3400 Hz snap).
    let shift_s = snare_shift_ms / 1000.0;
    for &t0 in &[0.5, 1.5] {
        let s0 = ((t0 + shift_s).max(0.0) * rate_f) as usize;
        for j in 0..(RATE as usize / 8) {
            let idx = s0 + j;
            if idx >= frames {
                break;
            }
            let dt = j as f64 / rate_f;
            let env = (-dt / 0.025).exp();
            let v = (0.28
                * env
                * (0.5 * (TAU * 220.0 * dt).sin()
                    + 0.35 * (TAU * 1800.0 * dt).sin()
                    + 0.25 * (TAU * 3400.0 * dt).sin())) as f32;
            out[idx * 2] += v;
            out[idx * 2 + 1] += v;
        }
    }
    out
}

#[test]
fn identical_and_polarity_inverted_renders_are_imperceptible() {
    let model = AuditoryModel::new(RATE, AuditoryConfig::default());
    let a = broadband_stereo(1.0, 0.4, 1.0, false);

    let same = analyze_audio_diff(&model, &a, &a, RATE);
    assert!(!same.audible);
    assert_eq!(same.overall_tier, AudibilityTier::Imperceptible);
    assert!(same.overall_audibility_ratio < 0.01);
    assert!(same.level_delta_db.abs() < 1e-4);

    // Global 180-degree polarity flip is perceptually identical to humans.
    let flipped = broadband_stereo(1.0, 0.4, 1.0, true);
    let flip_diff = analyze_audio_diff(&model, &a, &flipped, RATE);
    assert!(
        !flip_diff.audible && flip_diff.overall_tier == AudibilityTier::Imperceptible,
        "global polarity flip must be imperceptible, got ratio={:.3} tier={:?}",
        flip_diff.overall_audibility_ratio,
        flip_diff.overall_tier
    );
}

#[test]
fn pure_gain_shift_separates_level_from_loudness_matched_timbre() {
    let model = AuditoryModel::new(RATE, AuditoryConfig::default());
    let before = broadband_stereo(1.0, 0.3, 1.0, false);

    // Sub-JND placebo gain (+0.2 dB) -> imperceptible overall.
    let tiny = broadband_stereo(1.0, 0.3 * 10f64.powf(0.2 / 20.0), 1.0, false);
    let r_tiny = analyze_audio_diff(&model, &before, &tiny, RATE);
    assert!(
        !r_tiny.audible && r_tiny.overall_tier == AudibilityTier::Imperceptible,
        "0.2 dB gain should be imperceptible, got ratio={:.3}",
        r_tiny.overall_audibility_ratio
    );

    // Clear +3.0 dB gain -> level is obvious, but loudness-matched timbre is unchanged.
    let loud = broadband_stereo(1.0, 0.3 * 10f64.powf(3.0 / 20.0), 1.0, false);
    let r_loud = analyze_audio_diff(&model, &before, &loud, RATE);
    assert!(r_loud.audible);
    assert!((r_loud.level_delta_db - 3.0).abs() < 0.05);
    assert_eq!(r_loud.level_tier, AudibilityTier::Obvious);
    assert_eq!(
        r_loud.spectral_tier,
        AudibilityTier::Imperceptible,
        "loudness-matched spectral diff on pure gain should be imperceptible, got {:.2} dB",
        r_loud.erb_rms_diff_db
    );
    assert_eq!(
        r_loud.diff_tier,
        AudibilityTier::Imperceptible,
        "loudness-matched specific-loudness diff on pure gain should be imperceptible, got {:.2}%",
        r_loud.diff_mean_pct
    );
}

#[test]
fn low_mid_spectral_change_tracks_magnitude_and_region() {
    let model = AuditoryModel::new(RATE, AuditoryConfig::default());
    let before = broadband_stereo(1.0, 0.35, 1.0, false);

    // Tiny +0.25 dB low-mid nudge -> imperceptible.
    let tiny_eq = broadband_stereo(1.0, 0.35, 10f64.powf(0.25 / 20.0), false);
    let r_tiny = analyze_audio_diff(&model, &before, &tiny_eq, RATE);
    assert!(
        !r_tiny.audible && r_tiny.overall_tier == AudibilityTier::Imperceptible,
        "0.25 dB low-mid nudge should be imperceptible, got ratio={:.3}",
        r_tiny.overall_audibility_ratio
    );

    // Clear +5.0 dB low-mid boost -> audible, top region = LowMid.
    let big_eq = broadband_stereo(1.0, 0.35, 10f64.powf(5.0 / 20.0), false);
    let r_big = analyze_audio_diff(&model, &before, &big_eq, RATE);
    assert!(
        r_big.audible && r_big.spectral_audibility_ratio >= 1.0,
        "5 dB low-mid boost must be audible, got spectral_ratio={:.2} region={:?}",
        r_big.spectral_audibility_ratio,
        r_big.top_changed_region
    );
    assert_eq!(r_big.top_changed_region, Some(FreqRegion::LowMid));
    assert!(r_big.max_region_delta_db > 2.0);
}

#[test]
fn localized_snare_timing_shift_scales_from_imperceptible_to_audible() {
    let model = AuditoryModel::new(RATE, AuditoryConfig::default());
    let on_grid = percussive_loop(0.0);
    let tiny_shift = percussive_loop(0.5);
    let late_snare = percussive_loop(20.0);

    let r_tiny = analyze_audio_diff(&model, &on_grid, &tiny_shift, RATE);
    let r_late = analyze_audio_diff(&model, &on_grid, &late_snare, RATE);

    assert!(
        !r_tiny.audible,
        "0.5 ms snare shift should not be audible, got ratio={:.2} (p95={:.1}%)",
        r_tiny.overall_audibility_ratio, r_tiny.diff_p95_pct
    );
    assert!(
        r_late.audible && r_late.diff_audibility_ratio >= 1.0,
        "20 ms snare shift must be audible, got ratio={:.2} (p95={:.1}%)",
        r_late.diff_audibility_ratio,
        r_late.diff_p95_pct
    );
    assert!(r_late.diff_p95_pct > r_tiny.diff_p95_pct * 3.0);
}

#[test]
fn empty_and_silence_inputs_never_panic() {
    let model = AuditoryModel::new(RATE, AuditoryConfig::default());
    let empty = analyze_audio_diff(&model, &[], &[], RATE);
    assert!(!empty.audible);

    let silence = vec![0.0f32; RATE as usize * 2];
    let audio = broadband_stereo(1.0, 0.35, 1.0, false);
    let s2a = analyze_audio_diff(&model, &silence, &audio, RATE);
    assert!(s2a.audible);
    assert_eq!(s2a.overall_tier, AudibilityTier::Obvious);
}
