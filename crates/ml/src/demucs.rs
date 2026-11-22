//! HT-Demucs 4-stem separation (drums / bass / other / vocals).
//!
//! Wraps the smank/htdemucs-onnx export of `facebookresearch/demucs` v4
//! (pinned in `models.toml` as `htdemucs`): a single ONNX graph whose STFT
//! and iSTFT are inside the model. Graph contract (verified by inspecting
//! the export):
//!
//! - input `mix`: f32 `[1, 2, samples]` — planar stereo, 44.1 kHz.
//! - output `sources`: f32 `[1, 4, 2, samples]` — stems in [`STEMS`] order,
//!   same `samples` as the input.
//!
//! The graph only accepts exactly [`SEGMENT`] samples per call, so
//! [`Demucs::separate`] mirrors demucs' `apply_model(split=True,
//! overlap=0.25, shifts=0)`: the input is cut into [`SEGMENT`]-sample chunks
//! strided by `SEGMENT * 3 / 4` and every chunk is run at full length.
//! Chunks shorter than [`SEGMENT`] (the tail, or an input shorter than one
//! segment) are *centered* in the model window exactly like demucs'
//! `TensorChunk.padded` + `center_trim`: `delta/2` samples of real context
//! before the chunk (zeros before sample 0) and the remaining `delta -
//! delta/2` after it (zeros past the end). The chunk outputs are
//! overlap-added under the demucs triangular weight —
//! `cat(arange(1, seg/2 + 1), arange(seg - seg/2, 0, -1))` normalized to
//! max 1 — then divided by the summed weight. Output length equals input
//! length.
//!
//! Runs on a worker thread only — session setup and inference are both far
//! too heavy for the audio thread (~2.4 s per segment, ~1.1 GB RSS on CPU).

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use ort::session::Session;
use ort::value::Tensor;

use crate::{session, MlError};

/// Sample rate the model consumes and produces.
pub const DEMUCS_SR: u32 = 44_100;
/// Fixed input/output length of the ONNX graph (samples).
pub const SEGMENT: usize = 343_980;
/// Output stem order of the `sources` tensor's dim 1.
pub const STEMS: [&str; 4] = ["drums", "bass", "other", "vocals"];

/// Chunk stride: `(1 - overlap) * SEGMENT` with demucs' `overlap = 0.25`.
const STRIDE: usize = SEGMENT * 3 / 4;

const ONNX_FILE: &str = "htdemucs.onnx";
const MODEL_NAME: &str = "htdemucs";

/// Loaded HT-Demucs session for 4-stem separation.
///
/// Load once (session setup loads ~290 MB of weights and compiles the
/// graph) and reuse; call from a worker thread, never the audio thread.
/// Each `Demucs` owns its session — there are no global statics, so two
/// `Demucs` instances may coexist.
pub struct Demucs {
    session: Session,
}

impl Demucs {
    /// Loads the ONNX session from `dir` (the model directory, i.e.
    /// `models_dir().join("htdemucs")`).
    ///
    /// Fails with [`MlError::ModelNotDownloaded`] — telling the caller to
    /// run `download_model {"name":"htdemucs"}` or
    /// `scripts/fetch-models.sh` — when `htdemucs.onnx` is missing under
    /// `dir`.
    pub fn load(dir: &Path) -> Result<Demucs, MlError> {
        if !dir.join(ONNX_FILE).is_file() {
            return Err(MlError::ModelNotDownloaded {
                name: MODEL_NAME.to_string(),
            });
        }
        let session = session(&dir.join(ONNX_FILE))?;
        Ok(Demucs { session })
    }

    /// Splits stereo 44.1 kHz audio into 4 stems (`[stem][channel]`).
    ///
    /// `left`/`right` are decoded, resampled-to-[`DEMUCS_SR`], planar PCM —
    /// this crate does no file decoding or resampling (see
    /// [`resample_linear`]). The channels must have equal length; empty
    /// input returns Ok with empty stems. `on_progress` is called with a
    /// 0..1 fraction after every chunk; setting `cancel` aborts before the
    /// next chunk with [`MlError::Cancelled`].
    ///
    /// Returns 4 stems in [`STEMS`] order, each `[left, right]` the same
    /// length as the input.
    pub fn separate(
        &mut self,
        left: &[f32],
        right: &[f32],
        on_progress: &mut dyn FnMut(f32),
        cancel: &AtomicBool,
    ) -> Result<[[Vec<f32>; 2]; 4], MlError> {
        if left.len() != right.len() {
            return Err(MlError::InvalidInput {
                message: format!(
                    "separate needs equal-length stereo channels: got left {} samples, right {} samples; resample and trim/pad to the same length",
                    left.len(),
                    right.len()
                ),
            });
        }
        if left.iter().chain(right.iter()).any(|s| !s.is_finite()) {
            return Err(MlError::InvalidInput {
                message:
                    "separate got NaN/inf samples: pass finite stereo 44.1 kHz PCM (any length)"
                        .to_string(),
            });
        }
        let session = &mut self.session;
        overlap_add(
            left,
            right,
            |chunk_l, chunk_r| run_segment(session, chunk_l, chunk_r),
            on_progress,
            cancel,
        )
    }
}

/// Runs one full [`SEGMENT`]-sample chunk through the ONNX graph and
/// unpacks `sources` `[1, 4, 2, SEGMENT]` into `[stem][channel]` vecs.
fn run_segment(
    session: &mut Session,
    left: &[f32],
    right: &[f32],
) -> Result<[[Vec<f32>; 2]; 4], MlError> {
    debug_assert_eq!(left.len(), SEGMENT);
    debug_assert_eq!(right.len(), SEGMENT);

    let mut data = Vec::with_capacity(2 * SEGMENT);
    data.extend_from_slice(left);
    data.extend_from_slice(right);
    let input = Tensor::from_array(([1usize, 2, SEGMENT], data.into_boxed_slice()))
        .map_err(|e| MlError::Ort(format!("building mix tensor: {e}")))?;
    let mut outputs = session
        .run(ort::inputs!["mix" => input])
        .map_err(|e| MlError::Ort(format!("demucs inference failed: {e}")))?;
    let value = outputs.remove("sources").ok_or_else(|| {
        MlError::Ort(format!(
            "model has no \"sources\" output (has: {}); wrong or corrupt ONNX file?",
            outputs.keys().collect::<Vec<_>>().join(", ")
        ))
    })?;
    let (_shape, data) = value
        .try_extract_tensor::<f32>()
        .map_err(|e| MlError::Ort(format!("reading sources output: {e}")))?;
    if data.len() != 4 * 2 * SEGMENT {
        return Err(MlError::Ort(format!(
            "expected a [1, 4, 2, {SEGMENT}] sources tensor, got {} elements; wrong or corrupt ONNX file?",
            data.len()
        )));
    }
    let mut stems: [[Vec<f32>; 2]; 4] = Default::default();
    for (s, stem) in stems.iter_mut().enumerate() {
        for (c, ch) in stem.iter_mut().enumerate() {
            let start = (s * 2 + c) * SEGMENT;
            *ch = data[start..start + SEGMENT].to_vec();
        }
    }
    Ok(stems)
}

/// The demucs `apply_model` overlap-add window: a symmetric triangle
/// `cat(arange(1, seg/2 + 1), arange(seg - seg/2, 0, -1))` normalized so its
/// peak is exactly 1.0 at index `seg/2 - 1`/`seg/2`.
fn triangle_weight() -> Vec<f32> {
    let half = SEGMENT / 2;
    let mut w = Vec::with_capacity(SEGMENT);
    for i in 0..half {
        w.push((i + 1) as f32);
    }
    for i in half..SEGMENT {
        w.push((SEGMENT - i) as f32);
    }
    let max = half as f32;
    for x in &mut w {
        *x /= max;
    }
    w
}

/// Chunked overlap-add driver behind [`Demucs::separate`], factored so the
/// window/stride maths can be tested with a fake chunk runner instead of
/// the real model.
///
/// Cuts `left`/`right` (equal length) into [`SEGMENT`]-sample chunks at
/// offsets `0, STRIDE, 2*STRIDE, …` covering `[0, len)` and calls
/// `run_chunk` on each. A chunk that is shorter than [`SEGMENT`] is
/// centered in the model input like demucs' `TensorChunk.padded`:
/// `delta / 2` samples of context are pulled from *before* the chunk
/// (zeros if the chunk starts at sample 0) and `delta - delta / 2` are
/// padded after it (real audio first, then zeros past the end of input).
/// The model output is `center_trim`med back to the chunk, accumulated
/// under `weight` per output position, and finally divided by the summed
/// weight. Returns `[stem][channel]`, each `len` samples.
fn overlap_add(
    left: &[f32],
    right: &[f32],
    mut run_chunk: impl FnMut(&[f32], &[f32]) -> Result<[[Vec<f32>; 2]; 4], MlError>,
    on_progress: &mut dyn FnMut(f32),
    cancel: &AtomicBool,
) -> Result<[[Vec<f32>; 2]; 4], MlError> {
    debug_assert_eq!(left.len(), right.len());
    let len = left.len();
    if len == 0 {
        return Ok(Default::default());
    }

    let weight = triangle_weight();
    let mut out: [[Vec<f32>; 2]; 4] = Default::default();
    for stem in out.iter_mut() {
        for ch in stem.iter_mut() {
            ch.resize(len, 0.0);
        }
    }
    let mut wsum = vec![0.0f32; len];
    let mut chunk_l = vec![0.0f32; SEGMENT];
    let mut chunk_r = vec![0.0f32; SEGMENT];
    let n_chunks = len.div_ceil(STRIDE);

    for (idx, offset) in (0..len).step_by(STRIDE).enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(MlError::Cancelled);
        }
        let valid = (len - offset).min(SEGMENT);
        let delta = SEGMENT - valid;
        // demucs TensorChunk.padded: window start = offset - delta / 2,
        // so the chunk's first real sample lands at padded index delta / 2.
        // Positions before sample 0 and past `len` stay zero. `end` is
        // always > 0 (start >= -SEGMENT / 2), and copy_start <= offset <
        // len <= copy_end, so ncopy covers the whole chunk.
        let start = offset as i64 - (delta / 2) as i64;
        let copy_start = start.max(0) as usize;
        let copy_end = (start + SEGMENT as i64).min(len as i64) as usize;
        let pad_left = (copy_start as i64 - start) as usize;
        let ncopy = copy_end - copy_start;
        chunk_l[..pad_left].fill(0.0);
        chunk_l[pad_left..pad_left + ncopy].copy_from_slice(&left[copy_start..copy_end]);
        chunk_l[pad_left + ncopy..].fill(0.0);
        chunk_r[..pad_left].fill(0.0);
        chunk_r[pad_left..pad_left + ncopy].copy_from_slice(&right[copy_start..copy_end]);
        chunk_r[pad_left + ncopy..].fill(0.0);

        let stems = run_chunk(&chunk_l, &chunk_r)?;
        // demucs center_trim: the chunk maps to output samples
        // [delta / 2, delta / 2 + valid).
        let skip = delta / 2;
        for (s, stem) in stems.iter().enumerate() {
            for (c, ch) in stem.iter().enumerate() {
                if ch.len() != SEGMENT {
                    return Err(MlError::Ort(format!(
                        "stem \"{}\" channel {} came back with {} samples, expected {SEGMENT}; wrong or corrupt ONNX file?",
                        STEMS[s],
                        c,
                        ch.len()
                    )));
                }
                let dst = &mut out[s][c][offset..offset + valid];
                for (i, d) in dst.iter_mut().enumerate() {
                    *d += weight[i] * ch[skip + i];
                }
            }
        }
        for (w, &k) in wsum[offset..offset + valid].iter_mut().zip(&weight) {
            *w += k;
        }
        on_progress((idx + 1) as f32 / n_chunks as f32);
    }

    // Every position is covered by at least one chunk and weight > 0
    // everywhere in [0, SEGMENT), so wsum > 0; the clamp is belt-and-braces
    // against a future stride/window change, not a reachable case.
    for stem in out.iter_mut() {
        for ch in stem.iter_mut() {
            for (x, &w) in ch.iter_mut().zip(&wsum) {
                *x /= w.max(f32::EPSILON);
            }
        }
    }
    Ok(out)
}

/// Linear-interpolation resampler, for callers that need to feed audio at
/// a rate other than [`DEMUCS_SR`].
///
/// Output length is `round(len * to / from)` samples. Zero or equal rates,
/// and empty input, return the input unchanged.
// shortcut: linear interpolation — adequate for resampling one-shot kit
// audio and decoded clips to 44.1 kHz. Upgrade to a windowed-sinc polyphase
// resampler (e.g. rubato, already used by crates/core for decode) if
// downsampling bright material to 44.1 kHz ever aliases audibly.
pub fn resample_linear(x: &[f32], from: u32, to: u32) -> Vec<f32> {
    if x.is_empty() || from == to || from == 0 || to == 0 {
        return x.to_vec();
    }
    let out_len =
        ((x.len() as u64 * u64::from(to) + u64::from(from) / 2) / u64::from(from)) as usize;
    let mut out = Vec::with_capacity(out_len);
    let step = f64::from(from) / f64::from(to);
    for i in 0..out_len {
        let pos = i as f64 * step;
        let j = pos as usize;
        let frac = (pos - j as f64) as f32;
        let a = x[j.min(x.len() - 1)];
        let b = x[(j + 1).min(x.len() - 1)];
        out.push(a + frac * (b - a));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    /// Fake "model": copies the chunk into every stem. Exact input
    /// reconstruction then proves the window/stride/normalization maths.
    fn identity(l: &[f32], r: &[f32]) -> Result<[[Vec<f32>; 2]; 4], MlError> {
        Ok(std::array::from_fn(|_| [l.to_vec(), r.to_vec()]))
    }

    #[test]
    fn overlap_add_identity_reconstructs() {
        let cancel = AtomicBool::new(false);
        for len in [1000usize, SEGMENT, 2 * SEGMENT + 17] {
            let left: Vec<f32> = (0..len)
                .map(|i| (TAU * 0.013 * i as f32).sin() * 0.5)
                .collect();
            let right: Vec<f32> = (0..len)
                .map(|i| (TAU * 0.007 * i as f32 + 0.3).cos() * 0.4)
                .collect();
            let mut progress = Vec::new();
            let stems = overlap_add(&left, &right, identity, &mut |p| progress.push(p), &cancel)
                .expect("overlap_add");
            for stem in &stems {
                assert_eq!(stem[0].len(), len);
                assert_eq!(stem[1].len(), len);
                for (i, (&o, &x)) in stem[0].iter().zip(&left).enumerate() {
                    assert!((o - x).abs() < 1e-5, "len {len} L[{i}]: {o} vs {x}");
                }
                for (i, (&o, &x)) in stem[1].iter().zip(&right).enumerate() {
                    assert!((o - x).abs() < 1e-5, "len {len} R[{i}]: {o} vs {x}");
                }
            }
            assert_eq!(*progress.last().expect("progress"), 1.0);
            assert!(progress.windows(2).all(|w| w[1] >= w[0]));
        }
    }

    #[test]
    fn overlap_add_empty_input() {
        let cancel = AtomicBool::new(false);
        let stems = overlap_add(&[], &[], identity, &mut |_| {}, &cancel).expect("empty");
        for stem in &stems {
            assert!(stem[0].is_empty() && stem[1].is_empty());
        }
    }

    #[test]
    fn overlap_add_cancel_before_and_mid_run() {
        // Pre-set flag: nothing runs.
        let cancel = AtomicBool::new(true);
        let mut calls = 0usize;
        let left = vec![0.0f32; 2 * SEGMENT];
        let res = overlap_add(
            &left,
            &left,
            |l, r| {
                calls += 1;
                identity(l, r)
            },
            &mut |_| {},
            &cancel,
        );
        assert!(matches!(res, Err(MlError::Cancelled)));
        assert_eq!(calls, 0);

        // Set mid-run: the next chunk's check aborts.
        let cancel = AtomicBool::new(false);
        let mut calls = 0usize;
        let res = overlap_add(
            &left,
            &left,
            |l, r| {
                calls += 1;
                cancel.store(true, Ordering::Relaxed);
                identity(l, r)
            },
            &mut |_| {},
            &cancel,
        );
        assert!(matches!(res, Err(MlError::Cancelled)));
        assert_eq!(calls, 1);
    }

    #[test]
    fn resample_linear_1khz_sine() {
        let (from, to) = (48_000u32, 44_100u32);
        let src: Vec<f32> = (0..48_000usize)
            .map(|i| (TAU * 1_000.0 * i as f32 / from as f32).sin())
            .collect();
        let out = resample_linear(&src, from, to);
        assert!((out.len() as i64 - 44_100).abs() <= 1, "len {}", out.len());
        // Rising zero crossings ≈ cycles = 1 kHz × 1 s = 1000.
        let crossings = out.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
        assert!(
            (crossings as i64 - 1_000).abs() <= 5,
            "1 kHz sine kept frequency: {crossings} rising crossings"
        );
    }

    #[test]
    fn resample_linear_edge_cases() {
        assert!(resample_linear(&[], 48_000, 44_100).is_empty());
        let x = vec![0.1f32, 0.2, 0.3];
        assert_eq!(resample_linear(&x, 44_100, 44_100), x);
        assert_eq!(resample_linear(&x, 0, 44_100), x);
        assert_eq!(resample_linear(&x, 48_000, 0), x);
    }
}
