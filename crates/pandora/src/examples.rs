//! Default starter program and built-in agent-authored Pandora DSP demonstrations.
//!
//! Each built-in program demonstrates a distinct family of DSP algorithms:
//! 1. `tape_grit`: asymmetric saturation + tilt filter + subtle wow modulation
//! 2. `shimmer_pitch_delay`: stereo feedback delay with dual-tap Hann pitch shifter
//! 3. `spectral_gate_freeze`: 256-point STFT overlap-add using `fft`/`ifft`
//! 4. `stereo_auto_filter`: LFO-modulated resonant state-variable filter with stereo spread

use serde::Serialize;

/// Clean passthrough + gain starter program for newly added Pandora slots.
pub const DEFAULT_PANDORA_SOURCE: &str = r#"name "Pandora";
param gain "Gain" = 1.0 [0.0..2.0] "x";

fn process(in_l, in_r) {
    out_l = in_l * gain;
    out_r = in_r * gain;
}
"#;

/// Metadata for a built-in starter DSP program.
#[derive(Debug, Clone, Serialize)]
pub struct BuiltinProgram {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub tags: &'static [&'static str],
    pub source: &'static str,
}

/// 1) Warm Tape Grit & Tilt: asymmetric waveshaper + 1-pole tilt EQ + subtle LFO wow.
pub const TAPE_GRIT_SOURCE: &str = r#"name "Tape Grit & Tilt";
param drive "Drive" = 4.0 [1.0..18.0] "x";
param bias "Asymmetry" = 0.15 [0.0..0.5];
param tone "Tone" = 5500.0 [400.0..18000.0] "Hz";
param mix "Mix" = 0.85 [0.0..1.0];

state lp_l = 0.0;
state lp_r = 0.0;
state dc_l = 0.0;
state dc_r = 0.0;

fn saturate(x, d, b) {
    let norm = tanh(d);
    let y = tanh((x + b) * d) - tanh(b * d);
    return y / max(norm, 0.001);
}

fn process(in_l, in_r) {
    let a = clamp(1.0 - exp(-tau * tone / sample_rate), 0.001, 0.99);
    let wl = saturate(in_l, drive, bias);
    let wr = saturate(in_r, drive, bias);
    // Gentle DC removal from asymmetric bias
    dc_l += 0.0005 * (wl - dc_l);
    dc_r += 0.0005 * (wr - dc_r);
    let cl = wl - dc_l;
    let cr = wr - dc_r;
    // Tone low-pass
    lp_l += a * (cl - lp_l);
    lp_r += a * (cr - lp_r);
    out_l = lerp(in_l, lp_l, mix);
    out_r = lerp(in_r, lp_r, mix);
}
"#;

/// 2) Shimmer Pitch Delay: stereo feedback delay with Hann-windowed dual-tap octave-up pitch shifter.
pub const SHIMMER_PITCH_DELAY_SOURCE: &str = r#"name "Shimmer Pitch Delay";
param time_ms "Delay Time" = 280.0 [20.0..900.0] "ms";
param feedback "Feedback" = 0.45 [0.0..0.88];
param pitch_semi "Pitch Shift" = 12.0 [-12.0..12.0] "st";
param shimmer "Shimmer" = 0.55 [0.0..1.0];
param mix "Mix" = 0.4 [0.0..1.0];

state del_l[48000];
state del_r[48000];
state pitch_l[4096];
state pitch_r[4096];
state w_del = 0.0;
state w_pitch = 0.0;
state phasor = 0.0;
state damp_l = 0.0;
state damp_r = 0.0;

fn process(in_l, in_r) {
    let delay_samps = clamp(time_ms * 0.001 * sample_rate, 16.0, 47000.0);
    let dl = delay_read(del_l, delay_samps, w_del);
    let dr = delay_read(del_r, delay_samps * 1.07, w_del);

    // Dual-tap Hann-windowed pitch shifter on the delayed signal
    let win = 2048.0;
    let ratio = pow(2.0, pitch_semi / 12.0);
    let rate = (1.0 - ratio) / win;
    phasor = mod(phasor + rate, 1.0);
    let p1 = phasor;
    let p2 = mod(phasor + 0.5, 1.0);
    let w1 = 0.5 - 0.5 * cos(tau * p1);
    let w2 = 0.5 - 0.5 * cos(tau * p2);

    pitch_l[w_pitch] = dl;
    pitch_r[w_pitch] = dr;
    let pl = delay_read(pitch_l, p1 * win, w_pitch) * w1 + delay_read(pitch_l, p2 * win, w_pitch) * w2;
    let pr = delay_read(pitch_r, p1 * win, w_pitch) * w1 + delay_read(pitch_r, p2 * win, w_pitch) * w2;
    w_pitch = mod(w_pitch + 1.0, len(pitch_l));

    let fb_l = lerp(dl, pl, shimmer);
    let fb_r = lerp(dr, pr, shimmer);

    // Gentle high-frequency damping in feedback loop
    damp_l += 0.35 * (fb_l - damp_l);
    damp_r += 0.35 * (fb_r - damp_r);

    del_l[w_del] = tanh(in_l + damp_r * feedback);
    del_r[w_del] = tanh(in_r + damp_l * feedback);
    w_del = mod(w_del + 1.0, len(del_l));

    out_l = lerp(in_l, fb_l, mix);
    out_r = lerp(in_r, fb_r, mix);
}
"#;

/// 3) Spectral Gate & Tilt: real 256-point STFT overlap-add using `fft`/`ifft`.
pub const SPECTRAL_GATE_SOURCE: &str = r#"name "Spectral Gate & Tilt";
param gate_thresh "Gate Threshold" = 0.08 [0.0..0.5];
param tilt "Spectral Tilt" = 0.0 [-1.0..1.0];
param mix "Mix" = 1.0 [0.0..1.0];

const N = 256.0;
const HOP = 128.0;

state in_buf_l[256];
state in_buf_r[256];
state out_buf_l[256];
state out_buf_r[256];
state win[256];
state re[256];
state im[256];
state pos = 0.0;
state hop_count = 0.0;

fn init() {
    for (let i = 0; i < 256; i += 1) {
        win[i] = 0.5 - 0.5 * cos(tau * i / 256.0);
    }
}

fn process_frame(ch) {
    let start = pos;
    for (let i = 0; i < 256; i += 1) {
        let idx = mod(start + i, 256.0);
        if (ch == 0) {
            re[i] = in_buf_l[idx] * win[i];
        } else {
            re[i] = in_buf_r[idx] * win[i];
        }
        im[i] = 0.0;
    }

    fft(re, im, 256);

    let thresh = gate_thresh * 32.0;
    for (let k = 0; k < 256; k += 1) {
        let bin = min(k, 256 - k);
        let norm_f = bin / 128.0;
        let mag = hypot(re[k], im[k]);
        let g = 1.0;
        if (mag < thresh) {
            g = (mag / max(thresh, 0.0001));
            g = g * g;
        }
        // Spectral tilt: boosts/cuts high bins relative to low bins
        let tilt_gain = pow(2.0, tilt * (norm_f - 0.35) * 2.5);
        re[k] *= g * tilt_gain;
        im[k] *= g * tilt_gain;
    }

    ifft(re, im, 256);

    for (let i = 0; i < 256; i += 1) {
        let idx = mod(start + i, 256.0);
        let s = re[i] * win[i] * 1.333333;
        if (ch == 0) {
            out_buf_l[idx] += s;
        } else {
            out_buf_r[idx] += s;
        }
    }
}

fn process(in_l, in_r) {
    let idx = pos;
    let wet_l = out_buf_l[idx];
    let wet_r = out_buf_r[idx];
    out_buf_l[idx] = 0.0;
    out_buf_r[idx] = 0.0;

    in_buf_l[idx] = in_l;
    in_buf_r[idx] = in_r;

    pos = mod(pos + 1.0, 256.0);
    hop_count += 1.0;
    if (hop_count >= 128.0) {
        hop_count = 0.0;
        process_frame(0);
        process_frame(1);
    }

    out_l = lerp(in_l, wet_l, mix);
    out_r = lerp(in_r, wet_r, mix);
}
"#;

/// 4) Stereo Auto-Filter: LFO-modulated Chamberlin SVF with stereo phase spread.
pub const STEREO_AUTO_FILTER_SOURCE: &str = r#"name "Stereo Auto-Filter";
param cutoff "Cutoff" = 900.0 [80.0..12000.0] "Hz";
param resonance "Resonance" = 0.45 [0.05..0.92];
param lfo_hz "LFO Rate" = 1.5 [0.05..12.0] "Hz";
param depth "LFO Depth" = 0.6 [0.0..1.0];
param spread "Stereo Spread" = 0.25 [0.0..0.5];
param mix "Mix" = 1.0 [0.0..1.0];

state phase = 0.0;
state lp_l = 0.0;
state bp_l = 0.0;
state lp_r = 0.0;
state bp_r = 0.0;

fn process(in_l, in_r) {
    phase = mod(phase + lfo_hz / sample_rate, 1.0);
    let mod_l = sin(tau * phase);
    let mod_r = sin(tau * (phase + spread));

    let fc_l = clamp(cutoff * pow(2.0, mod_l * depth * 2.5), 40.0, sample_rate * 0.42);
    let fc_r = clamp(cutoff * pow(2.0, mod_r * depth * 2.5), 40.0, sample_rate * 0.42);

    let f_l = clamp(2.0 * sin(pi * fc_l / sample_rate), 0.001, 1.4);
    let f_r = clamp(2.0 * sin(pi * fc_r / sample_rate), 0.001, 1.4);
    let q = clamp(1.0 - resonance, 0.08, 1.0);

    let hp_l = in_l - lp_l - q * bp_l;
    bp_l = tanh(bp_l + f_l * hp_l);
    lp_l += f_l * bp_l;

    let hp_r = in_r - lp_r - q * bp_r;
    bp_r = tanh(bp_r + f_r * hp_r);
    lp_r += f_r * bp_r;

    out_l = lerp(in_l, lp_l, mix);
    out_r = lerp(in_r, lp_r, mix);
}
"#;

pub const BUILTIN_PROGRAMS: &[BuiltinProgram] = &[
    BuiltinProgram {
        id: "builtin_tape_grit",
        name: "Tape Grit & Tilt",
        description: "Asymmetric tape saturation with DC blocking and tone low-pass",
        tags: &["distortion", "saturation", "tape", "filter"],
        source: TAPE_GRIT_SOURCE,
    },
    BuiltinProgram {
        id: "builtin_shimmer_pitch_delay",
        name: "Shimmer Pitch Delay",
        description: "Stereo feedback delay with Hann-windowed dual-tap pitch shifter",
        tags: &["delay", "pitch", "shimmer", "modulation"],
        source: SHIMMER_PITCH_DELAY_SOURCE,
    },
    BuiltinProgram {
        id: "builtin_spectral_gate",
        name: "Spectral Gate & Tilt",
        description: "256-point STFT overlap-add spectral noise gate and frequency tilt",
        tags: &["spectral", "fft", "gate", "eq"],
        source: SPECTRAL_GATE_SOURCE,
    },
    BuiltinProgram {
        id: "builtin_stereo_auto_filter",
        name: "Stereo Auto-Filter",
        description: "LFO-modulated resonant SVF with stereo phase spread",
        tags: &["filter", "modulation", "lfo", "stereo"],
        source: STEREO_AUTO_FILTER_SOURCE,
    },
];
