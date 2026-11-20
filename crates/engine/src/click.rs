//! Metronome clicks: two synthesized one-shots — an accented downbeat
//! (higher pitch, louder) and a normal beat — built once process-wide in
//! a `OnceLock`, like the kit. Each is a ~30 ms sine burst with a fast
//! exponential decay and a short fade that lands the tail on exactly
//! zero.
//!
//! Buffers are synthesized at the kit rate (48 kHz) and play at native
//! rate — the same no-resampling shortcut as [`crate::kit`], so the
//! table needs no sample-rate parameter.

use std::f32::consts::TAU;
use std::sync::{Arc, OnceLock};

/// Synthesis rate: the kit rate, so the click is ~30 ms wherever it
/// plays.
const RATE: u32 = 48_000;
/// Click length: ~30 ms.
const LEN: usize = RATE as usize * 30 / 1000;
/// Samples at the tail faded to exactly zero, so the burst never cuts
/// off mid-cycle.
const TAIL_FADE: usize = 64;

/// `(normal, accent)` click buffers.
type ClickPair = (Arc<[f32]>, Arc<[f32]>);

fn clicks() -> &'static ClickPair {
    static CLICKS: OnceLock<ClickPair> = OnceLock::new();
    CLICKS.get_or_init(|| (synth(1200.0, 0.5), synth(2400.0, 1.0)))
}

/// The click buffer for one beat: `accent` selects the downbeat click
/// (bar starts, `tick % BAR_TICKS == 0`).
pub(crate) fn buffer(accent: bool) -> Arc<[f32]> {
    let (normal, accented) = clicks();
    if accent {
        accented.clone()
    } else {
        normal.clone()
    }
}

/// A `freq` Hz sine burst scaled to `gain`, with an `e^-8` exponential
/// decay across the buffer (tail ≈ −70 dB before the fade to zero).
fn synth(freq: f32, gain: f32) -> Arc<[f32]> {
    let mut buf: Vec<f32> = (0..LEN)
        .map(|n| {
            let env = (-8.0 * n as f32 / LEN as f32).exp();
            gain * (TAU * freq * n as f32 / RATE as f32).sin() * env
        })
        .collect();
    let fade = TAIL_FADE.min(buf.len());
    for i in 0..fade {
        let idx = buf.len() - 1 - i;
        buf[idx] *= i as f32 / fade as f32;
    }
    buf.into()
}
