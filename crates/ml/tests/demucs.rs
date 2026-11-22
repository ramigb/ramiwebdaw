//! HT-Demucs synthetic-mix test: a 10 s mix of a drum loop from the starter
//! kit, a bass line, and a pad must come back with the drums stem
//! correlating ≥ 0.8 against the source drum loop. Skipped (with a printed
//! warning) when ONNX Runtime or the `htdemucs` model is missing.

use std::f32::consts::TAU;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

const SR: usize = 44_100;
const BPM: f32 = 120.0;
const SECONDS: usize = 10;
const LEN: usize = SR * SECONDS;
const BEAT: usize = (SR as f32 * 60.0 / BPM) as usize; // 0.5 s at 120 BPM
const BAR: usize = 4 * BEAT;

/// Version stamp written by `scripts/demucs-reference.sh` into the fixture
/// dir's `done` file; must match the script's `REF_VERSION`.
const REF_VERSION: &str = "rdaw-demucs-ref-v1";

fn demucs_ready() -> bool {
    rdaw_ml::runtime_available() && rdaw_ml::model_ready("htdemucs", &rdaw_ml::models_dir())
}

/// Fixture dir for the PyTorch reference, mirroring
/// `scripts/demucs-reference.sh`: `$RDAW_DEMUCS_REF_DIR` if set, else
/// `<data dir>/ramiwebdaw/fixtures/demucs-ref` where the data dir matches
/// `rdaw_ml`'s (APPDATA on Windows, XDG_DATA_HOME or ~/.local/share).
fn demucs_ref_dir() -> std::path::PathBuf {
    if let Some(dir) = std::env::var_os("RDAW_DEMUCS_REF_DIR").filter(|v| !v.is_empty()) {
        return std::path::PathBuf::from(dir);
    }
    ref_data_dir().join("fixtures").join("demucs-ref")
}

#[cfg(windows)]
fn ref_data_dir() -> std::path::PathBuf {
    let base = std::env::var_os("APPDATA")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default())
        });
    base.join("ramiwebdaw")
}

#[cfg(not(windows))]
fn ref_data_dir() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join(".local")
                .join("share")
        });
    base.join("ramiwebdaw")
}

/// Reads a stereo 32-bit float WAV to planar `(left, right)` f32.
fn read_stereo_wav(path: &Path) -> (Vec<f32>, Vec<f32>) {
    let mut reader = hound::WavReader::open(path).expect("open wav");
    let spec = reader.spec();
    assert_eq!(spec.channels, 2, "reference wavs are stereo");
    assert_eq!(spec.sample_rate, 44_100, "reference wavs are 44.1 kHz");
    assert_eq!(spec.sample_format, hound::SampleFormat::Float);
    assert_eq!(spec.bits_per_sample, 32);
    let mut left = Vec::new();
    let mut right = Vec::new();
    for (i, s) in reader.samples::<f32>().enumerate() {
        let s = s.expect("sample");
        if i % 2 == 0 {
            left.push(s);
        } else {
            right.push(s);
        }
    }
    (left, right)
}

/// Reads a mono 24-bit int kit WAV to f32 in [-1, 1).
fn read_kit_wav(path: &Path) -> Vec<f32> {
    let mut reader = hound::WavReader::open(path).expect("open wav");
    let spec = reader.spec();
    assert_eq!(spec.channels, 1, "kit wavs are mono");
    assert_eq!(spec.sample_rate, 48_000, "kit wavs are 48 kHz");
    assert_eq!(spec.sample_format, hound::SampleFormat::Int);
    assert_eq!(spec.bits_per_sample, 24);
    reader
        .samples::<i32>()
        .map(|s| s.expect("sample") as f32 / 8_388_608.0)
        .collect()
}

fn place(dst: &mut [f32], src: &[f32], at: usize) {
    for (i, &s) in src.iter().enumerate() {
        if let Some(d) = dst.get_mut(at + i) {
            *d += s;
        }
    }
}

/// 120 BPM loop over the full LEN: kick on beats 1 and 3, snare on 2 and
/// 4, closed hat on every 8th. Kit WAVs arrive at 48 kHz and are resampled
/// to the mix rate.
fn drum_loop(kit_dir: &Path) -> Vec<f32> {
    let load = |name: &str| {
        let wav = read_kit_wav(&kit_dir.join(format!("{name}.wav")));
        rdaw_ml::resample_linear(&wav, 48_000, rdaw_ml::DEMUCS_SR)
    };
    let kick = load("kick");
    let snare = load("snare");
    let hat = load("hat_closed");
    let mut drums = vec![0.0f32; LEN];
    for bar in 0..LEN / BAR {
        let base = bar * BAR;
        place(&mut drums, &kick, base);
        place(&mut drums, &kick, base + 2 * BEAT);
        place(&mut drums, &snare, base + BEAT);
        place(&mut drums, &snare, base + 3 * BEAT);
    }
    for eighth in 0..LEN / (BEAT / 2) {
        place(&mut drums, &hat, eighth * (BEAT / 2));
    }
    drums
}

/// One low-passed saw per bar at chord roots A1 F1 C2 G1 (repeating), with
/// a short attack and release so the notes are distinct events.
fn bass_line() -> Vec<f32> {
    const ROOTS: [f32; 4] = [55.0, 43.65, 65.41, 49.0]; // A1 F1 C2 G1
    let lp_a = 1.0 - (-TAU * 600.0 / SR as f32).exp(); // one-pole LP ~600 Hz
    let mut lp_y = 0.0f32;
    (0..LEN)
        .map(|i| {
            let bar = i / BAR;
            let f = ROOTS[bar % 4];
            let t = (i % BAR) as f32 / SR as f32;
            let ph = (f * t).fract();
            let saw = 2.0 * ph - 1.0;
            lp_y += lp_a * (saw - lp_y);
            let attack = (t / 0.01).min(1.0);
            let release = (((BAR / SR) as f32 - t) / 0.05).min(1.0);
            lp_y * attack * release * 0.7
        })
        .collect()
}

/// A 3-note sine chord per bar with a slow attack (Am F C G), fading out
/// slightly before the next bar.
fn pad() -> Vec<f32> {
    const CHORDS: [[f32; 3]; 4] = [
        [110.0, 130.81, 164.81], // A2 C3 E3
        [87.31, 110.0, 130.81],  // F2 A2 C3
        [130.81, 164.81, 196.0], // C3 E3 G3
        [98.0, 123.47, 146.83],  // G2 B2 D3
    ];
    (0..LEN)
        .map(|i| {
            let bar = i / BAR;
            let t = (i % BAR) as f32 / SR as f32;
            let bar_secs = BAR as f32 / SR as f32;
            let mut s = 0.0f32;
            for &f in &CHORDS[bar % 4] {
                s += (TAU * f * i as f32 / SR as f32).sin();
            }
            s /= 3.0;
            let attack = (t / 0.4).min(1.0);
            let release = ((bar_secs - t) / 0.15).min(1.0);
            s * attack * release
        })
        .collect()
}

fn pearson(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len());
    let n = a.len() as f64;
    let ma = a.iter().map(|&x| f64::from(x)).sum::<f64>() / n;
    let mb = b.iter().map(|&x| f64::from(x)).sum::<f64>() / n;
    let (mut sxy, mut sxx, mut syy) = (0.0f64, 0.0f64, 0.0f64);
    for (&x, &y) in a.iter().zip(b) {
        let dx = f64::from(x) - ma;
        let dy = f64::from(y) - mb;
        sxy += dx * dy;
        sxx += dx * dx;
        syy += dy * dy;
    }
    (sxy / (sxx * syy).sqrt()) as f32
}

/// Writes `s` to the process's real stdout, bypassing libtest's in-process
/// output capture (which is also inherited by spawned threads) so the
/// orchestrator can grep the raw `cargo test` log. A child `echo` inherits
/// fd 1 — writes through it advance the shared file offset, so nothing
/// later clobbers them. Falls back to plain println! where echo can't
/// spawn.
fn emit_to_log(s: &str) {
    for line in s.lines() {
        let status = if cfg!(windows) {
            std::process::Command::new("cmd")
                .args(["/C", "echo", line])
                .status()
        } else {
            std::process::Command::new("echo").arg(line).status()
        };
        if !matches!(status, Ok(st) if st.success()) {
            println!("{line}");
        }
    }
}

#[test]
fn demucs_synthetic_mix_drums_correlate() {
    if !demucs_ready() {
        eprintln!(
            "warning: skipping demucs_synthetic_mix_drums_correlate: ONNX Runtime or the htdemucs model is missing — run scripts/fetch-models.sh"
        );
        return;
    }

    let kit = tempfile::tempdir().expect("tempdir");
    rdaw_kit_gen::generate(kit.path()).expect("generate kit");

    let drums = drum_loop(kit.path());
    let bass = bass_line();
    let pad = pad();
    let mix: Vec<f32> = (0..LEN)
        .map(|i| 0.5 * drums[i] + 0.3 * bass[i] + 0.2 * pad[i])
        .collect();

    let mut demucs =
        rdaw_ml::Demucs::load(&rdaw_ml::models_dir().join("htdemucs")).expect("load htdemucs");
    let cancel = AtomicBool::new(false);
    let mut last_progress = 0.0f32;
    let t0 = Instant::now();
    let stems = demucs
        .separate(&mix, &mix, &mut |p| last_progress = p, &cancel)
        .expect("separate");
    let elapsed = t0.elapsed();
    assert_eq!(last_progress, 1.0);

    let mut table = String::from("stem correlations vs sources:\n");
    for (s, name) in rdaw_ml::STEMS.iter().enumerate() {
        assert_eq!(stems[s][0].len(), LEN, "{name} L length");
        assert_eq!(stems[s][1].len(), LEN, "{name} R length");
        let mono: Vec<f32> = stems[s][0]
            .iter()
            .zip(&stems[s][1])
            .map(|(&l, &r)| 0.5 * (l + r))
            .collect();
        let cd = pearson(&mono, &drums);
        let cb = pearson(&mono, &bass);
        let cp = pearson(&mono, &pad);
        table.push_str(&format!(
            "  {name:>7}: drums {cd:.3}  bass {cb:.3}  pad {cp:.3}\n"
        ));
        if s == 0 {
            assert!(cd >= 0.8, "drums stem correlation {cd:.3} must be >= 0.8");
        }
    }
    table.push_str(&format!("elapsed: {elapsed:.2?}\n"));
    println!("{table}");
    emit_to_log(&table);
    emit_to_log("DEMUCS_MIX_TEST_RAN\n");
}

/// M12 done-when: the chunked ONNX pipeline (`Demucs::separate` over a
/// whole 12 s clip) matches the PyTorch `apply_model` reference generated
/// by `scripts/demucs-reference.sh` with min stem correlation >= 0.99.
/// Skips (with a warning) when ONNX Runtime, the model, or the fixture is
/// missing.
#[test]
fn demucs_onnx_matches_pytorch_reference() {
    if !demucs_ready() {
        eprintln!(
            "warning: skipping demucs_onnx_matches_pytorch_reference: ONNX Runtime or the htdemucs model is missing — run scripts/fetch-models.sh and scripts/demucs-reference.sh"
        );
        return;
    }
    let dir = demucs_ref_dir();
    let files_ok = [
        "mix.wav",
        "drums.wav",
        "bass.wav",
        "other.wav",
        "vocals.wav",
    ]
    .iter()
    .all(|f| dir.join(f).is_file());
    let stamp_ok = std::fs::read_to_string(dir.join("done"))
        .map(|s| s.trim() == REF_VERSION)
        .unwrap_or(false);
    if !files_ok || !stamp_ok {
        eprintln!(
            "warning: skipping demucs_onnx_matches_pytorch_reference: reference fixture missing or stale at {} — run scripts/demucs-reference.sh",
            dir.display()
        );
        return;
    }

    let (mix_l, mix_r) = read_stereo_wav(&dir.join("mix.wav"));
    assert_eq!(mix_l.len(), mix_r.len(), "mix channel length mismatch");
    let len = mix_l.len();

    let mut demucs =
        rdaw_ml::Demucs::load(&rdaw_ml::models_dir().join("htdemucs")).expect("load htdemucs");
    let cancel = AtomicBool::new(false);
    let t0 = Instant::now();
    let stems = demucs
        .separate(&mix_l, &mix_r, &mut |_| {}, &cancel)
        .expect("separate");
    let elapsed = t0.elapsed();

    let mut table = String::from("stem correlations vs pytorch reference:\n");
    let mut min_corr = f32::INFINITY;
    for (s, name) in rdaw_ml::STEMS.iter().enumerate() {
        assert_eq!(stems[s][0].len(), len, "{name} L length");
        assert_eq!(stems[s][1].len(), len, "{name} R length");
        let (ref_l, ref_r) = read_stereo_wav(&dir.join(format!("{name}.wav")));
        assert_eq!(ref_l.len(), len, "{name} reference L length");
        assert_eq!(ref_r.len(), len, "{name} reference R length");
        let ours: Vec<f32> = stems[s][0]
            .iter()
            .chain(stems[s][1].iter())
            .copied()
            .collect();
        let reference: Vec<f32> = ref_l.iter().chain(ref_r.iter()).copied().collect();
        let corr = pearson(&ours, &reference);
        let rms = (reference
            .iter()
            .map(|&x| f64::from(x) * f64::from(x))
            .sum::<f64>()
            / reference.len() as f64)
            .sqrt();
        table.push_str(&format!("  {name:>7}: corr {corr:.5}  ref RMS {rms:.4}\n"));
        assert!(
            rms >= 0.01,
            "reference {name} stem is near-silent (RMS {rms:.4}) — regenerate the fixture with scripts/demucs-reference.sh"
        );
        min_corr = min_corr.min(corr);
    }
    table.push_str(&format!("elapsed: {elapsed:.2?}\n"));
    println!("{table}");
    emit_to_log(&table);
    emit_to_log("DEMUCS_REF_TEST_RAN\n");
    assert!(
        min_corr >= 0.99,
        "minimum stem correlation {min_corr:.5} must be >= 0.99"
    );
}
