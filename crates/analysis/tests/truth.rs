//! Truth tests: every analyzer runs on a synthesized signal whose
//! correct answer is known analytically, with a stated tolerance.

use rdaw_analysis::{
    bpm, duration, lufs_integrated, onset_strength, onsets, peak_db, peaks, rms_db, silences,
    spectrum_bands, DB_FLOOR,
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

/// Deterministic weyl noise at `amp` linear (−70 dB ≈ 3.16e-4).
fn noise_at(len: usize, amp: f32) -> Vec<f32> {
    (0..len)
        .map(|i| {
            let h = (i as u32).wrapping_mul(2_654_435_761);
            amp * ((h >> 8) as f32 / 8_388_608.0 - 1.0)
        })
        .collect()
}

/// A decaying noise burst added into `x` at sample `t0`: `dur_s`
/// seconds long, exponentially decaying with `tau_s`. `seed`
/// decorrelates the weyl noise between bursts.
fn add_burst(x: &mut [f32], t0: usize, amp: f32, dur_s: f64, tau_s: f64, seed: u32) {
    let dur = (dur_s * f64::from(RATE)) as usize;
    for i in 0..dur {
        if t0 + i >= x.len() {
            break;
        }
        let h = (i as u32).wrapping_mul(747_796_405).wrapping_add(seed);
        let n = (h >> 8) as f32 / 8_388_608.0 - 1.0;
        x[t0 + i] += amp * n * (-(i as f64) / (tau_s * f64::from(RATE))).exp() as f32;
    }
}

/// Min |got − truth| per truth, and every reported onset within
/// `tol` of some truth (no extras). Returns the worst error in ms.
fn check_onsets(got: &[f64], truths: &[f64], tol: f64) -> f64 {
    let mut worst = 0.0f64;
    for &t in truths {
        let err = got.iter().map(|&g| (g - t).abs()).fold(f64::MAX, f64::min);
        worst = worst.max(err);
        assert!(
            err <= tol,
            "no onset within {} ms of {t:.4}s, got {got:?}",
            tol * 1000.0
        );
    }
    for &g in got {
        let err = truths
            .iter()
            .map(|&t| (g - t).abs())
            .fold(f64::MAX, f64::min);
        assert!(err <= tol, "extra onset at {g:.4}s, got {got:?}");
    }
    worst * 1000.0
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

#[test]
fn onsets_click_train_within_5ms() {
    // 5 ms decaying noise bursts at known random-ish times on a
    // −70 dB noise floor: every truth onset matched ±5 ms, no extras.
    let truths = [0.5, 1.113, 1.742, 2.31, 3.077];
    let mut x = noise_at(4 * RATE as usize, 3.16e-4);
    for (i, &t) in truths.iter().enumerate() {
        add_burst(
            &mut x,
            (t * RATE as f64) as usize,
            0.6,
            0.005,
            0.0015,
            i as u32,
        );
    }
    let got = onsets(&x, RATE, 0.5);
    let worst = check_onsets(&got, &truths, 0.005);
    eprintln!(
        "click train: {} onsets, worst error {worst:.2} ms",
        got.len()
    );
}

#[test]
fn onsets_tone_bursts_within_5ms() {
    // 440 Hz bursts (amp 0.4) with 10 ms raised-cosine attacks at
    // known starts, 200 ms long with a 25 ms release, on a −70 dB
    // floor. (A hard cut would itself be a broadband transient.)
    let starts = [0.417, 1.033, 1.891, 2.606];
    let mut x = noise_at((3.4 * RATE as f64) as usize, 3.16e-4);
    for &t in &starts {
        let t0 = (t * RATE as f64) as usize;
        let dur = (0.2 * RATE as f64) as usize;
        let atk = (0.01 * RATE as f64) as usize;
        let rel = (0.025 * RATE as f64) as usize;
        for (i, s) in x[t0..t0 + dur].iter_mut().enumerate() {
            let a = if i < atk {
                0.5 - 0.5 * (PI * i as f32 / atk as f32).cos()
            } else {
                1.0
            };
            let r = if dur - i <= rel {
                0.5 - 0.5 * (PI * (dur - i) as f32 / rel as f32).cos()
            } else {
                1.0
            };
            *s += a * r * 0.4 * (2.0 * PI * 440.0 * i as f32 / RATE as f32).sin();
        }
    }
    let got = onsets(&x, RATE, 0.5);
    let worst = check_onsets(&got, &starts, 0.005);
    eprintln!(
        "tone bursts: {} onsets, worst error {worst:.2} ms",
        got.len()
    );
}

#[test]
fn onsets_drum_like_mix() {
    // Kick-like 60 Hz decaying sines at 0.5 s intervals interleaved
    // with hat-like noise bursts, on a −70 dB floor. ≥95% of truth
    // onsets matched within ±5 ms.
    let kicks = [0.5, 1.0, 1.5, 2.0, 2.5, 3.0];
    let hats = [0.75, 1.25, 1.75, 2.25, 2.75, 3.25];
    let mut x = noise_at((3.9 * RATE as f64) as usize, 3.16e-4);
    for &t in &kicks {
        let t0 = (t * RATE as f64) as usize;
        let dur = (0.25 * RATE as f64) as usize;
        for (i, s) in x[t0..t0 + dur].iter_mut().enumerate() {
            let g = (-(i as f64) / (0.06 * RATE as f64)).exp() as f32;
            *s += g * 0.8 * (2.0 * PI * 60.0 * i as f32 / RATE as f32).sin();
        }
    }
    for (i, &t) in hats.iter().enumerate() {
        add_burst(
            &mut x,
            (t * RATE as f64) as usize,
            0.25,
            0.04,
            0.005,
            100 + i as u32,
        );
    }
    let mut truths: Vec<f64> = kicks.iter().chain(hats.iter()).copied().collect();
    truths.sort_by(f64::total_cmp);
    let got = onsets(&x, RATE, 0.5);
    let matched = truths
        .iter()
        .filter(|&&t| got.iter().any(|&g| (g - t).abs() <= 0.005))
        .count();
    let worst = truths
        .iter()
        .map(|&t| got.iter().map(|&g| (g - t).abs()).fold(f64::MAX, f64::min))
        .fold(0.0f64, f64::max);
    eprintln!(
        "drum mix: {matched}/{} matched, worst error {:.2} ms",
        truths.len(),
        worst * 1000.0
    );
    assert!(
        matched as f64 >= 0.95 * truths.len() as f64,
        "{matched}/{} truth onsets matched, got {got:?}",
        truths.len()
    );
    let extras = got
        .iter()
        .filter(|&&g| truths.iter().all(|&t| (g - t).abs() > 0.005))
        .count();
    assert!(
        extras * 20 <= truths.len(),
        "{extras} extra onsets (>5%), got {got:?}"
    );
}

/// Click track: 5 ms noise bursts every `bpm` interval for `secs`.
fn click_track(bpm: f64, secs: f64) -> Vec<f32> {
    let mut x = noise_at((secs * RATE as f64) as usize, 3.16e-4);
    let mut t = 0.25;
    let mut i = 0u32;
    while t < secs - 0.1 {
        add_burst(&mut x, (t * RATE as f64) as usize, 0.7, 0.005, 0.0015, i);
        t += 60.0 / bpm;
        i += 1;
    }
    x
}

#[test]
fn bpm_click_train_120() {
    let x = click_track(120.0, 9.0);
    let b = bpm(&x, RATE).expect("tempo");
    eprintln!("click 120: got {b:.2} BPM, error {:.2}", (b - 120.0).abs());
    assert!((b - 120.0).abs() <= 1.0, "expected ≈120 BPM, got {b}");
}

#[test]
fn bpm_click_train_93() {
    let x = click_track(93.0, 10.0);
    let b = bpm(&x, RATE).expect("tempo");
    eprintln!("click 93: got {b:.2} BPM, error {:.2}", (b - 93.0).abs());
    assert!((b - 93.0).abs() <= 1.0, "expected ≈93 BPM, got {b}");
}

#[test]
fn bpm_click_train_174_within_1() {
    let x = click_track(174.0, 9.5);
    let b = bpm(&x, RATE).expect("tempo");
    eprintln!("click 174: got {b:.2} BPM, error {:.2}", (b - 174.0).abs());
    assert!((b - 174.0).abs() <= 1.0, "expected ≈174 BPM, got {b}");
}

#[test]
fn bpm_none_on_silence() {
    assert_eq!(bpm(&vec![0.0; 9 * RATE as usize], RATE), None);
    // Too short (< ~4 s) also returns None even with content.
    assert_eq!(bpm(&sine(440.0, 0.5, 1.0, RATE), RATE), None);
    assert_eq!(bpm(&[], RATE), None);
    assert_eq!(bpm(&vec![0.0; RATE as usize], 0), None);
}

#[test]
fn onsets_empty_and_nan_safe() {
    let empty: Vec<f32> = Vec::new();
    let nan = vec![f32::NAN; 10_000];
    let tiny = vec![0.0f32; 10];
    let weird = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.5, -0.5];
    for x in [
        empty.as_slice(),
        nan.as_slice(),
        tiny.as_slice(),
        weird.as_slice(),
    ] {
        let _ = onsets(x, RATE, 0.5);
        let _ = onsets(x, 0, 0.5);
        let _ = onsets(x, RATE, -1.0);
        let _ = onsets(x, RATE, 2.0);
        let _ = onset_strength(x, RATE);
        let _ = onset_strength(x, 0);
        let _ = bpm(x, RATE);
    }
    assert!(onsets(&empty, RATE, 0.5).is_empty());
    assert!(onsets(&nan, RATE, 0.5).is_empty());
    assert!(onset_strength(&empty, RATE).0.is_empty());
    assert!(onset_strength(&empty, 0).1 <= 0.0);
}
