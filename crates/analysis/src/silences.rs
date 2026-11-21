//! Silence detection on a short-window RMS.

/// Silent regions of mono `x` at `rate` Hz as `(start, end)` times in
/// **seconds**. A 10 ms RMS window (hop 2.5 ms) is "silent" when it
/// sits under `threshold_db` (dBFS); runs of silent windows at least
/// `min_silence_ms` long become regions. Leading and trailing silence
/// count. Because a region only spans fully-silent windows, each edge
/// lands within ~one hop of the true level crossing. Returns an empty
/// vec on empty input or when nothing qualifies; `rate == 0` returns
/// empty. Non-finite samples count as 0.
///
/// Example: `silences(&x, 48000, -60.0, 250.0)` — regions quieter
/// than −60 dBFS lasting ≥ 250 ms.
pub fn silences(x: &[f32], rate: u32, threshold_db: f32, min_silence_ms: f64) -> Vec<(f64, f64)> {
    if x.is_empty() || rate == 0 {
        return Vec::new();
    }
    let win = (rate as usize / 100).max(1); // 10 ms
    let hop = (win / 4).max(1); // 2.5 ms
    let thresh_ms = 10f64.powf(f64::from(threshold_db) / 10.0);
    let min_secs = min_silence_ms / 1000.0;
    let rate = f64::from(rate);

    // Flag each window; the last one is partial if the tail is short.
    let mut flags = Vec::with_capacity(x.len() / hop + 2);
    let mut s = 0usize;
    while s < x.len() {
        let end = (s + win).min(x.len());
        let mut sum = 0.0f64;
        for &v in &x[s..end] {
            if v.is_finite() {
                let v = f64::from(v);
                sum += v * v;
            }
        }
        flags.push(sum / (end - s) as f64 <= thresh_ms);
        s += hop;
    }

    // Merge runs of silent windows into regions, keep the long ones.
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < flags.len() {
        if !flags[i] {
            i += 1;
            continue;
        }
        let mut j = i;
        while j + 1 < flags.len() && flags[j + 1] {
            j += 1;
        }
        let t0 = (i * hop) as f64 / rate;
        let t1 = ((j * hop + win).min(x.len())) as f64 / rate;
        if t1 - t0 >= min_secs {
            out.push((t0, t1));
        }
        i = j + 1;
    }
    out
}
