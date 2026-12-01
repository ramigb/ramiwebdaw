//! Zero-allocation polyphonic additive + band-noise resynthesis voice pool
//! for `Instrument::Resynth` tracks.
//!
//! - Preserves the source note's spectral envelope (body resonance / formants)
//!   across pitches so transposed notes do not sound chipmunked.
//! - Optionally crossfades a derived ~30 ms attack audio blob into the rebuilt
//!   body without ever modifying the source audio.
//! - Strictly POD + fixed-size arrays on the audio thread; any displaced
//!   `Arc<[f32]>` attack buffer is returned to the engine's retire ring so
//!   deallocation never happens in `process()`.

use std::f32::consts::{PI, SQRT_2};
use std::sync::Arc;

use crate::perform::{Follower, Gestures};

use rdaw_core::{ResynthModel, RESYNTH_MAX_ENV_POINTS, RESYNTH_MAX_PARTIALS, RESYNTH_NOISE_BANDS};

/// Octave band centers matching `rdaw_analysis::BAND_CENTERS`.
const BAND_CENTERS: [f32; RESYNTH_NOISE_BANDS] = [
    31.5, 63.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];

/// Maximum simultaneous polyphonic resynth voices.
pub const MAX_RESYNTH_VOICES: usize = 8;

/// One compiled partial inside [`ResynthPatch`] (fixed-size, zero heap).
#[derive(Debug, Clone, Copy)]
pub struct CompiledResynthPartial {
    pub freq_ratio: f32,
    pub gain: f32,
    pub peak_amp: f32,
    pub env: [f32; RESYNTH_MAX_ENV_POINTS],
}

impl Default for CompiledResynthPartial {
    fn default() -> Self {
        Self {
            freq_ratio: 1.0,
            gain: 0.0,
            peak_amp: 0.0,
            env: [0.0; RESYNTH_MAX_ENV_POINTS],
        }
    }
}

/// Pre-normalized RBJ bandpass biquad coefficients for one noise band.
#[derive(Debug, Clone, Copy, Default)]
struct BandCoeffs {
    enabled: bool,
    b0: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    inv_rms_gain: f32,
}

impl BandCoeffs {
    fn compute(fc: f32, sr: f32) -> Self {
        if sr <= 0.0 || fc * 2.0 >= sr {
            return Self::default();
        }
        let w0 = 2.0 * PI * fc / sr;
        let alpha = w0.sin() / (2.0 * SQRT_2);
        let a0 = 1.0 + alpha;
        let rms_gain = (PI * fc / (SQRT_2 * sr)).sqrt().max(1e-6);
        Self {
            enabled: true,
            b0: alpha / a0,
            b2: -alpha / a0,
            a1: -2.0 * w0.cos() / a0,
            a2: (1.0 - alpha) / a0,
            inv_rms_gain: 1.0 / rms_gain,
        }
    }
}

/// Compiled resynth instrument patch held by `EngineProject`.
#[derive(Debug, Clone)]
pub struct ResynthPatch {
    pub f0_hz: f32,
    pub root_key: u8,
    pub duration_sec: f32,
    pub num_partials: usize,
    pub num_env: usize,
    pub partials: [CompiledResynthPartial; RESYNTH_MAX_PARTIALS],
    pub num_noise: usize,
    pub noise_bands: [[f32; RESYNTH_NOISE_BANDS]; RESYNTH_MAX_ENV_POINTS],
    pub attack_buf: Option<Arc<[f32]>>,
    pub attack_ms: f32,
    pub brightness: f32,
    pub decay_stretch: f32,
    pub freeze_sec: Option<f32>,
}

impl ResynthPatch {
    /// Compile a document [`ResynthModel`] (+ optional decoded attack buffer)
    /// into a fixed-size [`ResynthPatch`], applying any active morph blend
    /// off the audio thread.
    pub fn compile(model: &ResynthModel, attack_buf: Option<Arc<[f32]>>) -> Self {
        let mut partials = [CompiledResynthPartial::default(); RESYNTH_MAX_PARTIALS];
        let morph = if model.morph_target.is_some() {
            model.morph_amount.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let target = model.morph_target.as_deref();

        let base_count = model.partials.len().min(RESYNTH_MAX_PARTIALS);
        let target_count = target.map_or(0, |t| t.partials.len().min(RESYNTH_MAX_PARTIALS));
        let num_partials = if morph > 0.0 {
            base_count.max(target_count).min(RESYNTH_MAX_PARTIALS)
        } else {
            base_count
        };

        let mut num_env = 2usize;
        for p in model.partials.iter().take(base_count) {
            num_env = num_env.max(p.env.len().min(RESYNTH_MAX_ENV_POINTS));
        }
        if let Some(t) = target {
            if morph > 0.0 {
                for p in t.partials.iter().take(target_count) {
                    num_env = num_env.max(p.env.len().min(RESYNTH_MAX_ENV_POINTS));
                }
            }
        }
        num_env = num_env.clamp(2, RESYNTH_MAX_ENV_POINTS);

        let sample_env = |src: &[f32], i: usize, n: usize| -> f32 {
            if src.is_empty() {
                return 0.0;
            }
            if src.len() == 1 || n <= 1 {
                return src[0];
            }
            let pos = (i as f32 / (n - 1) as f32) * (src.len() - 1) as f32;
            let idx0 = (pos.floor() as usize).min(src.len() - 1);
            let idx1 = (idx0 + 1).min(src.len() - 1);
            let frac = pos - idx0 as f32;
            src[idx0] * (1.0 - frac) + src[idx1] * frac
        };

        for (p_idx, slot) in partials.iter_mut().enumerate().take(num_partials) {
            let a = model.partials.get(p_idx);
            let b = target.and_then(|t| t.partials.get(p_idx));

            let ratio_a = a.map_or_else(|| (p_idx + 1) as f32, |p| p.freq_ratio);
            let ratio_b = b.map_or(ratio_a, |p| p.freq_ratio);
            let gain_a = a.map_or(0.0, |p| p.gain);
            let gain_b = b.map_or(0.0, |p| p.gain);

            slot.freq_ratio = ratio_a * (1.0 - morph) + ratio_b * morph;
            slot.gain = if morph > 0.0 {
                gain_a * (1.0 - morph) + gain_b * morph
            } else {
                gain_a
            };

            let mut pk = 0.0f32;
            for i in 0..num_env {
                let ea = a.map_or(0.0, |p| sample_env(&p.env, i, num_env));
                let eb = b.map_or(0.0, |p| sample_env(&p.env, i, num_env));
                let v = (ea * (1.0 - morph) + eb * morph).max(0.0);
                slot.env[i] = v;
                pk = pk.max(v);
            }
            slot.peak_amp = pk;
        }

        let mut noise_bands = [[0.0f32; RESYNTH_NOISE_BANDS]; RESYNTH_MAX_ENV_POINTS];
        let base_n = model.noise_bands.len().min(RESYNTH_MAX_ENV_POINTS);
        let targ_n = target.map_or(0, |t| t.noise_bands.len().min(RESYNTH_MAX_ENV_POINTS));
        let num_noise = if morph > 0.0 {
            base_n.max(targ_n)
        } else {
            base_n
        };
        if num_noise > 0 {
            for (i, row) in noise_bands.iter_mut().enumerate().take(num_noise) {
                let ra = if base_n > 0 {
                    model.noise_bands[i.min(base_n - 1)]
                } else {
                    [0.0; RESYNTH_NOISE_BANDS]
                };
                let rb = if targ_n > 0 {
                    target.unwrap().noise_bands[i.min(targ_n - 1)]
                } else {
                    [0.0; RESYNTH_NOISE_BANDS]
                };
                for (b, val) in row.iter_mut().enumerate() {
                    *val = (ra[b] * (1.0 - morph) + rb[b] * morph).max(0.0);
                }
            }
        }

        Self {
            f0_hz: model.f0_hz.clamp(20.0, 4000.0),
            root_key: model.root_key.min(127),
            duration_sec: model.duration_sec.clamp(0.02, 10.0),
            num_partials,
            num_env,
            partials,
            num_noise,
            noise_bands,
            attack_buf,
            attack_ms: model.attack_ms.clamp(0.0, 100.0),
            brightness: model.brightness.clamp(-12.0, 12.0),
            decay_stretch: model.decay_stretch.clamp(0.25, 4.0),
            freeze_sec: model.freeze_sec,
        }
    }

    /// Evaluate the source note's spectral envelope (body resonance curve) at
    /// `freq_hz` by piecewise-linear interpolation in log-frequency over the
    /// original partials `(freq_ratio * f0_hz, peak_amp)`.
    pub fn eval_spectral_env(&self, freq_hz: f32) -> f32 {
        if self.num_partials == 0 || freq_hz <= 0.0 {
            return 0.0;
        }
        let log_f = freq_hz.ln();
        let f0 = self.f0_hz;

        let first_f = (self.partials[0].freq_ratio * f0).max(1.0);
        let first_a = self.partials[0].peak_amp;
        if freq_hz <= first_f || self.num_partials == 1 {
            // Gentle sub-fundamental rolloff.
            let ratio = (freq_hz / first_f).clamp(0.25, 1.0);
            return first_a * ratio;
        }

        let last_idx = self.num_partials - 1;
        let last_f = (self.partials[last_idx].freq_ratio * f0).max(1.0);
        let last_a = self.partials[last_idx].peak_amp;
        if freq_hz >= last_f {
            // Gentle high-frequency rolloff above the highest measured partial.
            let octaves = (freq_hz / last_f).log2().max(0.0);
            return last_a * 0.5f32.powf(octaves);
        }

        for i in 0..last_idx {
            let fa = (self.partials[i].freq_ratio * f0).max(1.0);
            let fb = (self.partials[i + 1].freq_ratio * f0).max(fa + 1e-3);
            if freq_hz >= fa && freq_hz <= fb {
                let la = fa.ln();
                let lb = fb.ln();
                let t = ((log_f - la) / (lb - la).max(1e-6)).clamp(0.0, 1.0);
                return self.partials[i].peak_amp * (1.0 - t) + self.partials[i + 1].peak_amp * t;
            }
        }
        last_a
    }
}

/// One polyphonic resynth voice (zero heap allocations).
#[derive(Clone)]
struct ResynthVoice {
    active: bool,
    bus: usize,
    patch_idx: usize,
    delay: u32,
    off: u32,
    key: u8,
    vel: f32,
    age: u64,
    releasing: bool,
    release_gain: f32,
    sample_idx: usize,
    num_partials: usize,
    partial_freqs: [f32; RESYNTH_MAX_PARTIALS],
    partial_scales: [f32; RESYNTH_MAX_PARTIALS],
    phases: [f32; RESYNTH_MAX_PARTIALS],
    noise_rng: u64,
    noise_z1: [f32; RESYNTH_NOISE_BANDS],
    noise_z2: [f32; RESYNTH_NOISE_BANDS],
    attack_buf: Option<Arc<[f32]>>,
    /// The note's performed pitch/loudness gestures.
    follow: Follower,
}

impl Default for ResynthVoice {
    fn default() -> Self {
        Self {
            active: false,
            bus: 0,
            patch_idx: 0,
            delay: 0,
            off: u32::MAX,
            key: 60,
            vel: 0.0,
            age: 0,
            releasing: false,
            release_gain: 1.0,
            sample_idx: 0,
            num_partials: 0,
            partial_freqs: [0.0; RESYNTH_MAX_PARTIALS],
            partial_scales: [0.0; RESYNTH_MAX_PARTIALS],
            phases: [0.0; RESYNTH_MAX_PARTIALS],
            noise_rng: 0x5EED_CAFE_1234_5678,
            noise_z1: [0.0; RESYNTH_NOISE_BANDS],
            noise_z2: [0.0; RESYNTH_NOISE_BANDS],
            attack_buf: None,
            follow: Follower::default(),
        }
    }
}

/// Fixed-size pool of [`MAX_RESYNTH_VOICES`] resynth voices + precomputed
/// noise band-pass filter coefficients.
pub struct ResynthPool {
    voices: [ResynthVoice; MAX_RESYNTH_VOICES],
    bands: [BandCoeffs; RESYNTH_NOISE_BANDS],
    sample_rate: f32,
    seq: u64,
}

impl ResynthPool {
    pub fn new(sample_rate: u32) -> Self {
        let sr = (sample_rate.max(1)) as f32;
        Self {
            voices: std::array::from_fn(|_| ResynthVoice::default()),
            bands: std::array::from_fn(|b| BandCoeffs::compute(BAND_CENTERS[b], sr)),
            sample_rate: sr,
            seq: 0,
        }
    }

    /// Kill all voices (e.g. on stop/seek), calling `retire` on every displaced
    /// attack buffer so the audio thread never deallocates.
    pub fn clear(&mut self, mut retire: impl FnMut(Arc<[f32]>)) {
        for v in &mut self.voices {
            v.active = false;
            if let Some(buf) = v.attack_buf.take() {
                retire(buf);
            }
        }
    }

    /// Trigger a new note on `bus` using `patches[patch_idx]`, with sample-accurate
    /// block-offset `delay` and note-off countdown `off`.
    #[allow(clippy::too_many_arguments)]
    pub fn trigger(
        &mut self,
        bus: usize,
        patch_idx: usize,
        patch: &ResynthPatch,
        delay: u32,
        off: u32,
        key: u8,
        vel: f32,
        detune_semis: f32,
        gestures: Option<Gestures>,
        mut retire: impl FnMut(Arc<[f32]>),
    ) {
        self.seq = self.seq.wrapping_add(1);
        let age = self.seq;

        // Pick first inactive voice, else steal oldest.
        let slot_idx = self
            .voices
            .iter()
            .position(|v| !v.active)
            .unwrap_or_else(|| {
                self.voices
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, v)| v.age)
                    .map_or(0, |(i, _)| i)
            });

        let v = &mut self.voices[slot_idx];
        if let Some(old) = v.attack_buf.take() {
            retire(old);
        }

        let semis = (f32::from(key) - f32::from(patch.root_key)) + detune_semis;
        let pitch_ratio = 2.0f32.powf(semis / 12.0);
        let f0_play = patch.f0_hz * pitch_ratio;
        let nyquist = self.sample_rate * 0.48;

        v.active = true;
        v.bus = bus;
        v.patch_idx = patch_idx;
        v.delay = delay;
        v.off = off;
        v.key = key;
        v.vel = vel.clamp(0.0, 1.0);
        v.age = age;
        v.releasing = false;
        v.release_gain = 1.0;
        v.sample_idx = 0;
        v.num_partials = patch.num_partials.min(RESYNTH_MAX_PARTIALS);
        v.noise_rng = 0x5EED_CAFE_1234_5678u64 ^ (u64::from(key) << 32) ^ age;
        v.noise_z1 = [0.0; RESYNTH_NOISE_BANDS];
        v.noise_z2 = [0.0; RESYNTH_NOISE_BANDS];
        v.attack_buf = patch.attack_buf.clone();
        v.follow = Follower::new(gestures, self.sample_rate as u32);

        for p in 0..v.num_partials {
            let part = &patch.partials[p];
            let f_orig = part.freq_ratio * patch.f0_hz;
            let f_new = part.freq_ratio * f0_play;
            v.phases[p] = 0.0;
            v.partial_freqs[p] = f_new;
            if f_new <= 0.0 || f_new >= nyquist || part.gain <= 0.0 {
                v.partial_scales[p] = 0.0;
            } else {
                // Spectral envelope (formant) preservation:
                // keep the source body resonance fixed while partials move.
                let env_orig = patch.eval_spectral_env(f_orig);
                let env_new = patch.eval_spectral_env(f_new);
                let formant_scale = if env_orig > 1e-5 {
                    (env_new / env_orig).clamp(0.02, 6.0)
                } else {
                    1.0
                };
                // Brightness tilt in dB/octave relative to f0_play.
                let oct = (f_new / f0_play.max(1.0)).max(1.0).log2();
                let bright_scale = 10.0f32.powf((patch.brightness * oct) / 20.0);
                v.partial_scales[p] = part.gain * formant_scale * bright_scale;
            }
        }
    }

    /// Render one frame for every active voice, accumulating mono sample
    /// via `emit(bus, sample)`.
    pub fn render_sample(
        &mut self,
        patches: &[ResynthPatch],
        mut emit: impl FnMut(usize, f32),
        mut retire: impl FnMut(Arc<[f32]>),
    ) {
        let sr = self.sample_rate;
        let inv_sr = 1.0 / sr;
        let release_step = 1.0 / (0.025 * sr).max(1.0); // 25 ms smooth release
        let nyquist = sr * 0.48;

        for v in &mut self.voices {
            if !v.active {
                continue;
            }
            if v.off == 0 {
                v.releasing = true;
            } else {
                v.off = v.off.saturating_sub(1);
            }
            if v.delay > 0 {
                v.delay -= 1;
                continue;
            }
            let Some(patch) = patches.get(v.patch_idx) else {
                v.active = false;
                if let Some(old) = v.attack_buf.take() {
                    retire(old);
                }
                continue;
            };

            let (ratio, expr) = v.follow.next();
            let ratio = ratio as f32;
            let t_sec = v.sample_idx as f32 * inv_sr;
            let stretch = patch.decay_stretch.max(0.05);
            let t_env = match patch.freeze_sec {
                Some(ft) => ft.clamp(0.0, patch.duration_sec),
                None => t_sec / stretch,
            };

            // Past note duration (when not frozen) -> release & stop.
            if patch.freeze_sec.is_none() && t_env >= patch.duration_sec {
                v.releasing = true;
            }

            let env_pos = if patch.duration_sec > 0.0 && patch.num_env > 1 {
                ((t_env / patch.duration_sec).clamp(0.0, 1.0)) * (patch.num_env - 1) as f32
            } else {
                0.0
            };
            let e0 = (env_pos.floor() as usize).min(patch.num_env.saturating_sub(1));
            let e1 = (e0 + 1).min(patch.num_env.saturating_sub(1));
            let efrac = env_pos - e0 as f32;

            // 1. Additive sinusoidal partials.
            let mut body = 0.0f32;
            let n_p = v.num_partials.min(patch.num_partials);
            for p in 0..n_p {
                let scale = v.partial_scales[p];
                if scale <= 1e-6 {
                    continue;
                }
                // shortcut: a bend moves partial pitch only; formant scales stay at
                // their trigger values (drift on big bends), revisit if bends sound thin.
                let freq = v.partial_freqs[p] * ratio;
                let env =
                    patch.partials[p].env[e0] * (1.0 - efrac) + patch.partials[p].env[e1] * efrac;
                let amp = env * scale;
                // A partial bent up to Nyquist would alias: mute it while it is there.
                // shortcut: partials already past Nyquist at trigger stay silent even
                // when a bend takes them back down; fine unless deep downward bends thin out.
                if amp > 1e-6 && freq < nyquist {
                    body += amp * v.phases[p].sin();
                }
                v.phases[p] += 2.0 * PI * freq * inv_sr;
                if v.phases[p] > 2.0 * PI {
                    v.phases[p] -= 2.0 * PI;
                }
            }

            // 2. Band-pass shaped deterministic noise.
            if patch.num_noise > 0 {
                let npos = if patch.duration_sec > 0.0 && patch.num_noise > 1 {
                    ((t_env / patch.duration_sec).clamp(0.0, 1.0)) * (patch.num_noise - 1) as f32
                } else {
                    0.0
                };
                let n0 = (npos.floor() as usize).min(patch.num_noise - 1);
                let n1 = (n0 + 1).min(patch.num_noise - 1);
                let nfrac = npos - n0 as f32;

                // Splitmix64 step -> unit-RMS white noise.
                v.noise_rng = v.noise_rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
                let mut z = v.noise_rng;
                z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                z ^= z >> 31;
                let u = ((z >> 40) as f32) * (1.0 / ((1u32 << 24) as f32));
                let w = (2.0 * u - 1.0) * 1.732_050_8;

                for b in 0..RESYNTH_NOISE_BANDS {
                    let c = &self.bands[b];
                    if !c.enabled {
                        continue;
                    }
                    let y = c.b0 * w + v.noise_z1[b];
                    v.noise_z1[b] = -c.a1 * y + v.noise_z2[b];
                    v.noise_z2[b] = c.b2 * w - c.a2 * y;
                    let env =
                        patch.noise_bands[n0][b] * (1.0 - nfrac) + patch.noise_bands[n1][b] * nfrac;
                    if env > 1e-6 {
                        body += y * c.inv_rms_gain * env;
                    }
                }
            }

            // 3. Attack splice crossfade (first `attack_ms` ms).
            let mut sample = body;
            if let Some(ref atk) = v.attack_buf {
                let atk_len = ((patch.attack_ms * 0.001 * sr).round() as usize).min(atk.len());
                if atk_len > 0 && v.sample_idx < atk_len {
                    let atk_s = atk[v.sample_idx];
                    let xfade = (atk_len / 3).max(1).min((0.008 * sr) as usize);
                    let xfade_start = atk_len.saturating_sub(xfade);
                    if v.sample_idx < xfade_start {
                        sample = atk_s;
                    } else {
                        let alpha = (v.sample_idx - xfade_start) as f32 / xfade as f32;
                        sample = atk_s * (1.0 - alpha) + body * alpha;
                    }
                }
            }

            // 4. Velocity + smooth release.
            if v.releasing {
                v.release_gain -= release_step;
                if v.release_gain <= 0.0 {
                    v.active = false;
                    if let Some(old) = v.attack_buf.take() {
                        retire(old);
                    }
                    continue;
                }
            }

            let out = (sample * v.vel * v.release_gain * expr).clamp(-1.5, 1.5);
            v.sample_idx += 1;
            emit(v.bus, out);
        }
    }
}
