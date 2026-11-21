//! Decode imported audio files for the engine: [`decode_mono`] turns a
//! media-dir blob into a mono f32 buffer at the engine's sample rate.
//! Everything here runs on the control thread (the Dispatcher's decode
//! cache, tests) — file I/O, decoding and resampling never touch
//! `Engine::process`.

use std::path::Path;

/// Decode `path` into mono f32 at `target_sr`. The blob is named by
/// content hash — no extension — so `rdaw_core::media::decode` sniffs
/// the container (WAV via hound, MP3 via symphonia). Channels are
/// averaged down; a source rate ≠ `target_sr` gets a linear resample.
/// Any failure — missing/unreadable file, unsupported container,
/// corrupt audio — is a readable `Err`, never a panic.
pub fn decode_mono(path: &Path, target_sr: u32) -> Result<Vec<f32>, String> {
    let (src_rate, channels, interleaved) =
        rdaw_core::media::decode(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mono = mixdown_mono(&interleaved, usize::from(channels.max(1)));
    Ok(resample_linear(&mono, src_rate, target_sr))
}

/// Decode `path` like [`decode_mono`] but only the first `max_secs`
/// seconds of the source: [`rdaw_core::media::decode_prefix`] bounds
/// the read at `ceil(max_secs * source_rate)` frames — so indexing a
/// long recording never buffers its whole body — then the same
/// mixdown + linear resample applies, yielding ≈ `max_secs` at
/// `target_sr` (a touch more while the resampler interpolates).
/// Embedding jobs use this for CLAP's 10 s window.
pub fn decode_mono_prefix(path: &Path, target_sr: u32, max_secs: f64) -> Result<Vec<f32>, String> {
    let (src_rate, channels, interleaved) = rdaw_core::media::decode_prefix(path, max_secs)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let mono = mixdown_mono(&interleaved, usize::from(channels.max(1)));
    Ok(resample_linear(&mono, src_rate, target_sr))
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
