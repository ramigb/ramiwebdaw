//! ITU-R BS.1770-4 integrated loudness for mono signals.

use crate::biquad::Biquad;
use crate::DB_FLOOR;
use std::f64::consts::PI;

/// BS.1770 absolute gate, LUFS.
const ABS_GATE: f64 = -70.0;
/// BS.1770 relative gate offset below the ungated loudness, LU.
const REL_GATE: f64 = -10.0;
/// The +0.691 dB the K-weighting shelf adds around 1 kHz, baked into
/// the loudness formula: `loudness = -0.691 + 10·log10(z)`.
const OFFSET: f64 = -0.691;

/// Integrated loudness of mono `x` at `rate` Hz, in LUFS (LKFS), per
/// ITU-R BS.1770-4: K-weighting, 400 ms blocks at 75% overlap,
/// absolute gate at −70 LUFS, then a relative gate 10 LU under the
/// resulting mean. A 1 kHz sine at 0 dBFS reads −3.01; at −20 dBFS it
/// reads −23.01. Returns [`DB_FLOOR`] when every block is gated out
/// (silence, or input shorter than one 400 ms block). Non-finite
/// samples count as 0.
pub fn lufs_integrated(x: &[f32], rate: u32) -> f32 {
    let block = rate as usize * 400 / 1000;
    if rate == 0 || block == 0 || x.len() < block {
        return DB_FLOOR;
    }
    let hop = (block / 4).max(1);

    // K-weight in f64, then a prefix-sum of squares makes every block
    // energy an O(1) lookup.
    let (mut shelf, mut rlb) = k_weighting(rate);
    let mut prefix = Vec::with_capacity(x.len() + 1);
    prefix.push(0.0f64);
    for &s in x {
        let s = if s.is_finite() { f64::from(s) } else { 0.0 };
        let y = rlb.process(shelf.process(s));
        prefix.push(prefix.last().copied().unwrap_or(0.0) + y * y);
    }

    // Absolute gate: keep block energies above −70 LUFS.
    let mut gated = Vec::new();
    let mut start = 0usize;
    while start + block <= x.len() {
        let z = (prefix[start + block] - prefix[start]) / block as f64;
        if z > 0.0 && block_loudness(z) > ABS_GATE {
            gated.push(z);
        }
        start += hop;
    }
    if gated.is_empty() {
        return DB_FLOOR;
    }

    // Relative gate: −10 LU under the loudness of the surviving mean.
    let ungated = block_loudness(gated.iter().sum::<f64>() / gated.len() as f64);
    let (sum, n) = gated
        .iter()
        .filter(|&&z| block_loudness(z) > ungated + REL_GATE)
        .fold((0.0f64, 0usize), |(s, n), &z| (s + z, n + 1));
    if n == 0 {
        return DB_FLOOR;
    }
    block_loudness(sum / n as f64) as f32
}

/// BS.1770 block loudness from a mean square: `−0.691 + 10·log10(z)`
/// (mono channel weight 1.0).
fn block_loudness(z: f64) -> f64 {
    OFFSET + 10.0 * z.log10()
}

/// The two K-weighting biquads — a high-shelf "pre-filter" then the
/// RLB high-pass — with coefficients computed for `rate` by bilinear
/// transform of the analog design. The spec's published constants are
/// for 48 kHz only; these f0/Q values (DeMan's reverse-engineering of
/// that filter) reproduce them to ~1e-15 at 48 kHz and stay correct
/// at any other rate.
fn k_weighting(rate: u32) -> (Biquad, Biquad) {
    let rate = f64::from(rate);

    // Pre-filter: high shelf, f0 = 1681.974 Hz, G = +4 dB, Q = 0.7072.
    let f0 = 1681.974450955533;
    let q = 0.7071752369554196;
    let k = (PI * f0 / rate).tan();
    let vh = 10f64.powf(3.999843853973347 / 20.0);
    let vb = vh.powf(0.4996667741545416);
    let a0 = 1.0 + k / q + k * k;
    let shelf = Biquad::new(
        (vh + vb * k / q + k * k) / a0,
        2.0 * (k * k - vh) / a0,
        (vh - vb * k / q + k * k) / a0,
        2.0 * (k * k - 1.0) / a0,
        (1.0 - k / q + k * k) / a0,
    );

    // RLB: high-pass, f0 = 38.135 Hz, Q = 0.5003. The numerator stays
    // [1, −2, 1] — that is what the spec publishes at 48 kHz.
    let f0 = 38.13547087602444;
    let q = 0.5003270373238773;
    let k = (PI * f0 / rate).tan();
    let a0 = 1.0 + k / q + k * k;
    let rlb = Biquad::new(
        1.0,
        -2.0,
        1.0,
        2.0 * (k * k - 1.0) / a0,
        (1.0 - k / q + k * k) / a0,
    );

    (shelf, rlb)
}
