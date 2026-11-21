//! Truth tests: every analyzer runs on a synthesized signal whose
//! correct answer is known analytically, with a stated tolerance.

use rdaw_analysis::{
    duration, lufs_integrated, peak_db, peaks, rms_db, silences, spectrum_bands, DB_FLOOR,
};
use std::f32::consts::PI;

const RATE: u32 = 48_000;

/// `secs` of a `freq` Hz sine at `amp` (linear, 1.0 = 0 dBFS).
fn sine(freq: f64, amp: f64, secs: f64, rate: u32) -> Vec<f32> {
    (0..(secs * f64::from(rate)) as usize)
        .map(|i| {
            (amp * (2.0 * std::f64::consts::PI * freq * i as f64 / f64::from(rate)).sin()) as f32
        })
        .collect()
}

/// Deterministic noise at −80 dBFS (a weyl sequence — good enough
/// spectral flatness for a −80 dB floor under a −60 dB gate).
fn noise_floor(len: usize) -> Vec<f32> {
    (0..len)
        .map(|i| {
            let h = (i as u32).wrapping_mul(2_654_435_761);
            1e-4 * ((h >> 8) as f32 / 8_388_608.0 - 1.0)
        })
        .collect()
}

#[test]
fn lufs_sine_1k_minus20_reads_minus23() {
    let x = sine(1000.0, 0.1, 3.0, RATE);
    let lufs = lufs_integrated(&x, RATE);
    assert!(
        (lufs - -23.01).abs() <= 0.5,
        "expected ≈ −23.01 LUFS, got {lufs}"
    );
}

#[test]
fn lufs_gates_silence() {
    // Half tone, half silence: the silent blocks gate out and the
    // reading stays at the tone's loudness.
    let mut x = sine(1000.0, 0.1, 5.0, RATE);
    x.resize(x.len() + 5 * RATE as usize, 0.0);
    let lufs = lufs_integrated(&x, RATE);
    assert!(
        (lufs - -23.01).abs() <= 0.5,
        "gated silence should still read ≈ −23.01 LUFS, got {lufs}"
    );
}

#[test]
fn lufs_48k_and_44k1_agree() {
    let l48 = lufs_integrated(&sine(1000.0, 0.1, 3.0, 48_000), 48_000);
    let l44 = lufs_integrated(&sine(1000.0, 0.1, 3.0, 44_100), 44_100);
    assert!(
        (l48 - l44).abs() <= 0.2,
        "48 kHz reads {l48}, 44.1 kHz reads {l44}"
    );
}

#[test]
fn peak_db_and_rms_db_sine() {
    // amp 0.5 sine: peak −6.02 dBFS, RMS −9.03 dBFS.
    let x = sine(1000.0, 0.5, 3.0, RATE);
    let peak = peak_db(&x);
    let rms = rms_db(&x);
    assert!((peak - -6.02).abs() <= 0.05, "peak {peak} != −6.02");
    assert!((rms - -9.03).abs() <= 0.05, "rms {rms} != −9.03");
}

#[test]
fn silences_tone_burst_edges_within_5ms() {
    // Three 440 Hz bursts (amp 0.5) over a −80 dB noise floor, with
    // ~1 s gaps at deliberately non-hop-aligned sample offsets.
    // Windows are 480 samples, hop 120.
    let bursts = [
        (47_987usize, 96_011usize),
        (144_029, 192_053),
        (240_071, 288_013),
    ];
    let len = 288_013 + 48_000;
    let mut x = noise_floor(len);
    for &(lo, hi) in &bursts {
        for (i, s) in x[lo..hi].iter_mut().enumerate() {
            *s = 0.5 * (2.0 * PI * 440.0 * i as f32 / RATE as f32).sin();
        }
    }

    let regions = silences(&x, RATE, -60.0, 100.0);
    let expect = [
        (0.0, 47_987.0 / RATE as f64),
        (96_011.0 / RATE as f64, 144_029.0 / RATE as f64),
        (192_053.0 / RATE as f64, 240_071.0 / RATE as f64),
        (288_013.0 / RATE as f64, len as f64 / RATE as f64),
    ];
    assert_eq!(regions.len(), expect.len(), "got {regions:?}");
    for (got, &(e0, e1)) in regions.iter().zip(expect.iter()) {
        assert!(
            (got.0 - e0).abs() <= 0.005 && (got.1 - e1).abs() <= 0.005,
            "region {got:?} not within ±5 ms of ({e0}, {e1})"
        );
    }
}

#[test]
fn silences_min_length_respected() {
    // Two gaps — 150 ms and 600 ms — between tones; only the long one
    // qualifies at min_silence = 300 ms.
    let secs = |s: f64| (s * RATE as f64) as usize;
    let mut x = vec![0.0f32; secs(3.5)];
    for (lo_s, hi_s) in [(0.0, 1.0), (1.15, 2.0), (2.6, 3.5)] {
        for (i, s) in x[secs(lo_s)..secs(hi_s)].iter_mut().enumerate() {
            *s = 0.5 * (2.0 * PI * 440.0 * i as f32 / RATE as f32).sin();
        }
    }

    let regions = silences(&x, RATE, -60.0, 300.0);
    assert_eq!(regions.len(), 1, "got {regions:?}");
    let (t0, t1) = regions[0];
    assert!((t0 - 2.0).abs() <= 0.005, "start {t0}");
    assert!((t1 - 2.6).abs() <= 0.005, "end {t1}");

    // At 100 ms both gaps qualify.
    assert_eq!(silences(&x, RATE, -60.0, 100.0).len(), 2);
}

#[test]
fn bands_sine_1k_peaks_in_1k_band() {
    let x = sine(1000.0, 0.5, 2.0, RATE);
    let bands = spectrum_bands(&x, RATE);
    let argmax = bands
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .map(|(i, _)| i)
        .unwrap_or(usize::MAX);
    assert_eq!(argmax, 5, "1 kHz sine should peak in band 5, got {bands:?}");
    // And it peaks at its own RMS level (amp 0.5 → −9.03 dB).
    assert!((bands[5] - -9.03).abs() <= 0.5, "band energy {bands:?}");
}

#[test]
fn analysis_never_panics_on_empty_and_nan() {
    let empty: Vec<f32> = Vec::new();
    let nan = vec![f32::NAN; 1_000];
    let tiny = vec![0.0f32; 10];
    let weird = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.5, -0.5];
    for x in [
        empty.as_slice(),
        nan.as_slice(),
        tiny.as_slice(),
        weird.as_slice(),
    ] {
        let _ = peak_db(x);
        let _ = rms_db(x);
        let _ = peaks(x, 0);
        let _ = peaks(x, 512);
        let _ = duration(x.len(), 0);
        let _ = duration(x.len(), RATE);
        let _ = lufs_integrated(x, RATE);
        let _ = lufs_integrated(x, 0);
        let _ = lufs_integrated(x, 1);
        let _ = silences(x, RATE, -60.0, 100.0);
        let _ = silences(x, 0, -60.0, 100.0);
        let _ = silences(x, RATE, 20.0, -5.0);
        let _ = spectrum_bands(x, RATE);
        let _ = spectrum_bands(x, 8_000);
    }
    assert_eq!(peak_db(&empty), DB_FLOOR);
    assert_eq!(rms_db(&nan), DB_FLOOR);
    assert_eq!(lufs_integrated(&empty, RATE), DB_FLOOR);
    assert_eq!(lufs_integrated(&nan, RATE), DB_FLOOR);
    assert_eq!(peaks(&empty, 8), vec![(0.0, 0.0); 8]);
    assert!(silences(&empty, RATE, -60.0, 0.0).is_empty());
    assert!(spectrum_bands(&empty, RATE).iter().all(|&b| b == DB_FLOOR));
}
