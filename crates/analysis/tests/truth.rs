//! Truth tests: every analyzer runs on a synthesized signal whose
//! correct answer is known analytically, with a stated tolerance.

use rdaw_analysis::{
    bpm, duration, key, lufs_integrated, onset_strength, onsets, peak_db, peaks, pitch,
    pitch_track, rms_db, silences, spectrum_bands, DB_FLOOR,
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
        let _ = pitch(x, RATE);
        let _ = pitch(x, 0);
        let _ = pitch_track(x, RATE);
        let _ = pitch_track(x, 0);
        let _ = key(x, RATE);
        let _ = key(x, 0);
    }
    assert_eq!(peak_db(&empty), DB_FLOOR);
    assert_eq!(rms_db(&nan), DB_FLOOR);
    assert_eq!(lufs_integrated(&empty, RATE), DB_FLOOR);
    assert_eq!(lufs_integrated(&nan, RATE), DB_FLOOR);
    assert_eq!(peaks(&empty, 8), vec![(0.0, 0.0); 8]);
    assert!(silences(&empty, RATE, -60.0, 0.0).is_empty());
    assert!(spectrum_bands(&empty, RATE).iter().all(|&b| b == DB_FLOOR));
    assert!(pitch(&empty, RATE).is_none());
    assert!(pitch(&nan, RATE).is_none());
    assert!(pitch_track(&empty, RATE).is_empty());
    assert!(key(&empty, RATE).is_none());
    assert!(key(&nan, RATE).is_none());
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

#[test]
fn onsets_prefers_stronger_peak_inside_gap() {
    // Stem-bleed scenario (the hero4 failure): a faint pre-echo
    // 25 ms ahead of the real hit. Both flux peaks fall inside the
    // ~30 ms gap — the stronger one (the real hit) must win, so the
    // onset lands at 1.000 s, not 0.975 s. Both events are click
    // transients: a kick's flux peak is its attack click — a
    // sustained tail would only add spectral-leakage jitter that
    // reads as spurious micro-onsets.
    let secs = |s: f64| (s * RATE as f64) as usize;
    let mut x = vec![0.0f32; 2 * RATE as usize];
    add_burst(&mut x, secs(0.975), 0.08, 0.008, 0.0025, 7);
    add_burst(&mut x, secs(1.0), 0.8, 0.005, 0.0015, 13);
    add_burst(&mut x, secs(1.5), 0.6, 0.005, 0.0015, 21);

    for &sens in &[0.5f32, 0.1] {
        let got = onsets(&x, RATE, sens);
        eprintln!("gap pick (sens {sens}): {got:?}");
        let near: Vec<f64> = got
            .iter()
            .copied()
            .filter(|&t| (0.95..=1.05).contains(&t))
            .collect();
        assert_eq!(near.len(), 1, "sens {sens}: onsets {got:?}");
        assert!(
            (near[0] - 1.0).abs() <= 0.005,
            "sens {sens}: onset {} not within 5 ms of 1.000 s",
            near[0]
        );
        assert!(
            got.iter().any(|&t| (t - 1.5).abs() <= 0.005),
            "sens {sens}: no onset within 5 ms of 1.5 s, got {got:?}"
        );
        assert_eq!(got.len(), 2, "sens {sens}: extra onsets {got:?}");
    }
}

#[test]
fn onsets_gap_still_dedups_equal_hits() {
    // Two equal-strength hits 20 ms apart still merge inside the
    // ~30 ms gap: exactly one onset, at either hit's position.
    let secs = |s: f64| (s * RATE as f64) as usize;
    let mut x = vec![0.0f32; 2 * RATE as usize];
    add_burst(&mut x, secs(1.0), 0.5, 0.003, 0.0008, 3);
    add_burst(&mut x, secs(1.02), 0.5, 0.003, 0.0008, 4);

    for &sens in &[0.5f32, 0.1] {
        let got = onsets(&x, RATE, sens);
        eprintln!("dedup (sens {sens}): {got:?}");
        assert_eq!(got.len(), 1, "sens {sens}: onsets {got:?}");
        assert!(
            (0.995..=1.03).contains(&got[0]),
            "sens {sens}: onset {} outside the merged-hit range",
            got[0]
        );
    }
}

#[test]
fn onsets_keeps_kick_attack_not_body() {
    // A rendered-kick-like hit at 0.5 s: hard attack, 60 Hz body
    // decaying with tau 60 ms, peak 0.8, on a −70 dB floor. The
    // body's flux peak arrives a few ms after the attack's, but its
    // energy is well under 4× the attack window's — the single onset
    // must stay within 5 ms of the attack.
    let secs = |s: f64| (s * RATE as f64) as usize;
    let mut x = noise_at(2 * RATE as usize, 3.16e-4);
    let t0 = secs(0.5);
    let dur = secs(0.25);
    for (i, s) in x[t0..t0 + dur].iter_mut().enumerate() {
        let g = (-(i as f64) / (0.06 * RATE as f64)).exp() as f32;
        *s += g * 0.8 * (2.0 * PI * 60.0 * i as f32 / RATE as f32).sin();
    }

    for &sens in &[0.5f32, 0.1] {
        let got = onsets(&x, RATE, sens);
        eprintln!("kick attack (sens {sens}): {got:?}");
        let near: Vec<f64> = got
            .iter()
            .copied()
            .filter(|&t| (t - 0.5).abs() <= 0.005)
            .collect();
        assert_eq!(near.len(), 1, "sens {sens}: onsets {got:?}");
    }
}

/// The actual Demucs drum stem from the hero4 scripted plan (16 hits
/// at 0.25 + 0.5·k s, 44.1 kHz stereo float). Demucs pre-echo sits
/// 20–30 ms ahead of the kicks; markers must land on the real hits.
#[test]
fn onsets_on_hero4_drum_stem() {
    let dir = std::env::var_os("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join(".local/share")
        });
    let path = dir.join("ramiwebdaw/fixtures/hero4-drums-stem.wav");
    let Ok(reader) = hound::WavReader::open(&path) else {
        eprintln!(
            "warning: skipping onsets_on_hero4_drum_stem: fixture missing at {}",
            path.display()
        );
        return;
    };
    let spec = reader.spec();
    let ch = spec.channels.max(1) as usize;
    let rate = spec.sample_rate;
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader
            .into_samples::<f32>()
            .collect::<Result<_, _>>()
            .expect("float samples"),
        hound::SampleFormat::Int => {
            let scale = (1u64 << spec.bits_per_sample.saturating_sub(1).min(31)) as f32;
            reader
                .into_samples::<i32>()
                .collect::<Result<Vec<i32>, _>>()
                .expect("int samples")
                .into_iter()
                .map(|s| s as f32 / scale)
                .collect()
        }
    };
    let x: Vec<f32> = samples
        .chunks(ch)
        .map(|c| c.iter().sum::<f32>() / ch as f32)
        .collect();

    let got = onsets(&x, rate, 0.1);
    eprintln!("hero4 stem: {} onsets: {got:?}", got.len());
    let hits: Vec<f64> = (0..16).map(|k| 0.25 + 0.5 * f64::from(k)).collect();
    for &t in &hits {
        let err = got.iter().map(|&g| (g - t).abs()).fold(f64::MAX, f64::min);
        assert!(
            err <= 0.010,
            "no onset within 10 ms of hit at {t:.3}s, got {got:?}"
        );
    }
    let real: Vec<f64> = got.iter().copied().filter(|&g| g > 0.01).collect();
    assert_eq!(real.len(), 16, "expected 16 onsets, got {got:?}");
    for &g in &real {
        let err = hits.iter().map(|&t| (g - t).abs()).fold(f64::MAX, f64::min);
        assert!(err <= 0.010, "extra onset at {g:.4}s, got {got:?}");
    }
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
fn bpm_click_train_75() {
    let x = click_track(75.0, 10.0);
    let b = bpm(&x, RATE).expect("tempo");
    eprintln!("click 75: got {b:.2} BPM, error {:.2}", (b - 75.0).abs());
    assert!((b - 75.0).abs() <= 1.0, "expected ≈75 BPM, got {b}");
}

#[test]
fn bpm_drum_groove_75_with_eighth_hats_not_doubled() {
    // 75 BPM groove: strong hits on every quarter note (0.8 s) plus
    // lighter eighth-note hi-hat subdivisions (0.4 s = 150 BPM grid).
    // Must detect ~75 BPM, not 150 BPM.
    let dur = 10.0;
    let n = (dur * RATE as f32) as usize;
    let mut x = vec![0.0f32; n];
    let eighth = 60.0 / 150.0;
    let mut t = 0.25f32;
    let mut idx = 0usize;
    while t < dur - 0.1 {
        let start = (t * RATE as f32) as usize;
        let is_beat = idx.is_multiple_of(2);
        let amp = if is_beat { 0.9f32 } else { 0.35f32 };
        let freq = if is_beat { 140.0f32 } else { 6000.0f32 };
        let decay = if is_beat { 0.025f32 } else { 0.010f32 };
        let len = (0.06 * RATE as f32) as usize;
        for k in 0..len {
            if start + k >= n {
                break;
            }
            let s = k as f32 / RATE as f32;
            let env = (-s / decay).exp();
            x[start + k] += amp * env * (std::f32::consts::TAU * freq * s).sin();
        }
        t += eighth;
        idx += 1;
    }
    let b = bpm(&x, RATE).expect("tempo");
    eprintln!(
        "groove 75+hats: got {b:.2} BPM, error {:.2}",
        (b - 75.0).abs()
    );
    assert!((b - 75.0).abs() <= 1.5, "expected ≈75 BPM, got {b}");
}

#[test]
fn bpm_click_train_150() {
    let x = click_track(150.0, 10.0);
    let b = bpm(&x, RATE).expect("tempo");
    eprintln!("click 150: got {b:.2} BPM, error {:.2}", (b - 150.0).abs());
    assert!((b - 150.0).abs() <= 1.0, "expected ≈150 BPM, got {b}");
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

/// Signed cents error of `got` against a true frequency.
fn cents_err(got: f64, truth: f64) -> f64 {
    1200.0 * (got / truth).log2()
}

#[test]
fn pitch_yin_sines_within_10_cents() {
    let mut worst = 0.0f64;
    for &f in &[55.0, 110.0, 220.0, 261.63, 440.0, 880.0, 1318.5] {
        let x = sine(f, 0.5, 0.6, RATE);
        let p = pitch(&x, RATE).unwrap_or_else(|| panic!("no pitch for {f} Hz"));
        let err = cents_err(p.hz, f).abs();
        eprintln!("sine {f:7.2} Hz: got {:.3} Hz, err {err:.2} cents", p.hz);
        assert!(err <= 10.0, "{f} Hz sine {err:.1} cents off");
        worst = worst.max(err);
    }
    let x = sine(440.0, 0.5, 0.6, 44_100);
    let p = pitch(&x, 44_100).expect("44.1 kHz pitch");
    let err = cents_err(p.hz, 440.0).abs();
    eprintln!("sine 440 Hz @44.1k: got {:.3} Hz, err {err:.2} cents", p.hz);
    assert!(err <= 10.0, "44.1 kHz sine {err:.1} cents off");
    worst = worst.max(err);
    eprintln!("worst sine cents error: {worst:.2}");
}

#[test]
fn pitch_yin_harmonic_tone_within_10_cents() {
    // Saw-like tone: fundamental plus 5 harmonics at 1/n amplitude.
    for &f0 in &[110.0, 196.0] {
        let n = (0.8 * RATE as f64) as usize;
        let x: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f64 / RATE as f64;
                let mut v = 0.0f64;
                for h in 1..=6u32 {
                    v += (2.0 * std::f64::consts::PI * f0 * f64::from(h) * t).sin() / f64::from(h);
                }
                (0.3 * v) as f32
            })
            .collect();
        let p = pitch(&x, RATE).unwrap_or_else(|| panic!("no pitch for {f0} Hz saw"));
        let err = cents_err(p.hz, f0).abs();
        eprintln!("saw {f0} Hz: got {:.3} Hz, err {err:.2} cents", p.hz);
        assert!(err <= 10.0, "{f0} Hz saw {err:.1} cents off");
    }
}

#[test]
fn pitch_detuned_reports_cents() {
    // A4 sharpened by 25 cents: still note 69, cents ≈ +25.
    let f = 440.0 * 2f64.powf(25.0 / 1200.0);
    let x = sine(f, 0.5, 0.6, RATE);
    let p = pitch(&x, RATE).expect("pitch");
    eprintln!(
        "detuned +25c: hz {:.3}, note {}, cents {:.2}",
        p.hz, p.note, p.cents
    );
    assert_eq!(p.note, 69, "note {}", p.note);
    assert!((p.cents - 25.0).abs() <= 10.0, "cents {}", p.cents);
}

/// Deterministic white noise (xorshift32) at `amp` linear.
/// `noise_at` can't stand in here: its weyl sequence repeats within
/// ~1% every ~34 samples — an ~1412 Hz periodicity any pitch
/// tracker rightly locks onto. This generator is spectrally flat.
fn white_noise(len: usize, amp: f32) -> Vec<f32> {
    let mut s = 0x9E37_79B9u32;
    (0..len)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            amp * (s as f32 / 2_147_483_648.0 - 1.0)
        })
        .collect()
}

#[test]
fn pitch_none_on_silence_and_noise() {
    assert!(pitch(&vec![0.0; RATE as usize], RATE).is_none());
    assert!(pitch(&white_noise(RATE as usize, 0.3), RATE).is_none());
    assert!(pitch(&[], RATE).is_none());
    assert!(pitch(&[0.0; 10], RATE).is_none());
    assert!(pitch_track(&white_noise(RATE as usize, 0.3), RATE).len() < 3);
    // The weyl helper below the −50 dBFS voiced gate also gives None.
    assert!(pitch(&noise_at(RATE as usize, 1e-3), RATE).is_none());
}

/// Mix a `freq` Hz sine of `dur` samples into `x` at sample `t0`.
fn add_tone(x: &mut [f32], t0: usize, freq: f64, amp: f64, dur: usize) {
    for (i, s) in x.iter_mut().enumerate().skip(t0).take(dur) {
        *s += (amp * (2.0 * std::f64::consts::PI * freq * (i - t0) as f64 / RATE as f64).sin())
            as f32;
    }
}

#[test]
fn key_c_major_scale() {
    // A C major scale run, then an emphasised C/E/G triad.
    let mut x = vec![0.0f32; 5 * RATE as usize];
    let scale = [
        261.63, 293.66, 329.63, 349.23, 392.00, 440.00, 493.88, 523.25,
    ];
    let step = (0.3 * RATE as f64) as usize;
    for (i, &f) in scale.iter().enumerate() {
        add_tone(&mut x, i * step, f, 0.25, step);
    }
    let t0 = (2.5 * RATE as f64) as usize;
    let rem = x.len() - t0;
    for &f in &[130.81, 261.63, 329.63, 392.00] {
        add_tone(&mut x, t0, f, 0.35, rem);
    }
    let k = key(&x, RATE).expect("key");
    eprintln!("c major: root {} {} r={:.3}", k.root, k.scale, k.confidence);
    assert_eq!(k.root, 0, "root {}", k.root);
    assert_eq!(k.scale, "major");
}

#[test]
fn key_a_minor_triads() {
    // i–iv–v–i in A natural minor over a loud A pedal.
    let mut x = vec![0.0f32; 4 * RATE as usize];
    let sec = RATE as usize;
    add_tone(&mut x, 0, 110.0, 0.35, 4 * sec);
    add_tone(&mut x, 0, 220.0, 0.20, 4 * sec);
    let triads = [
        [220.00, 261.63, 329.63], // Am
        [293.66, 349.23, 440.00], // Dm
        [329.63, 392.00, 493.88], // Em
        [220.00, 261.63, 329.63], // Am
    ];
    for (i, tr) in triads.iter().enumerate() {
        for &f in tr {
            add_tone(&mut x, i * sec, f, 0.22, sec);
        }
    }
    let k = key(&x, RATE).expect("key");
    eprintln!("a minor: root {} {} r={:.3}", k.root, k.scale, k.confidence);
    assert_eq!(k.root, 9, "root {}", k.root);
    assert_eq!(k.scale, "minor");
}

#[test]
fn key_none_on_silence() {
    assert!(key(&vec![0.0; 2 * RATE as usize], RATE).is_none());
    assert!(key(&[], RATE).is_none());
    assert!(key(&[0.0; 10], RATE).is_none());
}
