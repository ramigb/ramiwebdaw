//! CLAP audio + text embeddings in a shared space.
//!
//! Wraps the Xenova int8 ONNX export of `laion/clap-htsat-unfused` (pinned in
//! `models.toml` as the `clap` model). [`Clap::embed_audio`] turns mono 48 kHz
//! audio into a 512-dim vector and [`Clap::embed_text`] does the same for a
//! text query; cosine similarity between the two ranks audio by vibe.
//!
//! The audio frontend mirrors `transformers`' `ClapFeatureExtractor`
//! non-fusion path (`truncation="rand_trunc"`, verified against transformers
//! 5.2.0 `models/clap/feature_extraction_clap.py` + `audio_utils.py`):
//!
//! - waveform is first sized to exactly 480_000 samples (10 s @ 48 kHz):
//!   shorter inputs use the config's `repeatpad` — the clip is tiled
//!   `floor(480000/len)` times, then zero-padded to 480000 — and longer
//!   inputs are cropped. HF crops at a random offset (`rand_trunc`); we use a
//!   fixed offset of 0 so embeddings are deterministic.
//! - STFT: n_fft/frame_length 1024, hop 480, periodic Hann window
//!   (`np.hanning(1025)[:-1]`), `center=True` with `pad_mode="reflect"`
//!   (512 samples mirrored each side, edge excluded) → 1001 frames,
//!   power spectrum (|X|^2, one-sided 513 bins).
//! - mel: 64 filters, 50–14000 Hz, `mel_scale="slaney"` + `norm="slaney"`
//!   (the non-fusion path uses `mel_filters_slaney`, confirmed in
//!   `ClapFeatureExtractor.__init__`/`_np_extract_fbank_features`).
//! - log: `10*log10(max(x, 1e-10))` (`log_mel="dB"`, `reference=1.0`,
//!   `min_value=1e-10`, `top_db=None`) — a floor of -100 dB, no range clip.
//! - layout [frames, mels] → tensor [1, 1, 1001, 64].
//!
//! ONNX graph signatures (verified by inspecting the exported models):
//! audio `input_features` f32 [batch, 1, 1001, 64] → `audio_embeds` f32
//! [batch, 512]; text `input_ids` i64 [batch, seq] → `text_embeds` f32
//! [batch, 512] (this export takes no `attention_mask`).

use std::f64::consts::PI;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use ort::session::Session;
use ort::value::Tensor;
use rustfft::num_complex::Complex64;
use rustfft::{Fft, FftPlanner};
use tokenizers::Tokenizer;

use crate::{session, MlError};

/// Embedding dimensionality produced by [`Clap::embed_audio`] and
/// [`Clap::embed_text`].
pub const EMBED_DIM: usize = 512;

const SAMPLE_RATE: usize = 48_000;
/// Target clip length: 10 s @ 48 kHz (`nb_max_samples` in
/// preprocessor_config.json). Public (doc-hidden) so decode callers
/// can bound the read to the window the model actually embeds.
#[doc(hidden)]
pub const MAX_SAMPLES: usize = 480_000;
const N_FFT: usize = 1024;
const HOP: usize = 480;
const N_BINS: usize = N_FFT / 2 + 1; // 513
/// STFT frames: 1 + (MAX_SAMPLES + N_FFT - N_FFT) / HOP = 1001.
#[doc(hidden)]
pub const CLAP_FRAMES: usize = 1 + MAX_SAMPLES / HOP;
/// Mel bands (`feature_size` in preprocessor_config.json).
#[doc(hidden)]
pub const CLAP_MELS: usize = 64;
/// Reflect pad on each side when `center=True` (frame_length // 2).
const PAD: usize = N_FFT / 2;
const FREQ_MIN: f64 = 50.0;
const FREQ_MAX: f64 = 14_000.0;

const AUDIO_ONNX: &str = "onnx/audio_model_quantized.onnx";
const TEXT_ONNX: &str = "onnx/text_model_quantized.onnx";
const TOKENIZER_JSON: &str = "tokenizer.json";

/// CLAP audio + text encoders sharing one 512-dim embedding space.
///
/// Load once (session setup compiles the ONNX graphs and is expensive) and
/// reuse; not real-time safe — call from worker threads only.
///
/// The two halves load independently: [`Clap::load_audio`] takes just the
/// audio session (index jobs never embed text, so they skip the ~126 MB
/// text model) and [`Clap::load_text`] takes just the text session +
/// tokenizer (a vibe-search query never embeds audio). [`Clap::load`]
/// loads all three. Calling the embed method whose half was not loaded
/// is an [`MlError::InvalidInput`] naming the loader to use.
pub struct Clap {
    audio: Option<Session>,
    text: Option<Session>,
    tokenizer: Option<Tokenizer>,
}

impl Clap {
    /// Loads both ONNX sessions and the tokenizer from `dir` (the model
    /// directory, i.e. `models_dir().join("clap")`).
    ///
    /// Fails with [`MlError::ModelNotDownloaded`] — telling the caller to run
    /// `download_model` or `scripts/fetch-models.sh` — when any of
    /// `onnx/audio_model_quantized.onnx`, `onnx/text_model_quantized.onnx`,
    /// or `tokenizer.json` is missing under `dir`.
    pub fn load(dir: &Path) -> Result<Clap, MlError> {
        need_files(dir, &[AUDIO_ONNX, TEXT_ONNX, TOKENIZER_JSON])?;
        let mut clap = Clap::load_audio(dir)?;
        clap.load_text_in(dir)?;
        Ok(clap)
    }

    /// Loads only the audio encoder — what embedding-index jobs need.
    /// [`Clap::embed_text`] on the result errors naming this loader.
    pub fn load_audio(dir: &Path) -> Result<Clap, MlError> {
        need_files(dir, &[AUDIO_ONNX])?;
        let audio = session(&dir.join(AUDIO_ONNX))?;
        Ok(Clap {
            audio: Some(audio),
            text: None,
            tokenizer: None,
        })
    }

    /// Loads only the text encoder + tokenizer — what a vibe-search
    /// query needs; the audio session is never touched.
    /// [`Clap::embed_audio`] on the result errors naming this loader.
    pub fn load_text(dir: &Path) -> Result<Clap, MlError> {
        let mut clap = Clap {
            audio: None,
            text: None,
            tokenizer: None,
        };
        clap.load_text_in(dir)?;
        Ok(clap)
    }

    /// The shared text-session + tokenizer load behind [`Clap::load`]
    /// and [`Clap::load_text`]. File check first so a missing file is a
    /// [`MlError::ModelNotDownloaded`], not a session/parse error.
    fn load_text_in(&mut self, dir: &Path) -> Result<(), MlError> {
        need_files(dir, &[TEXT_ONNX, TOKENIZER_JSON])?;
        self.text = Some(session(&dir.join(TEXT_ONNX))?);
        let tokenizer_path = dir.join(TOKENIZER_JSON);
        self.tokenizer =
            Some(
                Tokenizer::from_file(&tokenizer_path).map_err(|e| MlError::Tokenizer {
                    path: tokenizer_path,
                    message: format!("failed to load tokenizer.json: {e}"),
                })?,
            );
        Ok(())
    }

    /// Embeds a mono 48 kHz clip into the shared CLAP space.
    ///
    /// `mono_48k` is decoded, resampled-to-48k, mono-mixed PCM in [-1, 1] —
    /// this crate does no file decoding. Clips shorter than 10 s are
    /// repeat-padded (tiled, then zero-padded); longer ones use the first
    /// 10 s. Empty input is an error. The returned vector is L2-normalized;
    /// compare against [`Clap::embed_text`] with [`cosine`].
    pub fn embed_audio(&mut self, mono_48k: &[f32]) -> Result<[f32; EMBED_DIM], MlError> {
        if mono_48k.is_empty() {
            return Err(MlError::InvalidInput {
                message: "embed_audio got an empty clip: pass mono 48 kHz PCM samples (any length up to ~10 s used)".to_string(),
            });
        }
        if mono_48k.iter().any(|s| !s.is_finite()) {
            return Err(MlError::InvalidInput {
                message: "embed_audio got NaN/inf samples: pass finite mono 48 kHz PCM in [-1, 1]"
                    .to_string(),
            });
        }
        let audio = self.audio.as_mut().ok_or_else(|| MlError::InvalidInput {
            message: "this Clap has no audio session (loaded with Clap::load_text): reload with Clap::load or Clap::load_audio to embed audio".to_string(),
        })?;
        let feats = log_mel_features(mono_48k);
        let input = Tensor::from_array((
            [1usize, 1, CLAP_FRAMES, CLAP_MELS],
            feats.into_boxed_slice(),
        ))
        .map_err(|e| MlError::Ort(format!("building input_features tensor: {e}")))?;
        let mut outputs = audio
            .run(ort::inputs!["input_features" => input])
            .map_err(|e| MlError::Ort(format!("audio embed inference failed: {e}")))?;
        let value = outputs.remove("audio_embeds").ok_or_else(|| {
            MlError::Ort(format!(
                "audio model has no \"audio_embeds\" output (has: {}); wrong or corrupt ONNX file?",
                outputs.keys().collect::<Vec<_>>().join(", ")
            ))
        })?;
        let (_shape, data) = value
            .try_extract_tensor::<f32>()
            .map_err(|e| MlError::Ort(format!("reading audio_embeds output: {e}")))?;
        l2_normalize(data)
    }

    /// Embeds a text query (e.g. `"kick drum"`) into the shared CLAP space.
    ///
    /// The tokenizer applies RoBERTa byte-level BPE with `<s>…</s>` via its
    /// post-processor. Empty/whitespace-only input is an error. The returned
    /// vector is L2-normalized; compare against [`Clap::embed_audio`] with
    /// [`cosine`].
    pub fn embed_text(&mut self, text: &str) -> Result<[f32; EMBED_DIM], MlError> {
        if text.trim().is_empty() {
            return Err(MlError::InvalidInput {
                message: "embed_text got an empty string: pass a non-empty description like \"kick drum\"".to_string(),
            });
        }
        let (text_session, tokenizer) = match (&mut self.text, &self.tokenizer) {
            (Some(t), Some(k)) => (t, k),
            _ => {
                return Err(MlError::InvalidInput {
                    message: "this Clap has no text session (loaded with Clap::load_audio): reload with Clap::load or Clap::load_text to embed text".to_string(),
                })
            }
        };
        let encoding = tokenizer
            .encode(text, true)
            .map_err(|e| MlError::Tokenizer {
                path: PathBuf::from(TOKENIZER_JSON),
                message: format!("failed to tokenize text {text:?}: {e}"),
            })?;
        let ids: Vec<i64> = encoding.get_ids().iter().map(|&id| i64::from(id)).collect();
        let len = ids.len();
        let input = Tensor::from_array(([1usize, len], ids.into_boxed_slice()))
            .map_err(|e| MlError::Ort(format!("building input_ids tensor: {e}")))?;
        let mut outputs = text_session
            .run(ort::inputs!["input_ids" => input])
            .map_err(|e| MlError::Ort(format!("text embed inference failed: {e}")))?;
        let value = outputs.remove("text_embeds").ok_or_else(|| {
            MlError::Ort(format!(
                "text model has no \"text_embeds\" output (has: {}); wrong or corrupt ONNX file?",
                outputs.keys().collect::<Vec<_>>().join(", ")
            ))
        })?;
        let (_shape, data) = value
            .try_extract_tensor::<f32>()
            .map_err(|e| MlError::Ort(format!("reading text_embeds output: {e}")))?;
        l2_normalize(data)
    }
}

/// The loaders' shared file gate: every `dir`-relative file must exist
/// or the model counts as not downloaded.
fn need_files(dir: &Path, files: &[&str]) -> Result<(), MlError> {
    if files.iter().any(|f| !dir.join(f).is_file()) {
        return Err(MlError::ModelNotDownloaded {
            name: "clap".to_string(),
        });
    }
    Ok(())
}

/// Cosine similarity of two L2-normalized embeddings (their dot product).
///
/// Inputs are expected to come from [`Clap::embed_audio`]/[`Clap::embed_text`]
/// (already unit-norm); for arbitrary vectors this returns the unnormalized
/// dot product.
pub fn cosine(a: &[f32; EMBED_DIM], b: &[f32; EMBED_DIM]) -> f32 {
    a.iter().zip(b.iter()).map(|(x, y)| x * y).sum()
}

fn l2_normalize(data: &[f32]) -> Result<[f32; EMBED_DIM], MlError> {
    if data.len() != EMBED_DIM {
        return Err(MlError::Ort(format!(
            "expected a {EMBED_DIM}-dim embedding output, got {} elements",
            data.len()
        )));
    }
    let norm = data.iter().map(|x| x * x).sum::<f32>().sqrt();
    if !norm.is_finite() || norm < f32::EPSILON {
        return Err(MlError::Ort(
            "model returned a zero/non-finite embedding; cannot normalize".to_string(),
        ));
    }
    let mut out = [0.0f32; EMBED_DIM];
    for (o, &x) in out.iter_mut().zip(data) {
        *o = x / norm;
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Audio frontend (transformers ClapFeatureExtractor, non-fusion path)
// ---------------------------------------------------------------------------

/// Sizes `waveform` to exactly [`MAX_SAMPLES`].
///
/// Shorter: `repeatpad` — tiled `floor(MAX/len)` times then zero-padded
/// (matches `_get_input_mel` in feature_extraction_clap.py). Longer: the
/// config's `rand_trunc` picks a random 10 s crop; we take a fixed offset of
/// 0 instead so embeddings are deterministic.
#[doc(hidden)]
pub fn pad_to_max_len(waveform: &[f32]) -> Vec<f32> {
    let mut out = Vec::with_capacity(MAX_SAMPLES);
    if waveform.len() >= MAX_SAMPLES {
        out.extend_from_slice(&waveform[..MAX_SAMPLES]);
    } else if !waveform.is_empty() {
        let n_repeat = MAX_SAMPLES / waveform.len();
        for _ in 0..n_repeat {
            out.extend_from_slice(waveform);
        }
        out.resize(MAX_SAMPLES, 0.0);
    } else {
        out.resize(MAX_SAMPLES, 0.0);
    }
    debug_assert_eq!(out.len(), MAX_SAMPLES);
    out
}

/// Slaney mel scale (transformers `hertz_to_mel`, `mel_scale="slaney"`):
/// linear 3f/200 below 1 kHz, then `15 + ln(f/1000)·27/ln(6.4)`.
fn hertz_to_mel(f: f64) -> f64 {
    if f >= 1000.0 {
        15.0 + (f / 1000.0).ln() * (27.0 / 6.4_f64.ln())
    } else {
        3.0 * f / 200.0
    }
}

fn mel_to_hertz(m: f64) -> f64 {
    if m >= 15.0 {
        1000.0 * ((6.4_f64.ln() / 27.0) * (m - 15.0)).exp()
    } else {
        200.0 * m / 3.0
    }
}

/// Shared frontend state: FFT plan, periodic Hann window, slaney mel bank
/// (transposed as [mel][bin] for contiguous dots), and the 66 filter edge
/// frequencies in Hz.
struct Frontend {
    fft: Arc<dyn Fft<f64>>,
    scratch_len: usize,
    window: Vec<f64>,
    mel_t: Vec<f64>,
    edges: Vec<f64>,
}

fn frontend() -> &'static Frontend {
    static FRONTEND: OnceLock<Frontend> = OnceLock::new();
    FRONTEND.get_or_init(Frontend::new)
}

impl Frontend {
    fn new() -> Self {
        let mut planner = FftPlanner::<f64>::new();
        let fft = planner.plan_fft_forward(N_FFT);
        let scratch_len = fft.get_inplace_scratch_len();

        // np.hanning(N_FFT + 1)[:-1] == periodic Hann.
        let window: Vec<f64> = (0..N_FFT)
            .map(|n| 0.5 - 0.5 * (2.0 * PI * n as f64 / N_FFT as f64).cos())
            .collect();

        // mel_filter_bank(513, 64, 50, 14000, 48000, norm="slaney",
        // mel_scale="slaney"): 66 triangular filter nodes spaced linearly on
        // the slaney mel axis, evaluated at each FFT bin frequency, then
        // area-normalized by enorm = 2/(f[m+2]-f[m]).
        let mel_lo = hertz_to_mel(FREQ_MIN);
        let mel_hi = hertz_to_mel(FREQ_MAX);
        let edges: Vec<f64> = (0..CLAP_MELS + 2)
            .map(|i| mel_to_hertz(mel_lo + (mel_hi - mel_lo) * i as f64 / (CLAP_MELS + 1) as f64))
            .collect();
        let bin_hz = SAMPLE_RATE as f64 / N_FFT as f64;
        let mut mel_t = vec![0.0f64; CLAP_MELS * N_BINS];
        for m in 0..CLAP_MELS {
            let (l, c, r) = (edges[m], edges[m + 1], edges[m + 2]);
            let enorm = 2.0 / (r - l);
            for k in 0..N_BINS {
                let f = k as f64 * bin_hz;
                let w = ((f - l) / (c - l)).min((r - f) / (r - c)).max(0.0);
                mel_t[m * N_BINS + k] = w * enorm;
            }
        }

        Frontend {
            fft,
            scratch_len,
            window,
            mel_t,
            edges,
        }
    }

    /// log-mel spectrogram of a full-size (`MAX_SAMPLES`) waveform,
    /// returning FRAMES×MELS values in [frame][mel] row-major order.
    /// Mirrors `audio_utils.spectrogram(...)` + `power_to_db`.
    fn log_mel(&self, waveform: &[f32]) -> Vec<f32> {
        debug_assert_eq!(waveform.len(), MAX_SAMPLES);

        // center=True, pad_mode="reflect": 512 mirrored samples each side,
        // edge excluded (np.pad 'reflect': left = x[PAD..1] reversed,
        // right = x[len-2 .. len-2-PAD] reversed).
        let mut padded = vec![0.0f64; waveform.len() + 2 * PAD];
        for i in 0..PAD {
            padded[i] = f64::from(waveform[PAD - i]);
        }
        for (i, &s) in waveform.iter().enumerate() {
            padded[PAD + i] = f64::from(s);
        }
        for j in 0..PAD {
            padded[PAD + waveform.len() + j] = f64::from(waveform[waveform.len() - 2 - j]);
        }

        let mut buf = vec![Complex64::ZERO; N_FFT];
        let mut scratch = vec![Complex64::ZERO; self.scratch_len];
        let mut power = vec![0.0f64; CLAP_FRAMES * N_BINS];
        for frame in 0..CLAP_FRAMES {
            let start = frame * HOP;
            for i in 0..N_FFT {
                buf[i] = Complex64::new(padded[start + i] * self.window[i], 0.0);
            }
            self.fft.process_with_scratch(&mut buf, &mut scratch);
            for (k, c) in buf.iter().take(N_BINS).enumerate() {
                power[frame * N_BINS + k] = c.norm_sqr();
            }
        }

        // mel projection floored at mel_floor=1e-10, then
        // 10*log10(x) (power_to_db, reference 1.0, min 1e-10, no top_db).
        let mut out = vec![0.0f32; CLAP_FRAMES * CLAP_MELS];
        for frame in 0..CLAP_FRAMES {
            let p = &power[frame * N_BINS..(frame + 1) * N_BINS];
            for m in 0..CLAP_MELS {
                let w = &self.mel_t[m * N_BINS..(m + 1) * N_BINS];
                let mut s = 0.0f64;
                for (k, &pv) in p.iter().enumerate() {
                    s += w[k] * pv;
                }
                out[frame * CLAP_MELS + m] = (10.0 * s.max(1e-10).log10()) as f32;
            }
        }
        out
    }
}

/// Repeatpad/truncate + log-mel frontend on a mono 48 kHz clip.
///
/// Returns `CLAP_FRAMES * CLAP_MELS` (`[1001, 64]` row-major) dB values —
/// the contents of the model's `input_features` tensor. Exposed (doc-hidden)
/// for tests; callers should use [`Clap::embed_audio`]. Returns an empty vec
/// for empty input (public entry points reject empties first).
#[doc(hidden)]
pub fn log_mel_features(mono_48k: &[f32]) -> Vec<f32> {
    if mono_48k.is_empty() {
        return Vec::new();
    }
    let waveform = pad_to_max_len(mono_48k);
    frontend().log_mel(&waveform)
}

/// The 66 triangular mel filter node frequencies in Hz
/// (`filter_freqs` of the slaney bank), doc-hidden for tests.
#[doc(hidden)]
pub fn mel_filter_edges() -> &'static [f64] {
    &frontend().edges
}
