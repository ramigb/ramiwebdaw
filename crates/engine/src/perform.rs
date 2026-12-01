//! The performance layer's sound (docs/ideas/player-plan.md): pure curve
//! math shared by the GM/SoundFont renderer and the `perform` example.

use rdaw_core::{NotePerformance, Vibrato};

/// Piecewise-linear value of `[ms, value]` points at `ms`, holding the
/// first/last value outside them; `default` when there are no points.
pub fn curve(pts: &[[f32; 2]], ms: f64, default: f64) -> f64 {
    let Some(first) = pts.first() else {
        return default;
    };
    if ms <= f64::from(first[0]) {
        return f64::from(first[1]);
    }
    for w in pts.windows(2) {
        let (t0, v0, t1, v1) = (
            f64::from(w[0][0]),
            f64::from(w[0][1]),
            f64::from(w[1][0]),
            f64::from(w[1][1]),
        );
        if ms <= t1 {
            let k = if t1 > t0 { (ms - t0) / (t1 - t0) } else { 1.0 };
            return v0 + (v1 - v0) * k;
        }
    }
    f64::from(pts[pts.len() - 1][1])
}

/// Vibrato offset in cents at `ms` from the onset. The phase integrates a
/// rate gliding linearly from `rate_hz` to `rate_end_hz` over the note.
pub fn vibrato_cents(v: &Vibrato, ms: f64, len_ms: f64) -> f64 {
    let delay = f64::from(v.delay_ms);
    if ms <= delay {
        return 0.0;
    }
    let rate = f64::from(v.rate_hz);
    let rate_end = v.rate_end_hz.map_or(rate, f64::from);
    let t = (ms - delay) / 1000.0;
    let span = ((len_ms - delay) / 1000.0).max(1e-3);
    let slope = (rate_end - rate) / span;
    let phase = std::f64::consts::TAU * (rate * t + 0.5 * slope * t * t);
    let ramp = f64::from(v.ramp_ms);
    let amp = if ramp > 0.0 {
        ((ms - delay) / ramp).min(1.0)
    } else {
        1.0
    };
    f64::from(v.depth_cents) * amp * phase.sin()
}

/// Total pitch offset in cents (bend curve + vibrato) at `ms`.
pub fn pitch_cents(p: &NotePerformance, ms: f64, len_ms: f64) -> f64 {
    curve(&p.bend, ms, 0.0)
        + p.vibrato
            .as_ref()
            .map_or(0.0, |v| vibrato_cents(v, ms, len_ms))
}

/// Loudness 0–1 (the `expr` curve) at `ms`.
pub fn expr_level(p: &NotePerformance, ms: f64) -> f64 {
    curve(&p.expr, ms, 1.0).clamp(0.0, 1.0)
}

/// The cache identity of the gestures that change a rendered note's sound
/// (bend, vibrato, expr); `None` when the note sounds as written. Exact
/// values, not a hash: no collisions.
pub(crate) fn sound_key(p: Option<&NotePerformance>) -> Option<String> {
    let p = p.filter(|p| p.shapes_sound())?;
    Some(format!("{:?}", (&p.bend, &p.vibrato, &p.expr)))
}

/// A note's performed frames: onset shifted by `shift_ms` (never before 0),
/// sounding length scaled by `gate`.
pub(crate) fn frames(
    p: Option<&NotePerformance>,
    frame: u64,
    off: u64,
    sample_rate: u32,
) -> (u64, u64) {
    let Some(p) = p else {
        return (frame, off);
    };
    let sr = f64::from(sample_rate);
    let start = (frame as f64 + f64::from(p.shift_ms) * sr / 1000.0)
        .round()
        .max(0.0);
    let len = off.saturating_sub(frame) as f64 * f64::from(p.gate.unwrap_or(1.0));
    (start as u64, (start + len.round()) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_hold_and_interpolate() {
        let pts = [[0.0, -80.0], [100.0, 0.0]];
        assert_eq!(curve(&pts, -5.0, 9.0), -80.0);
        assert_eq!(curve(&pts, 50.0, 9.0), -40.0);
        assert_eq!(curve(&pts, 500.0, 9.0), 0.0);
        assert_eq!(curve(&[], 5.0, 9.0), 9.0);
        let v = Vibrato {
            delay_ms: 100.0,
            ramp_ms: 0.0,
            rate_hz: 5.0,
            depth_cents: 20.0,
            rate_end_hz: None,
        };
        assert_eq!(vibrato_cents(&v, 50.0, 1000.0), 0.0);
        assert!(
            (vibrato_cents(&v, 150.0, 1000.0) - 20.0).abs() < 1e-6,
            "peak a quarter period in"
        );
        let shifted = NotePerformance {
            shift_ms: -20.0,
            gate: Some(0.5),
            ..Default::default()
        };
        assert_eq!(frames(Some(&shifted), 480, 1480, 48_000), (0, 500));
        assert_eq!(frames(Some(&shifted), 4800, 5800, 48_000), (3840, 4340));
        assert!(
            sound_key(Some(&shifted)).is_none(),
            "timing alone keeps the cached sound"
        );
    }
}
