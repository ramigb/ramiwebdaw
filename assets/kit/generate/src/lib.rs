//! Deterministic synthesis of the RamiWebDAW starter kit.
//!
//! Produces the 12 one-shot WAVs referenced by the `starter_kit` preset in
//! `rdaw-core` (`kit:<name>` → `assets/kit/<name>.wav`). All noise comes from
//! a seeded xorshift PRNG and there is no time or system randomness, so the
//! output is byte-identical on every run.
//!
//! Every file is 48 kHz, 24-bit signed PCM, mono, peak-normalized to
//! -1 dBFS plus its [`STAGE_DB`] level, and ends with a short fade
//! followed by 2 ms of hard silence.

use std::f64::consts::TAU;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Output sample rate for every kit file.
pub const SAMPLE_RATE: u32 = 48_000;
/// Output bit depth (signed integer PCM).
pub const BITS_PER_SAMPLE: u16 = 24;
/// Target peak amplitude: 10^(-1/20), i.e. -1 dBFS.
pub const PEAK: f64 = 0.891_250_938_133_745_6;
/// Gain staging baked into each file (C-296), in dB below [`PEAK`]: at
/// equal peaks, coincident hits (kick+snare+hat on beats 2 and 4) summed
/// past the master limiter's ceiling. The kick carries the part at −6;
/// snare and hats sit low so the beat-2/4 coincidence peaks near −6 dBFS.
/// Baked here (not in pad `gain_db`) so a fresh pad's gain reads 0 dB.
pub const STAGE_DB: [(&str, f64); 12] = [
    ("kick", -6.0),
    ("kick_808", -6.0),
    ("snare", -18.0),
    ("clap", -16.0),
    ("rim", -18.0),
    ("hat_closed", -18.0),
    ("hat_open", -16.0),
    ("shaker", -16.0),
    ("tom", -14.0),
    ("perc_1", -16.0),
    ("perc_2", -16.0),
    ("crash", -16.0),
];

/// The peak amplitude `name` is normalized to: [`PEAK`] × its stage.
pub fn peak_for(name: &str) -> f64 {
    let db = STAGE_DB
        .iter()
        .find(|(n, _)| *n == name)
        .map_or(0.0, |(_, db)| *db);
    PEAK * 10f64.powf(db / 20.0)
}

/// Full-scale positive sample value at 24-bit.
const FULL_SCALE: f64 = 8_388_607.0;
/// Hard silence appended after the fade-out, in seconds.
const TAIL_SILENCE_S: f64 = 0.002;
/// Fade-out length reaching zero just before the tail silence.
const FADE_S: f64 = 0.005;

/// Kit file names in `STARTER_KIT` pad order (see crates/core/src/core.rs).
pub const NAMES: [&str; 12] = [
    "kick",
    "kick_808",
    "snare",
    "clap",
    "rim",
    "hat_closed",
    "hat_open",
    "shaker",
    "tom",
    "perc_1",
    "perc_2",
    "crash",
];

/// Default output directory: `assets/kit` (the parent of this crate).
pub fn kit_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// Synthesizes all 12 kit sounds into `out_dir` as `<name>.wav`.
pub fn generate(out_dir: &Path) -> io::Result<()> {
    fs::create_dir_all(out_dir)?;
    for (i, name) in NAMES.iter().enumerate() {
        let mut buf = synthesize(name, i as u64);
        finalize(&mut buf, peak_for(name));
        write_wav(&out_dir.join(format!("{name}.wav")), &buf)?;
    }
    Ok(())
}

const fn n(sec: f64) -> usize {
    (sec * SAMPLE_RATE as f64) as usize
}

fn synthesize(name: &str, seed: u64) -> Vec<f64> {
    match name {
        "kick" => kick(),
        "kick_808" => kick_808(),
        "snare" => snare(XorShift::new(seed)),
        "clap" => clap(XorShift::new(seed)),
        "rim" => rim(XorShift::new(seed)),
        "hat_closed" => hat(XorShift::new(seed), 0.1, 0.02),
        "hat_open" => hat(XorShift::new(seed), 0.6, 0.13),
        "shaker" => shaker(XorShift::new(seed)),
        "tom" => tom(),
        "perc_1" => cowbell(),
        "perc_2" => woodblock(),
        "crash" => crash(XorShift::new(seed)),
        _ => unreachable!("NAMES and synthesize are kept in sync"),
    }
}

/// Normalizes to `target` peak, fades the last [`FADE_S`] to zero, then
/// leaves [`TAIL_SILENCE_S`] of hard silence at the end.
fn finalize(buf: &mut [f64], target: f64) {
    let peak = buf.iter().fold(0.0_f64, |a, x| a.max(x.abs()));
    if peak > 0.0 {
        let g = target / peak;
        buf.iter_mut().for_each(|x| *x *= g);
    }
    let len = buf.len();
    let tail = n(TAIL_SILENCE_S);
    let fade = n(FADE_S);
    let start = len - tail - fade;
    for (i, x) in buf.iter_mut().enumerate().take(len - tail).skip(start) {
        *x *= (len - tail - 1 - i) as f64 / (fade - 1) as f64;
    }
    buf.iter_mut().skip(len - tail).for_each(|x| *x = 0.0);
}

fn write_wav(path: &Path, samples: &[f64]) -> io::Result<()> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: SAMPLE_RATE,
        bits_per_sample: BITS_PER_SAMPLE,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec).map_err(io::Error::other)?;
    for &s in samples {
        let v = (s * FULL_SCALE)
            .round()
            .clamp(-FULL_SCALE - 1.0, FULL_SCALE) as i32;
        w.write_sample(v).map_err(io::Error::other)?;
    }
    w.finalize().map_err(io::Error::other)
}

/// Phase integral for a pitch that falls exponentially from `f_start` to
/// `f_end` with time constant `tau`: f(t) = f_end + (f_start-f_end)·e^(-t/τ).
fn pitch_env_phase(t: f64, f_start: f64, f_end: f64, tau: f64) -> f64 {
    TAU * (f_end * t + (f_start - f_end) * tau * (1.0 - (-t / tau).exp()))
}

/// Seeded xorshift64* — deterministic white noise, no `rand` dependency.
struct XorShift(u64);

impl XorShift {
    fn new(seed: u64) -> Self {
        // Splitmix64-style scramble so similar seeds decorrelate.
        let mut x = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        Self((x ^ (x >> 31)) | 1)
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// White noise in [-1, 1).
    fn noise(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64) * 2.0 - 1.0
    }
}

struct OnePoleLp {
    a: f64,
    y: f64,
}

impl OnePoleLp {
    fn new(cutoff_hz: f64) -> Self {
        Self {
            a: 1.0 - (-TAU * cutoff_hz / f64::from(SAMPLE_RATE)).exp(),
            y: 0.0,
        }
    }

    fn tick(&mut self, x: f64) -> f64 {
        self.y += self.a * (x - self.y);
        self.y
    }
}

struct OnePoleHp {
    lp: OnePoleLp,
}

impl OnePoleHp {
    fn new(cutoff_hz: f64) -> Self {
        Self {
            lp: OnePoleLp::new(cutoff_hz),
        }
    }

    fn tick(&mut self, x: f64) -> f64 {
        x - self.lp.tick(x)
    }
}

/// Kick: cosine-phase sine (instant attack) pitched 160→48 Hz, ~0.45 s.
fn kick() -> Vec<f64> {
    (0..n(0.45))
        .map(|i| {
            let t = i as f64 / f64::from(SAMPLE_RATE);
            pitch_env_phase(t, 160.0, 48.0, 0.03).cos() * (-t / 0.13).exp()
        })
        .collect()
}

/// 808 kick: longer pitch drop 95→40 Hz plus a 2nd harmonic, ~1.3 s tail.
fn kick_808() -> Vec<f64> {
    (0..n(1.3))
        .map(|i| {
            let t = i as f64 / f64::from(SAMPLE_RATE);
            let ph = pitch_env_phase(t, 95.0, 40.0, 0.08);
            (ph.cos() + 0.15 * (2.0 * ph).cos()) * (-t / 0.45).exp()
        })
        .collect()
}

/// Snare: stick click + 185 Hz body + noise burst, ~0.3 s. Instant attack.
fn snare(mut rng: XorShift) -> Vec<f64> {
    let mut hp = OnePoleHp::new(300.0);
    (0..n(0.3))
        .map(|i| {
            let t = i as f64 / f64::from(SAMPLE_RATE);
            0.9 * (-t / 0.0007).exp()
                + 0.7 * (TAU * 185.0 * t).cos() * (-t / 0.06).exp()
                + 0.8 * hp.tick(rng.noise()) * (-t / 0.09).exp()
        })
        .collect()
}

/// Clap: several short band-passed noise bursts ~11 ms apart + a tail.
fn clap(mut rng: XorShift) -> Vec<f64> {
    const BURSTS: [f64; 4] = [0.0, 0.011, 0.023, 0.036];
    let mut hp = OnePoleHp::new(1_000.0);
    let mut lp = OnePoleLp::new(9_000.0);
    (0..n(0.4))
        .map(|i| {
            let t = i as f64 / f64::from(SAMPLE_RATE);
            let env: f64 = BURSTS
                .iter()
                .map(|&b| {
                    if t >= b {
                        (-(t - b) / 0.004).exp()
                    } else {
                        0.0
                    }
                })
                .sum::<f64>()
                + 0.25 * (-t / 0.22).exp();
            lp.tick(hp.tick(rng.noise())) * env
        })
        .collect()
}

/// Rim: 1.75 kHz knock + a click of high-passed noise, ~80 ms.
fn rim(mut rng: XorShift) -> Vec<f64> {
    let mut hp = OnePoleHp::new(2_000.0);
    (0..n(0.08))
        .map(|i| {
            let t = i as f64 / f64::from(SAMPLE_RATE);
            0.8 * (TAU * 1_750.0 * t).cos() * (-t / 0.012).exp()
                + 0.5 * hp.tick(rng.noise()) * (-t / 0.004).exp()
        })
        .collect()
}

/// Hat: high-passed noise + a few metallic partials. Closed ~0.1 s, open ~0.6 s.
fn hat(mut rng: XorShift, dur: f64, decay: f64) -> Vec<f64> {
    const PARTIALS: [f64; 4] = [5_400.0, 7_200.0, 9_300.0, 11_800.0];
    let mut hp = OnePoleHp::new(6_500.0);
    (0..n(dur))
        .map(|i| {
            let t = i as f64 / f64::from(SAMPLE_RATE);
            let env = (-t / decay).exp();
            let metal: f64 = PARTIALS.iter().map(|&f| (TAU * f * t).sin()).sum();
            (0.7 * hp.tick(rng.noise()) + 0.06 * metal) * env
        })
        .collect()
}

/// Shaker: band-passed noise grain, 15 ms attack then ~80 ms decay.
fn shaker(mut rng: XorShift) -> Vec<f64> {
    let mut hp = OnePoleHp::new(4_000.0);
    let mut lp = OnePoleLp::new(12_000.0);
    (0..n(0.3))
        .map(|i| {
            let t = i as f64 / f64::from(SAMPLE_RATE);
            let env = (t / 0.015).min(1.0) * (-(t - 0.015).max(0.0) / 0.08).exp();
            lp.tick(hp.tick(rng.noise())) * env
        })
        .collect()
}

/// Tom: cosine-attack pitch drop 160→95 Hz with a 2nd harmonic, ~0.7 s.
fn tom() -> Vec<f64> {
    (0..n(0.7))
        .map(|i| {
            let t = i as f64 / f64::from(SAMPLE_RATE);
            let ph = pitch_env_phase(t, 160.0, 95.0, 0.04);
            (ph.cos() + 0.3 * (2.0 * ph).cos()) * (-t / 0.2).exp()
        })
        .collect()
}

/// Perc 1 (cowbell-ish): inharmonic partials 562/845/1190 Hz, ~0.45 s.
fn cowbell() -> Vec<f64> {
    (0..n(0.45))
        .map(|i| {
            let t = i as f64 / f64::from(SAMPLE_RATE);
            let body = 0.6 * (TAU * 562.0 * t).cos()
                + 0.45 * (TAU * 845.0 * t).cos()
                + 0.2 * (TAU * 1_190.0 * t).cos();
            body * (-t / 0.11).exp() + 0.4 * (-t / 0.002).exp()
        })
        .collect()
}

/// Perc 2 (woodblock-ish): 1.05 kHz burst + higher knock + click, ~0.18 s.
fn woodblock() -> Vec<f64> {
    (0..n(0.18))
        .map(|i| {
            let t = i as f64 / f64::from(SAMPLE_RATE);
            (TAU * 1_050.0 * t).cos() * (-t / 0.025).exp()
                + 0.4 * (TAU * 2_300.0 * t).cos() * (-t / 0.015).exp()
                + 0.5 * (-t / 0.001).exp()
        })
        .collect()
}

/// Crash: bright band-passed noise, 3 ms attack, ~0.8 s decay, ~2.4 s long.
fn crash(mut rng: XorShift) -> Vec<f64> {
    const PARTIALS: [f64; 4] = [5_230.0, 6_840.0, 9_110.0, 12_600.0];
    let mut hp = OnePoleHp::new(3_500.0);
    let mut lp = OnePoleLp::new(15_000.0);
    (0..n(2.4))
        .map(|i| {
            let t = i as f64 / f64::from(SAMPLE_RATE);
            let env = (t / 0.003).min(1.0) * (-(t - 0.003).max(0.0) / 0.8).exp();
            let metal: f64 = PARTIALS
                .iter()
                .map(|&f| (TAU * f * t).sin() * (-t / 0.5).exp())
                .sum();
            lp.tick(hp.tick(rng.noise())) * env + 0.08 * metal
        })
        .collect()
}
