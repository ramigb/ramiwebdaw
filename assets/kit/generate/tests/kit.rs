//! Acceptance tests for the committed starter kit WAVs and the generator.

use hound::{SampleFormat, WavSpec};
use std::fs;
use std::path::Path;

use rdaw_kit_gen::{generate, kit_dir, BITS_PER_SAMPLE, NAMES, SAMPLE_RATE};

fn read_wav(path: &Path) -> (WavSpec, Vec<i32>) {
    let mut r = hound::WavReader::open(path)
        .unwrap_or_else(|e| panic!("cannot open {}: {e}", path.display()));
    let spec = r.spec();
    let samples = r.samples::<i32>().collect::<Result<_, _>>().unwrap();
    (spec, samples)
}

fn read_kit(name: &str) -> (WavSpec, Vec<i32>) {
    read_wav(&kit_dir().join(format!("{name}.wav")))
}

#[test]
fn kit_has_12_files_48k_24bit_mono() {
    assert_eq!(NAMES.len(), 12);
    for name in NAMES {
        let path = kit_dir().join(format!("{name}.wav"));
        assert!(path.is_file(), "missing {}", path.display());
        let (spec, samples) = read_wav(&path);
        assert_eq!(spec.sample_rate, SAMPLE_RATE, "{name}");
        assert_eq!(spec.bits_per_sample, BITS_PER_SAMPLE, "{name}");
        assert_eq!(spec.sample_format, SampleFormat::Int, "{name}");
        assert_eq!(spec.channels, 1, "{name}");
        let max_len = if name == "crash" { 2.5 } else { 1.5 };
        assert!(
            samples.len() <= (max_len * f64::from(SAMPLE_RATE)) as usize,
            "{name}: {} samples exceeds {max_len} s",
            samples.len()
        );
    }
}

#[test]
fn kit_is_deterministic_and_committed_files_are_fresh() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    generate(a.path()).unwrap();
    generate(b.path()).unwrap();
    for name in NAMES {
        let file = format!("{name}.wav");
        let run_a = fs::read(a.path().join(&file)).unwrap();
        let run_b = fs::read(b.path().join(&file)).unwrap();
        assert_eq!(run_a, run_b, "{name}: two generator runs differ");
        let committed = fs::read(kit_dir().join(&file))
            .unwrap_or_else(|e| panic!("{file}: committed file unreadable: {e}"));
        assert_eq!(
            run_a, committed,
            "{file}: committed WAV is stale — rerun `cargo run -p rdaw-kit-gen`"
        );
    }
}

#[test]
fn kick_and_snare_attack_within_1ms() {
    for name in ["kick", "snare"] {
        let (_, samples) = read_kit(name);
        let peak = samples.iter().map(|&v| i64::from(v).abs()).max().unwrap() as f64;
        let first_ms = &samples[..SAMPLE_RATE as usize / 1000];
        assert!(
            first_ms
                .iter()
                .any(|&v| i64::from(v).abs() as f64 >= 0.5 * peak),
            "{name}: no sample ≥ 50% of peak within the first 1 ms"
        );
    }
}

#[test]
fn every_sound_peaks_at_its_staged_level_and_ends_silent() {
    for name in NAMES {
        // -1 dBFS plus the file's stage, quantized to 24-bit.
        let target = rdaw_kit_gen::peak_for(name) * 8_388_608.0;
        let (_, samples) = read_kit(name);
        let peak = samples.iter().map(|&v| i64::from(v).abs()).max().unwrap() as f64;
        assert!(
            (peak - target).abs() <= 2.0,
            "{name}: peak {peak} is not its staged level (target {target})"
        );
        let tail = &samples[samples.len() - SAMPLE_RATE as usize / 1000..];
        assert!(
            tail.iter().all(|&v| v == 0),
            "{name}: last 1 ms is not silent"
        );
    }
}
