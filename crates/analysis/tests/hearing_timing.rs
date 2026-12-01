//! Unit tests for Gammatone P-center microtiming, flams, and stereo LUFS.

use rdaw_analysis::{
    analyze_stem_timing, detect_flams, lufs_integrated, lufs_integrated_stereo, timing_jnd_ms,
    true_peak_db_stereo, AudibilityTier, ExpectedHit, GammatoneBank, TimingPattern,
};
use std::f64::consts::PI;

const SR: u32 = 48_000;

/// Synthesize a deterministic broadband snare-like burst (200 Hz body +
/// band-limited noise burst) with configurable attack ramp (`attack_ms`) and
/// optional leading silence (`pre_silence_ms`).
fn synth_snare(rate: u32, pre_silence_ms: f64, attack_ms: f64, len_ms: f64) -> Vec<f32> {
    let n_total = ((len_ms / 1000.0) * f64::from(rate)).round() as usize;
    let n_pre = ((pre_silence_ms / 1000.0) * f64::from(rate)).round() as usize;
    let n_att = ((attack_ms / 1000.0) * f64::from(rate)).round().max(1.0) as usize;
    let mut out = vec![0.0f32; n_total + n_pre];
    let mut state: u64 = 0x5EED_1234_ABCD_9876;
    for i in 0..n_total {
        let t = i as f64 / f64::from(rate);
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        let noise = ((state >> 33) as f64 / (1u64 << 31) as f64) * 2.0 - 1.0;
        let body = (2.0 * PI * 195.0 * t).sin() * (-t * 28.0).exp();
        let snap = noise * (-t * 35.0).exp();
        let env = if i < n_att {
            i as f64 / n_att as f64
        } else {
            1.0
        };
        out[n_pre + i] = ((0.45 * body + 0.55 * snap) * env) as f32;
    }
    out
}

fn place_hits(hits_sec: &[f64], sample: &[f32], rate: u32, total_sec: f64) -> Vec<f32> {
    let mut buf = vec![0.0f32; (total_sec * f64::from(rate)).ceil() as usize];
    for &t in hits_sec {
        let s0 = (t * f64::from(rate)).round() as usize;
        for (i, &v) in sample.iter().enumerate() {
            if s0 + i < buf.len() {
                buf[s0 + i] += v;
            }
        }
    }
    buf
}

#[test]
fn impulse_zero_calibration_is_exact() {
    let bank = GammatoneBank::new(SR);
    let mut buf = vec![0.0f32; SR as usize];
    let t0 = 0.500;
    let idx = (t0 * f64::from(SR)).round() as usize;
    buf[idx] = 1.0;
    let (phys, pat) = bank.measure_hit(&buf, t0, 0.05, 0.05).unwrap();
    assert!(
        ((phys - t0) * 1000.0).abs() < 0.3,
        "physical onset error = {:.3} ms",
        (phys - t0) * 1000.0
    );
    assert!(
        ((pat - t0) * 1000.0).abs() < 0.3,
        "PAT error = {:.3} ms",
        (pat - t0) * 1000.0
    );
}

#[test]
fn planted_midi_delays_track_within_one_ms() {
    let snare = synth_snare(SR, 0.0, 0.5, 160.0);
    // 4 snare hits on beats 2 & 4 over 2 bars at 90 BPM (beat = 2/3 s).
    let beat = 60.0 / 90.0;
    let grids = [1.0 * beat, 3.0 * beat, 5.0 * beat, 7.0 * beat];
    let ioi_ms = 250.0; // 8th/16th groove pulse reference -> JND ~ 6.25 ms

    // Baseline zero-shift intrinsic attack of this crisp snare should be tiny.
    let base_buf = place_hits(&grids, &snare, SR, 6.0);
    let base_exp: Vec<ExpectedHit> = grids
        .iter()
        .enumerate()
        .map(|(i, &g)| ExpectedHit {
            event_sec: g,
            grid_sec: g,
            swing_ms: 0.0,
            tick: (i as u64 * 2 + 1) * 960,
        })
        .collect();
    let base = analyze_stem_timing(&base_buf, SR, &base_exp, ioi_ms);
    assert!(
        base.mean_offset_ms.abs() < 2.5,
        "crisp zero-shift snare intrinsic PAT should be < 2.5 ms, got {:.2}",
        base.mean_offset_ms
    );
    assert_eq!(base.tier, AudibilityTier::Imperceptible);

    // Planted shifts from -25 ms to +40 ms must track linearly with < 1.0 ms error
    // relative to the crisp snare's zero-shift baseline.
    for &shift_ms in &[
        -25.0, -12.0, -6.0, -3.0, 0.0, 3.0, 6.0, 10.0, 15.0, 22.0, 35.0,
    ] {
        let shifted: Vec<f64> = grids.iter().map(|&g| g + shift_ms / 1000.0).collect();
        let buf = place_hits(&shifted, &snare, SR, 6.0);
        let exp: Vec<ExpectedHit> = grids
            .iter()
            .zip(&shifted)
            .enumerate()
            .map(|(i, (&g, &ev))| ExpectedHit {
                event_sec: ev,
                grid_sec: g,
                swing_ms: 0.0,
                tick: (i as u64 * 2 + 1) * 960,
            })
            .collect();
        let rep = analyze_stem_timing(&buf, SR, &exp, ioi_ms);
        assert_eq!(rep.hits.len(), 4);
        let measured_delta = rep.mean_offset_ms - base.mean_offset_ms;
        assert!(
            (measured_delta - shift_ms).abs() < 0.75,
            "shift={shift_ms} ms: measured={measured_delta:.2} ms (err={:.2})",
            (measured_delta - shift_ms).abs()
        );
        if shift_ms.abs() >= 15.0 {
            assert!(
                matches!(rep.tier, AudibilityTier::Clear | AudibilityTier::Obvious),
                "shift={shift_ms} ms should be clear/obvious, got {:?}",
                rep.tier
            );
            assert_eq!(rep.pattern, TimingPattern::ConsistentOffset);
        }
    }
}

#[test]
fn acoustic_only_lag_detected_even_when_midi_is_on_grid() {
    let grids = [0.5, 1.5, 2.5, 3.5]; // 120 BPM beats 2 & 4
    let exp: Vec<ExpectedHit> = grids
        .iter()
        .enumerate()
        .map(|(i, &g)| ExpectedHit {
            event_sec: g, // MIDI strictly on grid!
            grid_sec: g,
            swing_ms: 0.0,
            tick: (i as u64 * 2 + 1) * 960,
        })
        .collect();

    // Case 1: 18 ms leading silence inside the snare sample.
    let pre_silent = synth_snare(SR, 18.0, 0.5, 160.0);
    let buf1 = place_hits(&grids, &pre_silent, SR, 4.5);
    let rep1 = analyze_stem_timing(&buf1, SR, &exp, 125.0);
    assert!(
        rep1.mean_midi_ms.abs() < 1e-6,
        "MIDI offset must stay 0.0 ms"
    );
    assert!(
        (rep1.mean_physical_lag_ms - 18.0).abs() < 1.5,
        "leading silence should move physical onset by ~18 ms, got {:.2}",
        rep1.mean_physical_lag_ms
    );
    assert!(
        (rep1.mean_acoustic_ms - 18.0).abs() < 2.0,
        "leading silence should move PAT by ~18 ms, got {:.2}",
        rep1.mean_acoustic_ms
    );
    assert_eq!(rep1.tier, AudibilityTier::Obvious);

    // Case 2: 0 ms leading silence, 30 ms soft attack ramp — physical onset stays
    // near 0 ms while P-center lags ~10–18 ms behind the grid!
    let soft_attack = synth_snare(SR, 0.0, 30.0, 180.0);
    let buf2 = place_hits(&grids, &soft_attack, SR, 4.5);
    let rep2 = analyze_stem_timing(&buf2, SR, &exp, 125.0);
    assert!(
        rep2.mean_physical_lag_ms < 5.0,
        "soft attack physical onset stays early, got {:.2} ms",
        rep2.mean_physical_lag_ms
    );
    // Half loudness of this decaying 30 ms ramp is reached ~5 ms in.
    assert!(
        rep2.mean_acoustic_ms > rep2.mean_physical_lag_ms + 2.0 && rep2.mean_acoustic_ms < 22.0,
        "soft attack PAT should lag noticeably behind physical onset, got {:.2} ms",
        rep2.mean_acoustic_ms
    );
}

#[test]
fn flams_suppress_sub_fusion_and_catch_audible_asynchrony() {
    let snare = synth_snare(SR, 0.0, 0.5, 120.0);
    let grids = [0.5, 1.5];
    let buf_a = place_hits(&grids, &snare, SR, 2.5);
    let buf_tight = place_hits(&[0.502, 1.502], &snare, SR, 2.5); // 2 ms -> fuses
    let buf_flam = place_hits(&[0.520, 1.520], &snare, SR, 2.5); // 20 ms -> flam

    let make_exp = |times: &[f64]| -> Vec<ExpectedHit> {
        grids
            .iter()
            .zip(times)
            .map(|(&g, &e)| ExpectedHit {
                event_sec: e,
                grid_sec: g,
                swing_ms: 0.0,
                tick: (g * 1920.0) as u64,
            })
            .collect()
    };
    let ra = analyze_stem_timing(&buf_a, SR, &make_exp(&grids), 250.0);
    let rt = analyze_stem_timing(&buf_tight, SR, &make_exp(&[0.502, 1.502]), 250.0);
    let rf = analyze_stem_timing(&buf_flam, SR, &make_exp(&[0.520, 1.520]), 250.0);

    let flams_tight = detect_flams(&[("kick", &ra.hits), ("clap", &rt.hits)]);
    assert!(
        flams_tight.is_empty(),
        "2 ms offset must fuse and not report a flam: {flams_tight:?}"
    );

    let flams_wide = detect_flams(&[("kick", &ra.hits), ("clap", &rf.hits)]);
    assert_eq!(flams_wide.len(), 2);
    assert!((flams_wide[0].delta_ms - 20.0).abs() < 1.0);
    assert_eq!(flams_wide[0].tier, AudibilityTier::Clear);
}

#[test]
fn timing_jnd_matches_friberg_sundberg() {
    assert!((timing_jnd_ms(125.0) - 6.0).abs() < 1e-9);
    assert!((timing_jnd_ms(240.0) - 6.0).abs() < 1e-9);
    assert!((timing_jnd_ms(500.0) - 12.5).abs() < 1e-9);
}

#[test]
fn stereo_lufs_and_true_peak_are_calibrated() {
    // 1 kHz sine at -20 dBFS in BOTH L and R channels:
    // Mono LUFS = -23.01; stereo sums z_L + z_R -> +3.01 dB -> -20.00 LUFS!
    let n = SR as usize;
    let amp = 10f64.powf(-20.0 / 20.0);
    let mut mono = Vec::with_capacity(n);
    let mut stereo = Vec::with_capacity(n * 2);
    for i in 0..n {
        let s = (amp * (2.0 * PI * 1000.0 * i as f64 / f64::from(SR)).sin()) as f32;
        mono.push(s);
        stereo.push(s);
        stereo.push(s);
    }
    let l_mono = lufs_integrated(&mono, SR);
    let l_stereo = lufs_integrated_stereo(&stereo, SR);
    assert!(
        (l_stereo - (l_mono + 3.01)).abs() < 0.05,
        "dual-mono stereo LUFS ({l_stereo}) should be mono ({l_mono}) + 3.01 LU"
    );
    let tp = true_peak_db_stereo(&stereo);
    assert!(
        (tp - (-20.0)).abs() < 0.05,
        "1 kHz -20 dBFS sine true peak should be ~-20.0 dBTP, got {tp}"
    );
}
