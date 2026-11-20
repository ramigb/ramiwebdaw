//! Decode imported audio files for the engine: [`decode_mono`] turns a
//! media-dir blob into a mono f32 buffer at the engine's sample rate.
//! Everything here runs on the control thread (the Dispatcher's decode
//! cache, tests) — file I/O, decoding and resampling never touch
//! `Engine::process`.

use std::io::Cursor;
use std::path::Path;

/// Decode `path` into mono f32 at `target_sr`. The blob is named by
/// content hash — no extension — so the container is sniffed, not the
/// name. Channels are averaged down; a source rate ≠ `target_sr` gets
/// a linear resample. Any failure — missing/unreadable file,
/// unsupported container, malformed WAV, empty content — is a
/// readable `Err`, never a panic.
pub fn decode_mono(path: &Path, target_sr: u32) -> Result<Vec<f32>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let (mono, src_rate) =
        decode_container(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(resample_linear(&mono, src_rate, target_sr))
}

/// Pick a decoder by content sniff and return `(mono, source rate)`.
/// C-117 adds MP3 (symphonia) here — match `ID3`/0xFFEx sync and
/// dispatch; `decode_mono`'s resample and error handling stay as-is.
fn decode_container(bytes: &[u8]) -> Result<(Vec<f32>, u32), String> {
    let Some((interleaved, channels, src_rate)) = wav_interleaved(bytes) else {
        return Err(
            "not a readable WAV (8/16/24/32-bit int or float); other containers arrive in M7"
                .to_string(),
        );
    };
    // shortcut: mono mixdown, stereo audio clips come with the M7 mixer
    Ok((mixdown_mono(&interleaved, channels), src_rate))
}

/// Interleaved f32 samples + channel count + source rate from WAV
/// bytes (hound): int 8/16/24/32 scaled by bit depth, float read
/// verbatim. `None` when the bytes are not a readable WAV — callers
/// turn that into a skip or a readable error, never a panic.
pub(crate) fn wav_interleaved(bytes: &[u8]) -> Option<(Vec<f32>, usize, u32)> {
    let mut reader = hound::WavReader::new(Cursor::new(bytes)).ok()?;
    let spec = reader.spec();
    let channels = usize::from(spec.channels).max(1);
    let raw: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().filter_map(Result::ok).collect(),
        hound::SampleFormat::Int => {
            if spec.bits_per_sample == 0 || spec.bits_per_sample > 32 {
                return None;
            }
            let scale = 1.0f32 / (1u64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .filter_map(Result::ok)
                .map(|s| s as f32 * scale)
                .collect()
        }
    };
    if raw.is_empty() {
        return None;
    }
    Some((raw, channels, spec.sample_rate))
}

/// Average interleaved channels to mono (single-channel input is
/// returned untouched).
pub(crate) fn mixdown_mono(raw: &[f32], channels: usize) -> Vec<f32> {
    if channels <= 1 {
        return raw.to_vec();
    }
    raw.chunks_exact(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect()
}

/// Linear-interpolation resample `src` → `target_sr` (a verbatim copy
/// when the rates match). Phase-0 quality — plenty for clip
/// placement; a band-limited resampler is M7 mixer work.
fn resample_linear(src: &[f32], src_rate: u32, target_sr: u32) -> Vec<f32> {
    if src.is_empty() || src_rate == 0 || target_sr == 0 || src_rate == target_sr {
        return src.to_vec();
    }
    let len = (src.len() as f64 * f64::from(target_sr) / f64::from(src_rate)).round() as usize;
    let step = f64::from(src_rate) / f64::from(target_sr);
    let last = src.len() - 1;
    (0..len)
        .map(|i| {
            let pos = i as f64 * step;
            let j = (pos as usize).min(last);
            let frac = (pos - j as f64) as f32;
            if j < last {
                src[j] + (src[j + 1] - src[j]) * frac
            } else {
                src[last]
            }
        })
        .collect()
}
