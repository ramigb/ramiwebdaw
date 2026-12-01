//! DVN-1 "Osmium" voice DSP: a Faust-inspired virtual-analog signal
//! network embedded as hand-written real-time Rust.
//!
//! The filter is the zero-delay-feedback four-pole ladder topology
//! published in Faust's `vaeffects.lib` as `moogLadder` (Eric Tarr,
//! MIT-style STK-4.3 license). The surrounding voice — PolyBLEP
//! oscillators, nonlinear mixer drive, noise, key-synced LFOs,
//! modulation matrix, deterministic per-voice drift and stereo spread —
//! is native Rust so pitch, modulation and voice state can move at
//! audio rate without the block-rate controls of the Faust 2.20 Rust
//! backend. Everything here is fixed-state POD: no allocation, locks,
//! I/O or logging.

use crate::compile::SynthPatch;

/// Flush-to-zero bound for recursive state (ladder/noise one-pole).
#[inline]
fn flush(x: f32) -> f32 {
    if x.abs() < 1e-20 {
        0.0
    } else {
        x
    }
}

/// PolyBLEP residual at phase `t` (0..1) with per-frame increment `dt`.
#[inline]
fn poly_blep(t: f64, dt: f64) -> f64 {
    if t < dt {
        let x = t / dt;
        x + x - x * x - 1.0
    } else if t > 1.0 - dt {
        let x = (t - 1.0) / dt;
        x * x + x + x + 1.0
    } else {
        0.0
    }
}

/// One anti-aliased oscillator sample. Wave ids follow the synth param
/// registry: 0 sine, 1 saw, 2 square (variable width), 3 triangle.
/// Triangle is naive — its harmonic energy falls fast enough that the
/// residual aliasing is musically negligible at keyboard pitches.
#[inline]
fn oscillator(wave: u8, phase: f64, dt: f64, pw: f32) -> f32 {
    match wave {
        0 => (phase * std::f64::consts::TAU).sin() as f32,
        1 => (2.0 * phase - 1.0 - poly_blep(phase, dt)) as f32,
        3 => (1.0 - 4.0 * (phase - 0.5).abs()) as f32,
        _ => {
            let pw = f64::from(pw.clamp(0.05, 0.95));
            let naive = if phase < pw { 1.0 } else { -1.0 };
            // rem_euclid, not fract: fract keeps the sign, so phase < pw fed
            // poly_blep a negative t and blew the wave up. Subtracting the
            // pulse's own mean (2pw − 1) keeps narrow widths and PWM free of DC.
            (naive + poly_blep(phase, dt)
                - poly_blep((phase - pw).rem_euclid(1.0), dt)
                - (2.0 * pw - 1.0)) as f32
        }
    }
}

/// Small deterministic integer hash (splitmix-style finalizer). Used
/// for noise and per-voice analog drift — deterministic across renders,
/// never random state from the operating system.
#[inline]
fn hash32(mut x: u32) -> u32 {
    x = x.wrapping_add(0x9e37_79b9);
    x = (x ^ (x >> 16)).wrapping_mul(0x21f0_aaad);
    x = (x ^ (x >> 15)).wrapping_mul(0x735a_2d97);
    x ^ (x >> 15)
}

/// A unit-ish bipolar noise sample from a xorshift32 state.
#[inline]
fn noise_u32(state: &mut u32) -> f32 {
    let mut x = (*state).max(1);
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *state = x;
    // Use the top 24 bits as a mantissa-scaled value in roughly −1..1.
    ((x >> 8) as f32 / 8_388_608.0) - 1.0
}

/// Key-synced LFO with a deterministic sample-and-hold random shape.
/// Output is bipolar except shape 4, whose held values are also
/// bipolar (−1..1).
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Lfo {
    phase: f64,
    held: f32,
    rng: u32,
}

impl Lfo {
    fn seed(&mut self, seed: u32) {
        self.rng = seed.max(1);
        self.held = noise_u32(&mut self.rng);
    }

    /// Emit one bipolar LFO sample and advance `rate` Hz at `sr`.
    fn next(&mut self, shape: u8, rate: f32, sr: u32) -> f32 {
        let t = self.phase;
        let v = match shape {
            0 => (t * std::f64::consts::TAU).sin() as f32,
            1 => (1.0 - 4.0 * (t - 0.5).abs()) as f32,
            2 => (2.0 * t - 1.0) as f32,
            3 => {
                if t < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
            _ => self.held,
        };
        self.phase += f64::from(rate.max(0.0)) / f64::from(sr.max(1));
        if self.phase >= 1.0 {
            self.phase = self.phase.fract();
            self.held = noise_u32(&mut self.rng);
        }
        v
    }
}

/// Faust `moogLadder` translated to scalar Rust state. `z1` is the
/// first ladder stage and `z4` the output stage; the update order is
/// the exact letrec solution the Faust compiler emits, including the
/// `g` weighted feedback estimate that keeps the resonance stable as
/// cutoff moves.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Ladder {
    z1: f32,
    z2: f32,
    z3: f32,
    z4: f32,
}

impl Ladder {
    /// Process one sample through the four-pole ladder. `resonance` is
    /// the public 0..1 control mapped onto the Faust model's Q range
    /// 0.707..25 — values near 1 self-resonate but stay bounded because
    /// the mixer soft-clips the input.
    fn process(&mut self, x: f32, cutoff_hz: f32, resonance: f32, sr: u32) -> f32 {
        let sr = sr.max(1) as f32;
        let freq = cutoff_hz.clamp(20.0, (sr * 0.42).min(20_000.0));
        // Faust moogLadder's normalized-frequency relation:
        // freq = 2·10^(3·norm+1), inverted here so callers keep Hz.
        let norm = ((freq / 2.0).log10() - 1.0) / 3.0;
        let norm = norm.clamp(0.0, 1.0);
        let q = 0.707 + resonance.clamp(0.0, 1.0) * (25.0 - 0.707);
        let k = (3.9 - norm.powf(0.2) * 0.9) * (q - 0.707) / (25.0 - 0.707);
        let g = (std::f32::consts::PI * freq / sr).tan();
        let b = g / (1.0 + g);
        let g2 = g * g;
        let g3 = g2 * g;
        let g4 = g2 * g2;
        let a = 1.0 / (1.0 + k * g4);

        let feedback = self.z4 + g * self.z3 + g2 * self.z2 + g3 * self.z1;
        let input = a * (x - k * feedback);
        let d1 = input - self.z1;
        let d2 = self.z1 + b * d1 - self.z2;
        let d3 = self.z2 + b * d2 - self.z3;
        let d4 = self.z3 + b * d3 - self.z4;
        let out = self.z4 + b * d4;
        self.z1 = flush(self.z1 + 2.0 * b * d1);
        self.z2 = flush(self.z2 + 2.0 * b * d2);
        self.z3 = flush(self.z3 + 2.0 * b * d3);
        self.z4 = flush(self.z4 + 2.0 * b * d4);
        out
    }
}

/// The accumulated modulation-matrix offsets for one sample, already
/// scaled into musically useful units. `pitch`/`osc2_pitch` are
/// semitones, `cutoff` octaves; the rest are plain control offsets.
#[derive(Debug, Default, Clone, Copy)]
struct Mods {
    pitch: f32,
    osc2_pitch: f32,
    pwm: f32,
    cutoff: f32,
    resonance: f32,
    drive: f32,
    pan: f32,
    amp: f32,
}

/// Per-voice Osmium state. Reset at a real trigger; a mono legato
/// handoff intentionally keeps every piece of it running, like an
/// analog voice whose envelopes and oscillator phases are not restarted.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct OsmiumState {
    osc1_phase: f64,
    osc2_phase: f64,
    sub_phase: f64,
    noise_rng: u32,
    noise_lp: f32,
    dc_x1: f32,
    dc_y1: f32,
    lfo1: Lfo,
    lfo2: Lfo,
    ladder: Ladder,
    drift_pitch1: f32,
    drift_pitch2: f32,
    drift_cutoff: f32,
    drift_level: f32,
    spread_pan: f32,
    random_source: f32,
}

impl OsmiumState {
    /// Build deterministic per-note state from the voice trigger's
    /// sequence, patch and key. The offsets are deliberately tiny —
    /// cents of pitch, fractions of a percent of level — enough for
    /// analog width without harming tuning.
    pub(crate) fn seeded(seq: u64, patch_id: u32, key: u8) -> Self {
        let root = hash32(
            (seq as u32) ^ ((seq >> 32) as u32) ^ patch_id.wrapping_mul(101) ^ u32::from(key),
        );
        let unit = |salt: u32| (hash32(root ^ salt) >> 8) as f32 / 8_388_608.0 - 1.0;
        let mut st = Self {
            noise_rng: root.max(1),
            drift_pitch1: unit(11) * 2.0,   // ±2 cents
            drift_pitch2: unit(23) * 2.5,   // ±2.5 cents
            drift_cutoff: unit(37) * 0.012, // ±1.2% cutoff
            drift_level: unit(51) * 0.012,  // ±1.2% level
            spread_pan: unit(67),
            random_source: unit(83),
            ..Self::default()
        };
        st.lfo1.seed(root ^ 0x51f0_0001);
        st.lfo2.seed(root ^ 0x51f0_0002);
        st
    }

    /// Render one stereo sample. `base_step` is the voice's current
    /// fundamental phase increment after note detune, pitch envelope
    /// and glide; envelopes are advanced by the caller and passed in as
    /// levels so they remain sample-accurate with mono legato logic.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render(
        &mut self,
        patch: &SynthPatch,
        key: u8,
        vel: f32,
        gain: f32,
        base_step: f64,
        filter_env: f32,
        amp_env: f32,
        sample_rate: u32,
    ) -> (f32, f32) {
        let os = patch.osmium;
        let sr = sample_rate.max(1);
        let lfo1 = self.lfo1.next(os.lfo1_shape, os.lfo1_rate, sr);
        let lfo2 = self.lfo2.next(os.lfo2_shape, os.lfo2_rate, sr);

        let mut mods = Mods::default();
        for slot in os.mods {
            let src = match slot.src {
                1 => lfo1,
                2 => lfo2,
                3 => filter_env,
                4 => vel,
                5 => (f32::from(key) - 64.0) / 64.0,
                6 => self.random_source,
                _ => continue,
            };
            let x = src * slot.amt;
            match slot.dst {
                1 => mods.pitch += x * 2.0,
                2 => mods.osc2_pitch += x * 2.0,
                3 => mods.pwm += x * 0.4,
                4 => mods.cutoff += x * 4.0,
                5 => mods.resonance += x * 0.5,
                6 => mods.drive += x * 0.5,
                7 => mods.pan += x,
                8 => mods.amp += x,
                _ => {}
            }
        }

        // Oscillator frequencies derive from the already-glided base
        // phase increment, so mono glide and note detune remain exact.
        let base_freq = base_step * f64::from(sr);
        let semis1 = f64::from(os.osc1_octave) * 12.0
            + f64::from(os.osc1_detune + self.drift_pitch1) / 100.0
            + f64::from(mods.pitch);
        let semis2 = f64::from(os.osc2_octave) * 12.0
            + f64::from(os.osc2_detune + self.drift_pitch2) / 100.0
            + f64::from(mods.pitch + mods.osc2_pitch);
        let freq1 = (base_freq * (semis1 / 12.0).exp2()).max(0.0);
        let freq2 = (base_freq * (semis2 / 12.0).exp2()).max(0.0);
        let dt1 = freq1 / f64::from(sr);
        let dt2 = freq2 / f64::from(sr);
        let dt_sub = dt1 * 0.5;

        let pw1 = (os.osc1_pw + mods.pwm).clamp(0.05, 0.95);
        let pw2 = (os.osc2_pw + mods.pwm).clamp(0.05, 0.95);
        let s1 = oscillator(patch.wave, self.osc1_phase, dt1, pw1) * os.osc1_level;
        let s2 = oscillator(os.osc2_wave, self.osc2_phase, dt2, pw2) * os.osc2_level;
        let sub = oscillator(2, self.sub_phase, dt_sub, 0.5) * os.sub_level;

        let white = noise_u32(&mut self.noise_rng);
        // A one-pole darkening control: not a textbook pink network,
        // but close to the muffled noise of a vintage mixer and cheap
        // enough to run per voice.
        self.noise_lp = flush(self.noise_lp + 0.035 * (white - self.noise_lp));
        let dark = self.noise_lp * 3.5;
        let noise = (white * (1.0 - os.noise_color) + dark * os.noise_color) * os.noise_level;

        let next1 = self.osc1_phase + dt1;
        let wrapped1 = next1 >= 1.0;
        self.osc1_phase = next1.fract();
        self.osc2_phase = (self.osc2_phase + dt2).fract();
        if os.osc2_sync && wrapped1 {
            self.osc2_phase = 0.0;
        }
        self.sub_phase = (self.sub_phase + dt_sub).fract();

        // Nonlinear mixer: the oscillators are allowed to sum hot into
        // the ladder, then a controlled tanh stage compresses them the
        // way an overdriven transistor mixer does. `drive` is shared
        // with the basic synth param and can itself be modulated.
        let drive = (patch.drive + mods.drive).clamp(0.0, 1.0);
        let mut mix = s1 + s2 + sub + noise;
        if drive > 0.0 {
            mix = (mix * (1.0 + 10.0 * drive)).tanh() / (1.0 + 0.35 * drive);
        }
        // 5 Hz one-pole DC blocker, like an analog mixer's coupling cap:
        // tanh on an uneven wave (narrow pulse + drive) makes real DC.
        let r = 1.0 - std::f32::consts::TAU * 5.0 / sr as f32;
        self.dc_y1 = flush(mix - self.dc_x1 + r * self.dc_y1);
        self.dc_x1 = mix;
        let mix = self.dc_y1;

        // Cutoff: panel value, filter ADSR in octaves, key tracking,
        // matrix modulation and tiny deterministic voice drift.
        let keytrack_oct = (f32::from(key) - 69.0) / 12.0 * os.filter_keytrack;
        let fc = patch.cutoff_hz
            * (patch.filter_env_oct * filter_env + mods.cutoff + keytrack_oct).exp2()
            * (1.0 + self.drift_cutoff);
        let resonance = (patch.resonance + mods.resonance).clamp(0.0, 1.0);
        let filtered = self.ladder.process(mix, fc, resonance, sr);

        let amp_mod = (1.0 + mods.amp).max(0.0);
        let level = filtered * amp_env * gain * amp_mod * (1.0 + self.drift_level);

        // Deterministic per-voice spread plus matrix pan. Mono patches
        // stay centered: spread is a polyphonic unison/ensemble effect,
        // not a surprise in a bass line.
        let voice_pan = if patch.mono {
            0.0
        } else {
            self.spread_pan * os.spread
        };
        let pan = (voice_pan + mods.pan).clamp(-1.0, 1.0);
        let theta = (pan + 1.0) * std::f32::consts::FRAC_PI_4;
        (
            level * std::f32::consts::SQRT_2 * theta.cos(),
            level * std::f32::consts::SQRT_2 * theta.sin(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine_response(freq: f32, cutoff: f32, sr: u32) -> f32 {
        let mut ladder = Ladder::default();
        let n = sr as usize;
        let mut peak = 0.0f32;
        for i in 0..n {
            let x = (i as f32 * freq * std::f32::consts::TAU / sr as f32).sin() * 0.2;
            let y = ladder.process(x, cutoff, 0.0, sr);
            if i >= n / 2 {
                peak = peak.max(y.abs());
            }
        }
        peak
    }

    /// The pulse used to blow up for phase < pw (a negative polyBLEP
    /// offset) and carried its width's DC. One period must now be
    /// zero-mean and bounded at any width, low or high pitch.
    #[test]
    fn pulse_is_zero_mean_and_bounded() {
        for dt in [65.4f64 / 48_000.0, 2_000.0 / 48_000.0] {
            for pw in [0.5f32, 0.2, 0.05] {
                let n = (1.0 / dt).round() as usize;
                let (mut sum, mut peak) = (0.0f64, 0.0f32);
                for i in 0..n {
                    let s = oscillator(2, (i as f64 * dt).fract(), dt, pw);
                    sum += f64::from(s);
                    peak = peak.max(s.abs());
                }
                let mean = sum / n as f64;
                let bound = 1.05 + (2.0 * pw - 1.0).abs() + 0.05;
                assert!(mean.abs() < 0.02, "dt {dt} pw {pw}: mean {mean}");
                assert!(peak <= bound, "dt {dt} pw {pw}: peak {peak} > {bound}");
            }
        }
    }

    #[test]
    fn ladder_lowpass_attenuates_highs_more_than_lows() {
        let lo = sine_response(200.0, 800.0, 48_000);
        let hi = sine_response(5_000.0, 800.0, 48_000);
        assert!(lo > 0.05, "low band too quiet: {lo}");
        assert!(
            hi < lo * 0.15,
            "high band not lowpassed enough: lo {lo}, hi {hi}"
        );
    }
}
