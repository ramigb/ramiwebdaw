//! `decode_mono_prefix` bounds the decode to the first `max_secs` of a
//! file — C-223: embedding jobs index long recordings without ever
//! buffering their whole body — and otherwise matches `decode_mono`'s
//! mixdown + resample.

use std::path::{Path, PathBuf};

use rdaw_engine::{decode_mono, decode_mono_prefix};

/// A `secs`-long mono `rate` Hz-sampled 16-bit sine WAV in `dir`.
fn write_wav(dir: &Path, secs: u32, rate: u32) -> PathBuf {
    let path = dir.join(format!("tone_{rate}_{secs}s.wav"));
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(&path, spec).unwrap();
    for i in 0..secs * rate {
        let s = (f64::from(i) * 440.0 * std::f64::consts::TAU / f64::from(rate)).sin();
        w.write_sample((s * 0.5 * f64::from(i16::MAX)) as i16)
            .unwrap();
    }
    w.finalize().unwrap();
    path
}

/// C-223: 10 s capped at the 44.1 kHz source resamples to exactly 10 s
/// at 48 kHz, leading samples identical to the full decode's.
#[test]
fn decode_mono_prefix_resamples_44k1_to_48k() {
    let dir = tempfile::tempdir().unwrap();
    let wav = write_wav(dir.path(), 12, 44_100);

    let full = decode_mono(&wav, 48_000).unwrap();
    assert_eq!(full.len(), 12 * 48_000);

    let prefix = decode_mono_prefix(&wav, 48_000, 10.0).unwrap();
    // ceil(10 * 44100) source frames resample to exactly 10 s at 48k.
    assert_eq!(prefix.len(), 480_000);
    // The last output frame can differ — a truncated source has no
    // next sample to interpolate toward — so compare up to it.
    assert_eq!(prefix[..prefix.len() - 1], full[..prefix.len() - 1]);
}

/// A file shorter than the cap decodes whole — identical bytes to
/// `decode_mono`.
#[test]
fn decode_mono_prefix_short_file_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let wav = write_wav(dir.path(), 5, 44_100);
    assert_eq!(
        decode_mono_prefix(&wav, 48_000, 10.0).unwrap(),
        decode_mono(&wav, 48_000).unwrap()
    );
}
