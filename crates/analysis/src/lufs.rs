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

/// Stereo ITU-R BS.1770-4 integrated loudness of interleaved stereo `lr`
/// (`[L0, R0, L1, R1, ...]`) at `rate` Hz, in LUFS (LKFS). Both channels carry
/// weight 1.0 and their K-weighted mean squares sum per block (`z = z_L + z_R`),
/// matching EBU R128 / ITU-R BS.1770-4 §2. Returns [`DB_FLOOR`] for silence or
/// input shorter than 400 ms.
pub fn lufs_integrated_stereo(lr: &[f32], rate: u32) -> f32 {
    let frames = lr.len() / 2;
    let block = rate as usize * 400 / 1000;
    if rate == 0 || block == 0 || frames < block {
        return DB_FLOOR;
    }
    let hop = (block / 4).max(1);

    let (mut shelf_l, mut rlb_l) = k_weighting(rate);
    let (mut shelf_r, mut rlb_r) = k_weighting(rate);
    let mut prefix = Vec::with_capacity(frames + 1);
    prefix.push(0.0f64);
    for ch in lr.chunks_exact(2) {
        let l = if ch[0].is_finite() {
            f64::from(ch[0])
        } else {
            0.0
        };
        let r = if ch[1].is_finite() {
            f64::from(ch[1])
        } else {
            0.0
        };
        let yl = rlb_l.process(shelf_l.process(l));
        let yr = rlb_r.process(shelf_r.process(r));
        prefix.push(prefix.last().copied().unwrap_or(0.0) + yl * yl + yr * yr);
    }

    let mut gated = Vec::new();
    let mut start = 0usize;
    while start + block <= frames {
        let z = (prefix[start + block] - prefix[start]) / block as f64;
        if z > 0.0 && block_loudness(z) > ABS_GATE {
            gated.push(z);
        }
        start += hop;
    }
    if gated.is_empty() {
        return DB_FLOOR;
    }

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

/// 4× Catmull-Rom oversampled inter-sample true peak of interleaved stereo `lr`,
/// in dBTP. Returns [`DB_FLOOR`] for silence or empty input.
pub fn true_peak_db_stereo(lr: &[f32]) -> f32 {
    let frames = lr.len() / 2;
    if frames == 0 {
        return DB_FLOOR;
    }
    let mut peak = 0.0f64;
    for ch in 0..2 {
        for i in 0..frames {
            let s = |idx: isize| -> f64 {
                if idx < 0 || idx >= frames as isize {
                    0.0
                } else {
                    let v = lr[idx as usize * 2 + ch];
                    if v.is_finite() {
                        f64::from(v)
                    } else {
                        0.0
                    }
                }
            };
            let p0 = s(i as isize - 1);
            let p1 = s(i as isize);
            let p2 = s(i as isize + 1);
            let p3 = s(i as isize + 2);
            peak = peak.max(p1.abs());
            for k in 1..4 {
                let t = k as f64 * 0.25;
                let t2 = t * t;
                let t3 = t2 * t;
                let v = 0.5
                    * ((2.0 * p1)
                        + (-p0 + p2) * t
                        + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
                        + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3);
                peak = peak.max(v.abs());
            }
        }
    }
    if peak > 0.0 {
        (20.0 * peak.log10()) as f32
    } else {
        DB_FLOOR
    }
}

/// EBU Tech 3342 Loudness Range (LRA) in LU for interleaved stereo `lr` at
/// `rate` Hz: 3 s K-weighted sliding blocks hopped every 100 ms, absolute gate
/// at −70 LUFS, relative gate −20 LU below ungated mean, then 95th − 10th
/// percentile. Returns `None` if input is shorter than 3 s or silent.
pub fn lra_stereo(lr: &[f32], rate: u32) -> Option<f32> {
    let frames = lr.len() / 2;
    let block = rate as usize * 3;
    if rate == 0 || block == 0 || frames < block {
        return None;
    }
    let hop = (rate as usize / 10).max(1); // 100 ms

    let (mut shelf_l, mut rlb_l) = k_weighting(rate);
    let (mut shelf_r, mut rlb_r) = k_weighting(rate);
    let mut prefix = Vec::with_capacity(frames + 1);
    prefix.push(0.0f64);
    for ch in lr.chunks_exact(2) {
        let l = if ch[0].is_finite() {
            f64::from(ch[0])
        } else {
            0.0
        };
        let r = if ch[1].is_finite() {
            f64::from(ch[1])
        } else {
            0.0
        };
        let yl = rlb_l.process(shelf_l.process(l));
        let yr = rlb_r.process(shelf_r.process(r));
        prefix.push(prefix.last().copied().unwrap_or(0.0) + yl * yl + yr * yr);
    }

    let mut gated_z = Vec::new();
    let mut start = 0usize;
    while start + block <= frames {
        let z = (prefix[start + block] - prefix[start]) / block as f64;
        if z > 0.0 && block_loudness(z) > ABS_GATE {
            gated_z.push(z);
        }
        start += hop;
    }
    if gated_z.len() < 2 {
        return None;
    }
    let ungated = block_loudness(gated_z.iter().sum::<f64>() / gated_z.len() as f64);
    let mut l_vals: Vec<f64> = gated_z
        .into_iter()
        .map(block_loudness)
        .filter(|&l| l >= ungated - 20.0)
        .collect();
    if l_vals.len() < 2 {
        return None;
    }
    l_vals.sort_by(f64::total_cmp);
    let p10 = l_vals[((l_vals.len() - 1) as f64 * 0.10).round() as usize];
    let p95 = l_vals[((l_vals.len() - 1) as f64 * 0.95).round() as usize];
    Some((p95 - p10).max(0.0) as f32)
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
