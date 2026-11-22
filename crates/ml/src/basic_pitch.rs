//! Spotify Basic Pitch polyphonic note transcription.
//!
//! Wraps the official ICASSP 2022 ONNX export (`nmp.onnx`, pinned in
//! `models.toml` as `basic-pitch` at tag `v0.4.0`). Graph contract
//! (verified against the pinned file):
//!
//! - input `serving_default_input_2:0`: f32 `[1, 43844, 1]` — mono audio
//!   at [`BASIC_PITCH_SR`] Hz, exactly [`AUDIO_N_SAMPLES`] samples.
//! - output `StatefulPartitionedCall:0` (contour): `[1, 172, 264]`.
//! - output `StatefulPartitionedCall:1` (note):    `[1, 172, 88]`.
//! - output `StatefulPartitionedCall:2` (onset):   `[1, 172, 88]`.
//!
//! The pipeline is a faithful Rust port of upstream
//! `basic_pitch/inference.py` (`run_inference`: 30-frame overlap windowing
//! with `unwrap_output` stitching) and `basic_pitch/note_creation.py`
//! (`output_to_notes_polyphonic`: onset peak picking + frame-energy note
//! tracking + melodia trick, and `model_frames_to_time`), taken from
//! https://github.com/spotify/basic-pitch at tag `v0.4.0`. Constants come
//! from `basic_pitch/constants.py` at the same ref. The only deliberate
//! difference: results are returned as [`NoteEvent`]s sorted by
//! `(start, midi)` (upstream returns them in detection order) and pitch
//! bend estimation (`get_pitch_bends`, only used for MIDI export) is not
//! ported.
//!
//! Runs on a worker thread only — session setup and inference are far too
//! heavy for the audio thread.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use ort::session::Session;
use ort::value::Tensor;

use crate::{resample_linear, session, MlError};

/// Sample rate the model consumes (upstream `AUDIO_SAMPLE_RATE`).
pub const BASIC_PITCH_SR: u32 = 22_050;
/// Upstream `FFT_HOP`: samples between consecutive annotation frames.
pub const FFT_HOP: usize = 256;
/// Upstream `AUDIO_N_SAMPLES` = `AUDIO_SAMPLE_RATE * 2 - FFT_HOP`: the
/// fixed model input length.
pub const AUDIO_N_SAMPLES: usize = 43_844;
/// Upstream `ANNOT_N_FRAMES` = `ANNOTATIONS_FPS * AUDIO_WINDOW_LENGTH`:
/// annotation frames per model window, used by `model_frames_to_time`.
pub const ANNOT_N_FRAMES: usize = 172;
/// Upstream `ANNOTATIONS_FPS` = `AUDIO_SAMPLE_RATE // FFT_HOP` (22050/256
/// truncated to 86). Used for the unwrap trim length only.
pub const ANNOTATIONS_FPS: usize = 86;
/// Note/onset output frequency bins (88 piano keys, `N_FREQ_BINS_NOTES`).
pub const N_FREQ_BINS_NOTES: usize = 88;
/// Contour output frequency bins (3 per semitone, `N_FREQ_BINS_CONTOURS`).
pub const N_FREQ_BINS_CONTOURS: usize = 264;

/// Upstream `run_inference`: each window's output overlaps its neighbours
/// by 30 annotation frames; 15 are trimmed from each side in `unwrap_output`.
const N_OVERLAPPING_FRAMES: usize = 30;
const N_OLAP: usize = N_OVERLAPPING_FRAMES / 2;
/// Overlap in input samples and window stride (upstream `overlap_len` /
/// `hop_size = AUDIO_N_SAMPLES - overlap_len`).
const OVERLAP_LEN: usize = N_OVERLAPPING_FRAMES * FFT_HOP;
const HOP: usize = AUDIO_N_SAMPLES - OVERLAP_LEN;

/// Upstream `note_creation.py` constants.
const MIDI_OFFSET: usize = 21;
const MAX_FREQ_IDX: usize = 87;
const ENERGY_TOL: usize = 11;
const N_DIFF: usize = 2;

/// Longest input accepted, in seconds at [`BASIC_PITCH_SR`]. A hum/beatbox
/// clip is seconds long; this bounds the activation matrices' memory.
const MAX_INPUT_SECONDS: f64 = 600.0;

const ONNX_FILE: &str = "nmp.onnx";
const MODEL_NAME: &str = "basic-pitch";
const INPUT_NAME: &str = "serving_default_input_2:0";
const OUT_CONTOUR: &str = "StatefulPartitionedCall:0";
const OUT_NOTE: &str = "StatefulPartitionedCall:1";
const OUT_ONSET: &str = "StatefulPartitionedCall:2";

/// One transcribed note (upstream `note_events` tuple, in seconds).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NoteEvent {
    /// Note onset time in seconds from the start of the input.
    pub start_s: f64,
    /// Note end time in seconds.
    pub end_s: f64,
    /// MIDI note number (21–108, the model's 88 piano keys).
    pub midi: u8,
    /// Mean frame activation over the note span, 0–1.
    pub amplitude: f32,
}

/// Post-processing thresholds for [`BasicPitch::transcribe`]. Defaults
/// match upstream `inference.predict` / `output_to_notes_polyphonic`.
#[derive(Debug, Clone)]
pub struct TranscribeOptions {
    /// Minimum onset activation to count as a note start (upstream
    /// `onset_thresh`, default 0.5).
    pub onset_threshold: f32,
    /// Minimum frame activation for a note to stay "on" (upstream
    /// `frame_thresh`, default 0.3).
    pub frame_threshold: f32,
    /// Minimum note length in milliseconds; converted to annotation
    /// frames like upstream `predict` (default 127.70 ms → 11 frames).
    pub minimum_note_length_ms: f64,
    /// Zero activations below this frequency in Hz (upstream `min_freq`,
    /// default None = no limit).
    pub minimum_frequency: Option<f32>,
    /// Zero activations above this frequency in Hz (upstream `max_freq`,
    /// default None = no limit).
    pub maximum_frequency: Option<f32>,
    /// Add onsets inferred from frame-amplitude increases (upstream
    /// `infer_onsets`, default true).
    pub infer_onsets: bool,
    /// Sweep leftover frame energy into notes without a detected onset
    /// (upstream `melodia_trick`, default true).
    pub melodia_trick: bool,
}

impl Default for TranscribeOptions {
    fn default() -> Self {
        TranscribeOptions {
            onset_threshold: 0.5,
            frame_threshold: 0.3,
            minimum_note_length_ms: 127.70,
            minimum_frequency: None,
            maximum_frequency: None,
            infer_onsets: true,
            melodia_trick: true,
        }
    }
}

/// Loaded Basic Pitch session.
///
/// Load once and reuse; call from a worker thread, never the audio
/// thread.
pub struct BasicPitch {
    session: Session,
}

impl BasicPitch {
    /// Loads the ONNX session from `dir` (the model directory, i.e.
    /// `models_dir().join("basic-pitch")`).
    ///
    /// Fails with [`MlError::ModelNotDownloaded`] — telling the caller to
    /// run `download_model {"name":"basic-pitch"}` or
    /// `scripts/fetch-models.sh` — when `nmp.onnx` is missing under `dir`.
    pub fn load(dir: &Path) -> Result<BasicPitch, MlError> {
        if !dir.join(ONNX_FILE).is_file() {
            return Err(MlError::ModelNotDownloaded {
                name: MODEL_NAME.to_string(),
            });
        }
        let session = session(&dir.join(ONNX_FILE))?;
        Ok(BasicPitch { session })
    }

    /// Transcribes mono audio into note events.
    ///
    /// `x` is decoded mono PCM at `rate` Hz of any length up to 10 minutes
    /// — it is resampled to [`BASIC_PITCH_SR`] with [`resample_linear`].
    /// Empty input returns an empty vec; non-finite samples and a zero
    /// rate are [`MlError::InvalidInput`]. `opts` controls the note
    /// post-processing (see [`TranscribeOptions`]); `on_progress` gets a
    /// 0..1 fraction after every model window; setting `cancel` aborts
    /// before the next window with [`MlError::Cancelled`].
    pub fn transcribe(
        &mut self,
        x: &[f32],
        rate: u32,
        opts: &TranscribeOptions,
        on_progress: &mut dyn FnMut(f32),
        cancel: &AtomicBool,
    ) -> Result<Vec<NoteEvent>, MlError> {
        if rate == 0 {
            return Err(MlError::InvalidInput {
                message: "transcribe needs a positive sample rate, got 0".to_string(),
            });
        }
        if x.iter().any(|s| !s.is_finite()) {
            return Err(MlError::InvalidInput {
                message: format!(
                    "transcribe got NaN/inf samples: pass finite mono {rate} Hz PCM (any length up to {} s)",
                    MAX_INPUT_SECONDS as u32
                ),
            });
        }
        let audio = resample_linear(x, rate, BASIC_PITCH_SR);
        if audio.is_empty() {
            return Ok(Vec::new());
        }
        if audio.len() as f64 > MAX_INPUT_SECONDS * f64::from(BASIC_PITCH_SR) {
            return Err(MlError::InvalidInput {
                message: format!(
                    "transcribe input is {} s at {BASIC_PITCH_SR} Hz after resampling, over the {} s limit; pass a shorter clip",
                    audio.len() as f64 / f64::from(BASIC_PITCH_SR),
                    MAX_INPUT_SECONDS as u32
                ),
            });
        }

        // upstream get_audio_input: prepend overlap_len/2 zeros, then cut
        // AUDIO_N_SAMPLES windows strided by hop, last one zero-padded.
        let mut padded = vec![0.0f32; OVERLAP_LEN / 2 + audio.len()];
        padded[OVERLAP_LEN / 2..].copy_from_slice(&audio);
        let n_windows = padded.len().div_ceil(HOP);
        let mut window = vec![0.0f32; AUDIO_N_SAMPLES];

        let mut note_out: Vec<Vec<f32>> = Vec::with_capacity(n_windows);
        let mut onset_out: Vec<Vec<f32>> = Vec::with_capacity(n_windows);
        let mut contour_out: Vec<Vec<f32>> = Vec::with_capacity(n_windows);
        let mut frames_per_window = 0usize;
        for (idx, start) in (0..padded.len()).step_by(HOP).enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Err(MlError::Cancelled);
            }
            let n = (padded.len() - start).min(AUDIO_N_SAMPLES);
            window[..n].copy_from_slice(&padded[start..start + n]);
            window[n..].fill(0.0);

            let out = run_window(&mut self.session, &window)?;
            frames_per_window = out.frames_per_window;
            note_out.push(out.note);
            onset_out.push(out.onset);
            contour_out.push(out.contour);
            on_progress((idx + 1) as f32 / n_windows as f32);
        }
        if frames_per_window <= N_OVERLAPPING_FRAMES {
            return Err(MlError::Ort(format!(
                "model returned {frames_per_window} frames per window, need more than {N_OVERLAPPING_FRAMES} to trim overlap; wrong or corrupt ONNX file?"
            )));
        }

        let frames = unwrap_output(&note_out, frames_per_window, audio.len());
        let onsets = unwrap_output(&onset_out, frames_per_window, audio.len());
        // upstream uses contours.shape[0] for the frame->time map.
        let contours = unwrap_output(&contour_out, frames_per_window, audio.len());
        let notes = output_to_notes_polyphonic(&frames, &onsets, opts);
        let times = model_frames_to_time(contours.rows);
        let mut events: Vec<NoteEvent> = notes
            .iter()
            .map(|&(start, end, midi, amplitude)| NoteEvent {
                start_s: times[start],
                end_s: times[end],
                midi,
                amplitude,
            })
            .collect();
        events.sort_by(|a, b| {
            a.start_s
                .partial_cmp(&b.start_s)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.midi.cmp(&b.midi))
        });
        on_progress(1.0);
        Ok(events)
    }
}

/// One window's model activations, flat row-major `frames_per_window *
/// n_freq` vectors.
struct WindowOutput {
    note: Vec<f32>,
    onset: Vec<f32>,
    contour: Vec<f32>,
    frames_per_window: usize,
}

/// Runs one [`AUDIO_N_SAMPLES`] window through the ONNX graph.
fn run_window(session: &mut Session, window: &[f32]) -> Result<WindowOutput, MlError> {
    debug_assert_eq!(window.len(), AUDIO_N_SAMPLES);
    let input = Tensor::from_array((
        [1usize, AUDIO_N_SAMPLES, 1],
        window.to_vec().into_boxed_slice(),
    ))
    .map_err(|e| MlError::Ort(format!("building input tensor: {e}")))?;
    let mut outputs = session
        .run(ort::inputs![INPUT_NAME => input])
        .map_err(|e| MlError::Ort(format!("basic-pitch inference failed: {e}")))?;
    let mut take = |name: &str| -> Result<Vec<f32>, MlError> {
        let value = outputs.remove(name).ok_or_else(|| {
            MlError::Ort(format!(
                "model has no \"{name}\" output (has: {}); wrong or corrupt ONNX file?",
                outputs.keys().collect::<Vec<_>>().join(", ")
            ))
        })?;
        let (_shape, data) = value
            .try_extract_tensor::<f32>()
            .map_err(|e| MlError::Ort(format!("reading {name} output: {e}")))?;
        Ok(data.to_vec())
    };
    let contour = take(OUT_CONTOUR)?;
    let note = take(OUT_NOTE)?;
    let onset = take(OUT_ONSET)?;
    if note.len() != onset.len() {
        return Err(MlError::Ort(format!(
            "note output has {} elements but onset has {}; wrong or corrupt ONNX file?",
            note.len(),
            onset.len()
        )));
    }
    if note.len() % N_FREQ_BINS_NOTES != 0 || contour.len() % N_FREQ_BINS_CONTOURS != 0 {
        return Err(MlError::Ort(format!(
            "expected note/onset tensors divisible by {N_FREQ_BINS_NOTES} and contour by {N_FREQ_BINS_CONTOURS}, got {}/{}/{}; wrong or corrupt ONNX file?",
            note.len(),
            onset.len(),
            contour.len()
        )));
    }
    let frames_per_window = note.len() / N_FREQ_BINS_NOTES;
    if contour.len() / N_FREQ_BINS_CONTOURS != frames_per_window {
        return Err(MlError::Ort(format!(
            "note output has {frames_per_window} frames but contour has {}; wrong or corrupt ONNX file?",
            contour.len() / N_FREQ_BINS_CONTOURS
        )));
    }
    Ok(WindowOutput {
        note,
        onset,
        contour,
        frames_per_window,
    })
}

/// Row-major f32 matrix of activation frames.
struct Mat {
    rows: usize,
    cols: usize,
    data: Vec<f32>,
}

impl Mat {
    fn get(&self, r: usize, c: usize) -> f32 {
        self.data[r * self.cols + c]
    }

    fn set(&mut self, r: usize, c: usize, v: f32) {
        self.data[r * self.cols + c] = v;
    }

    /// `np.max`: NaN propagates; empty input gives `-inf` (upstream
    /// `np.max` would raise, but callers only run this on non-empty mats).
    fn max(&self) -> f32 {
        self.data.iter().copied().fold(f32::NEG_INFINITY, np_max)
    }
}

/// Port of upstream `unwrap_output` (inference.py @ v0.4.0): drop the
/// [`N_OLAP`] edge frames of every window's output, concatenate, then
/// trim to `floor(audio_original_length * ANNOTATIONS_FPS /
/// AUDIO_SAMPLE_RATE)` frames.
fn unwrap_output(
    windows: &[Vec<f32>],
    frames_per_window: usize,
    audio_original_length: usize,
) -> Mat {
    debug_assert!(frames_per_window > N_OVERLAPPING_FRAMES);
    let n_freq = windows
        .first()
        .map(|w| w.len() / frames_per_window)
        .unwrap_or(0);
    let keep = frames_per_window - N_OVERLAPPING_FRAMES;
    let target = (audio_original_length as f64
        * (ANNOTATIONS_FPS as f64 / f64::from(BASIC_PITCH_SR))) as usize;
    let rows = target.min(windows.len() * keep);
    let mut data = Vec::with_capacity(rows * n_freq);
    for w in windows {
        data.extend_from_slice(&w[N_OLAP * n_freq..(N_OLAP + keep) * n_freq]);
    }
    data.truncate(rows * n_freq);
    Mat {
        rows,
        cols: n_freq,
        data,
    }
}

/// numpy's round-half-to-even (`int(np.round(x))`), not Rust's `.round()`.
fn np_round(x: f64) -> i64 {
    x.round_ties_even() as i64
}

/// librosa `hz_to_midi`.
fn hz_to_midi(f: f32) -> f64 {
    69.0 + 12.0 * (f64::from(f) / 440.0).log2()
}

/// Port of upstream `constrain_frequency`: zero onset/frame columns
/// outside `[min_freq, max_freq]`. Negative indices follow numpy
/// from-the-end slicing (`onsets[:, idx:]` with `idx < 0` zeroes only the
/// last `-idx` columns).
fn constrain_frequency(onsets: &mut Mat, frames: &mut Mat, opts: &TranscribeOptions) {
    if let Some(max) = opts.maximum_frequency {
        let idx = np_round(hz_to_midi(max) - MIDI_OFFSET as f64);
        let start = (if idx < 0 {
            idx + onsets.cols as i64
        } else {
            idx
        })
        .clamp(0, onsets.cols as i64) as usize;
        for t in 0..onsets.rows {
            for f in start..onsets.cols {
                onsets.set(t, f, 0.0);
                frames.set(t, f, 0.0);
            }
        }
    }
    if let Some(min) = opts.minimum_frequency {
        let idx = np_round(hz_to_midi(min) - MIDI_OFFSET as f64);
        let end = (if idx < 0 {
            idx + onsets.cols as i64
        } else {
            idx
        })
        .clamp(0, onsets.cols as i64) as usize;
        for t in 0..onsets.rows {
            for f in 0..end {
                onsets.set(t, f, 0.0);
                frames.set(t, f, 0.0);
            }
        }
    }
}

/// Port of upstream `get_infered_onsets` (`n_diff = 2`): takes the
/// elementwise minimum of the 1- and 2-frame forward differences of
/// `frames`, clips at 0, zeroes the first `n_diff` rows, rescales so its
/// maximum equals `max(onsets)`, and returns `max(onsets, frame_diff)`.
/// Division by an all-zero `frame_diff` yields NaN exactly like numpy's
/// `0 * x / 0`, and NaN then propagates through `np.max` (so no onset is
/// ever above threshold) — mirrored explicitly because Rust's
/// `f32::max` drops NaN where `np.maximum` propagates it.
fn get_infered_onsets(onsets: &Mat, frames: &Mat) -> Mat {
    let mut frame_diff = vec![f32::INFINITY; frames.rows * frames.cols];
    for n in 1..=N_DIFF {
        for t in 0..frames.rows {
            for f in 0..frames.cols {
                let d = frames.get(t, f) - if t >= n { frames.get(t - n, f) } else { 0.0 };
                let slot = &mut frame_diff[t * frames.cols + f];
                *slot = slot.min(d);
            }
        }
    }
    for v in frame_diff.iter_mut() {
        if *v < 0.0 {
            *v = 0.0;
        }
    }
    for v in frame_diff[..N_DIFF * frames.cols].iter_mut() {
        *v = 0.0;
    }
    let max_onset = onsets.max();
    let max_diff = frame_diff.iter().copied().fold(f32::NEG_INFINITY, np_max);
    let mut out = Mat {
        rows: onsets.rows,
        cols: onsets.cols,
        data: vec![0.0; onsets.rows * onsets.cols],
    };
    for t in 0..out.rows {
        for f in 0..out.cols {
            // numpy order: (max_onset * d) / max_diff, elementwise.
            let d = frame_diff[t * out.cols + f] * max_onset / max_diff;
            out.set(t, f, np_max(onsets.get(t, f), d));
        }
    }
    out
}

/// `np.maximum` semantics: NaN propagates (unlike `f32::max`, which drops
/// it). Also used as `np.max`'s reduce step.
fn np_max(a: f32, b: f32) -> f32 {
    if a.is_nan() || b.is_nan() {
        f32::NAN
    } else {
        a.max(b)
    }
}

/// scipy `argrelmax(onsets, axis=0)` with default `order=1, mode='clip'`:
/// strict interior maxima along time, per frequency. Returns `(t, f)`
/// pairs in ascending row-major order (as `np.where` reports them).
fn argrelmax_axis0(m: &Mat) -> Vec<(usize, usize)> {
    let mut peaks = Vec::new();
    for t in 1..m.rows.saturating_sub(1) {
        for f in 0..m.cols {
            let v = m.get(t, f);
            if v > m.get(t - 1, f) && v > m.get(t + 1, f) {
                peaks.push((t, f));
            }
        }
    }
    peaks
}

/// Port of upstream `output_to_notes_polyphonic` (note_creation.py @
/// v0.4.0). Returns `(start_frame, end_frame, midi, amplitude)` tuples in
/// upstream detection order (caller sorts).
fn output_to_notes_polyphonic(
    frames: &Mat,
    onsets: &Mat,
    opts: &TranscribeOptions,
) -> Vec<(usize, usize, u8, f32)> {
    let n_frames = frames.rows;
    let mut events = Vec::new();
    if n_frames < 2 {
        return events;
    }
    // upstream predict(): ms -> frames
    let min_note_len = np_round(
        opts.minimum_note_length_ms / 1000.0 * (f64::from(BASIC_PITCH_SR) / FFT_HOP as f64),
    )
    .max(0) as usize;

    let mut frames_c = Mat {
        rows: frames.rows,
        cols: frames.cols,
        data: frames.data.clone(),
    };
    let mut onsets_c = Mat {
        rows: onsets.rows,
        cols: onsets.cols,
        data: onsets.data.clone(),
    };
    constrain_frequency(&mut onsets_c, &mut frames_c, opts);
    let onsets_i;
    let onsets_r = if opts.infer_onsets {
        onsets_i = get_infered_onsets(&onsets_c, &frames_c);
        &onsets_i
    } else {
        &onsets_c
    };

    // peaks = argrelmax(onsets); onset_idx = where(peaks >= thresh),
    // iterated backwards in time (reversed row-major order).
    let peaks = argrelmax_axis0(onsets_r);
    let mut remaining = Mat {
        rows: frames_c.rows,
        cols: frames_c.cols,
        data: frames_c.data.clone(),
    };

    for &(start, f) in peaks.iter().rev() {
        if onsets_r.get(start, f) < opts.onset_threshold {
            continue;
        }
        if start >= n_frames - 1 {
            continue;
        }
        let mut i = start + 1;
        let mut k = 0usize;
        while i < n_frames - 1 && k < ENERGY_TOL {
            if remaining.get(i, f) < opts.frame_threshold {
                k += 1;
            } else {
                k = 0;
            }
            i += 1;
        }
        i -= k;
        if i - start <= min_note_len {
            continue;
        }
        for r in start..i {
            remaining.set(r, f, 0.0);
            if f < MAX_FREQ_IDX {
                remaining.set(r, f + 1, 0.0);
            }
            if f > 0 {
                remaining.set(r, f - 1, 0.0);
            }
        }
        let amplitude = mean_col(&frames_c, start, i, f);
        events.push((start, i, (f + MIDI_OFFSET) as u8, amplitude));
    }

    if opts.melodia_trick {
        loop {
            // upstream `while np.max(remaining_energy) > frame_thresh`
            // (NaN compares false, ending the sweep either way).
            let max = remaining.max();
            if max.partial_cmp(&opts.frame_threshold) != Some(std::cmp::Ordering::Greater) {
                break;
            }
            // np.argmax over the flat row-major matrix = first max.
            let mut best = f32::NEG_INFINITY;
            let mut i_mid = 0usize;
            let mut freq_idx = 0usize;
            for t in 0..remaining.rows {
                for f in 0..remaining.cols {
                    let v = remaining.get(t, f);
                    if v > best {
                        best = v;
                        i_mid = t;
                        freq_idx = f;
                    }
                }
            }
            remaining.set(i_mid, freq_idx, 0.0);

            let zero_span = |m: &mut Mat, r: usize, f: usize| {
                m.set(r, f, 0.0);
                if f < MAX_FREQ_IDX {
                    m.set(r, f + 1, 0.0);
                }
                if f > 0 {
                    m.set(r, f - 1, 0.0);
                }
            };

            // forward pass
            let mut i = i_mid + 1;
            let mut k = 0usize;
            while i < n_frames - 1 && k < ENERGY_TOL {
                if remaining.get(i, freq_idx) < opts.frame_threshold {
                    k += 1;
                } else {
                    k = 0;
                }
                zero_span(&mut remaining, i, freq_idx);
                i += 1;
            }
            let i_end = i - 1 - k;

            // backward pass
            let mut i = i_mid as i64 - 1;
            let mut k = 0i64;
            while i > 0 && k < ENERGY_TOL as i64 {
                let iu = i as usize;
                if remaining.get(iu, freq_idx) < opts.frame_threshold {
                    k += 1;
                } else {
                    k = 0;
                }
                zero_span(&mut remaining, iu, freq_idx);
                i -= 1;
            }
            let i_start = (i + 1 + k) as usize;

            if i_end.saturating_sub(i_start) <= min_note_len || i_end >= n_frames {
                continue;
            }
            let amplitude = mean_col(&frames_c, i_start, i_end, freq_idx);
            events.push((i_start, i_end, (freq_idx + MIDI_OFFSET) as u8, amplitude));
        }
    }

    events
}

/// `np.mean(frames[start..end, f])` over rows `[start, end)`.
fn mean_col(frames: &Mat, start: usize, end: usize, f: usize) -> f32 {
    let mut sum = 0.0f64;
    for r in start..end {
        sum += f64::from(frames.get(r, f));
    }
    (sum / (end - start).max(1) as f64) as f32
}

/// Port of upstream `model_frames_to_time` (note_creation.py @ v0.4.0):
/// librosa `frames_to_time` with `hop_length=FFT_HOP`, minus a per-window
/// correction with the upstream magic constant.
fn model_frames_to_time(n_frames: usize) -> Vec<f64> {
    let frame_dur = FFT_HOP as f64 / f64::from(BASIC_PITCH_SR);
    let window_offset =
        frame_dur * (ANNOT_N_FRAMES as f64 - AUDIO_N_SAMPLES as f64 / FFT_HOP as f64) + 0.0018;
    (0..n_frames)
        .map(|i| i as f64 * frame_dur - window_offset * (i / ANNOT_N_FRAMES) as f64)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mat(rows: usize, cols: usize, data: Vec<f32>) -> Mat {
        assert_eq!(rows * cols, data.len());
        Mat { rows, cols, data }
    }

    #[test]
    fn argrelmax_strict_interior_peaks() {
        // peaks at t=1 (col 0) and t=2 (col 1); edges never count.
        let m = mat(
            4,
            2,
            vec![
                0.5, 0.1, //
                0.9, 0.2, //
                0.8, 0.7, //
                0.9, 0.6,
            ],
        );
        let peaks = argrelmax_axis0(&m);
        assert_eq!(peaks, vec![(1, 0), (2, 1)]);
    }

    #[test]
    fn inferred_onsets_matches_upstream_maths() {
        // frames rising at t=1 then flat: diff picks out t=1..2.
        let frames = mat(
            5,
            1,
            vec![
                0.1,  //
                0.9,  //
                0.95, //
                0.9,  //
                0.9,
            ],
        );
        let onsets = mat(5, 1, vec![0.0; 5]);
        // all-zero onsets -> max_onset 0 -> scaled diff all 0 -> out all 0
        // except where onsets are 0 too: max(0, 0) = 0.
        let out = get_infered_onsets(&onsets, &frames);
        assert!(out.data.iter().all(|&v| v == 0.0));

        let onsets = mat(
            5,
            1,
            vec![
                0.0, //
                0.7, //
                0.1, //
                0.0, //
                0.0,
            ],
        );
        let out = get_infered_onsets(&onsets, &frames);
        // diff1 = [.1,.8,.05,-.05,0], diff2 = [.1,.9,.85,-.05,-.05];
        // min = [.1,.8,.05,-.05,-.05] -> clip -> [.1,.8,.05,0,0];
        // first 2 rows zeroed -> [0,0,.05,0,0]; max_diff = .05 -> all 0
        // wait: max over frame_diff is .8? rows: [0,0,.05,0,0] max=.05.
        // scale = max_onset(.7)/.05 = 14 -> [0,0,.7,0,0];
        // max(onsets, fd) = [0,.7,.7,0,0].
        let expect = [0.0, 0.7, 0.7, 0.0, 0.0];
        for (i, (&a, &e)) in out.data.iter().zip(&expect).enumerate() {
            assert!((a - e).abs() < 1e-6, "row {i}: {a} vs {e}");
        }
    }

    #[test]
    fn polyphonic_decodes_plateau_note() {
        // One frequency bin high for 20 frames with a sharp onset peak.
        let rows = 60usize;
        let cols = 88usize;
        let mut frames = mat(rows, cols, vec![0.0; rows * cols]);
        let mut onsets = mat(rows, cols, vec![0.0; rows * cols]);
        let f = 39usize; // midi 60
        for t in 10..30 {
            frames.set(t, f, 0.9);
        }
        onsets.set(9, f, 0.4);
        onsets.set(10, f, 0.9);
        onsets.set(11, f, 0.4);
        let opts = TranscribeOptions {
            infer_onsets: false,
            melodia_trick: false,
            ..Default::default()
        };
        let events = output_to_notes_polyphonic(&frames, &onsets, &opts);
        assert_eq!(events.len(), 1, "{events:?}");
        let (s, e, midi, amp) = events[0];
        assert_eq!((s, e, midi), (10, 30, 60));
        assert!((amp - 0.9).abs() < 1e-6, "{amp}");
    }

    #[test]
    fn polyphonic_melodia_finds_onsetless_note() {
        // No onset peaks at all: melodia trick must still emit the note.
        let rows = 60usize;
        let cols = 88usize;
        let mut frames = mat(rows, cols, vec![0.0; rows * cols]);
        let onsets = mat(rows, cols, vec![0.0; rows * cols]);
        let f = 39usize;
        for t in 20..40 {
            frames.set(t, f, 0.8);
        }
        let opts = TranscribeOptions {
            infer_onsets: false,
            melodia_trick: true,
            ..Default::default()
        };
        let events = output_to_notes_polyphonic(&frames, &onsets, &opts);
        assert_eq!(events.len(), 1, "{events:?}");
        let (s, e, midi, _) = events[0];
        assert_eq!(midi, 60);
        assert!(
            (19..=21).contains(&s) && (39..=41).contains(&e),
            "({s},{e})"
        );
    }

    #[test]
    fn polyphonic_drops_short_notes() {
        let rows = 60usize;
        let cols = 88usize;
        let mut frames = mat(rows, cols, vec![0.0; rows * cols]);
        let mut onsets = mat(rows, cols, vec![0.0; rows * cols]);
        let f = 39usize;
        // 5-frame note < min_note_len (11)
        for t in 10..15 {
            frames.set(t, f, 0.9);
        }
        onsets.set(9, f, 0.4);
        onsets.set(10, f, 0.9);
        onsets.set(11, f, 0.4);
        let opts = TranscribeOptions {
            infer_onsets: false,
            melodia_trick: false,
            ..Default::default()
        };
        assert!(output_to_notes_polyphonic(&frames, &onsets, &opts).is_empty());
    }

    #[test]
    fn unwrap_trims_overlap_and_length() {
        // 3 fake windows of 172 frames x 2 freqs; value = window*1000+t.
        let fpw = 172usize;
        let nf = 2usize;
        let windows: Vec<Vec<f32>> = (0..3)
            .map(|w| (0..fpw * nf).map(|i| (w * 1000 + i / nf) as f32).collect())
            .collect();
        let m = unwrap_output(&windows, fpw, 10_000);
        assert_eq!(m.cols, nf);
        // target = floor(10000 * 86/22050) = 39; total keep = 3*142 = 426
        assert_eq!(m.rows, 39);
        // first row = window0 frame 15
        assert_eq!(m.get(0, 0), 15.0);
        // row 142 (if present) would be window1 frame 15; row 141 = w0 f156
        assert_eq!(m.get(38, 0), 15.0 + 38.0);
    }

    #[test]
    fn frames_to_time_matches_upstream() {
        let times = model_frames_to_time(400);
        // t[i] = i*256/22050 - offset*floor(i/172)
        let frame_dur = 256.0 / 22050.0;
        let off = frame_dur * (172.0 - 43844.0 / 256.0) + 0.0018;
        assert!((times[0] - 0.0).abs() < 1e-12);
        assert!((times[100] - 100.0 * frame_dur).abs() < 1e-9);
        assert!((times[200] - (200.0 * frame_dur - off)).abs() < 1e-9);
    }
}
