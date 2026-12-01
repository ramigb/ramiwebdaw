//! The performance layer's sound (docs/ideas/player-plan.md): pure curve
//! math shared by the GM/SoundFont renderer and the `perform` example.

use rdaw_core::{NotePerformance, Vibrato, PERF_CURVE_MAX_POINTS};

/// Frames between control updates for the live voices (as GM's 64-frame
/// blocks); values ramp linearly in between, so no zipper noise.
pub const CTRL: u32 = 64;

/// A note's sound-shaping gestures in fixed-size form, for the Synth and
/// Resynth voices: `Copy`, no heap, so a voice holds it by value and it
/// survives project swaps (an index into a per-project table would not).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gestures {
    bend: [[f32; 2]; PERF_CURVE_MAX_POINTS],
    bend_len: u8,
    expr: [[f32; 2]; PERF_CURVE_MAX_POINTS],
    expr_len: u8,
    vibrato: Option<Vibrato>,
    /// Sounding length in ms (the vibrato rate glide spans it).
    len_ms: f64,
}

impl Gestures {
    /// `None` when the note sounds as written (timing-only or no gestures).
    pub fn new(p: Option<&NotePerformance>, len_ms: f64) -> Option<Self> {
        let p = p.filter(|p| p.shapes_sound())?;
        let pack = |src: &[[f32; 2]]| {
            let mut a = [[0.0; 2]; PERF_CURVE_MAX_POINTS];
            let n = src.len().min(PERF_CURVE_MAX_POINTS);
            a[..n].copy_from_slice(&src[..n]);
            (a, n as u8)
        };
        let (bend, bend_len) = pack(&p.bend);
        let (expr, expr_len) = pack(&p.expr);
        Some(Self {
            bend,
            bend_len,
            expr,
            expr_len,
            vibrato: p.vibrato,
            len_ms,
        })
    }

    /// (pitch offset in cents, loudness 0–1) at `ms` from the onset.
    /// Each dimension is absent when the note has no gesture for it.
    pub fn controls(&self, ms: f64) -> (Option<f64>, Option<f64>) {
        let cents = curve(&self.bend[..usize::from(self.bend_len)], ms, 0.0)
            + self
                .vibrato
                .as_ref()
                .map_or(0.0, |v| vibrato_cents(v, ms, self.len_ms));
        let expr = curve(&self.expr[..usize::from(self.expr_len)], ms, 1.0).clamp(0.0, 1.0);
        (
            (self.bend_len != 0 || self.vibrato.is_some()).then_some(cents),
            (self.expr_len != 0).then_some(expr),
        )
    }

    fn at(&self, ms: f64) -> (f64, f64) {
        let (cents, expr) = self.controls(ms);
        ((cents.unwrap_or(0.0) / 1200.0).exp2(), expr.unwrap_or(1.0))
    }
}

/// Plays a voice's gestures frame by frame from its sounding onset.
/// Audio-thread safe: no allocation; the curves are read every
/// [`CTRL`] frames.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Follower {
    g: Option<Gestures>,
    frame: u32,
    ms_per_frame: f64,
    ratio: f64,
    d_ratio: f64,
    gain: f64,
    d_gain: f64,
}

impl Follower {
    pub(crate) fn new(g: Option<Gestures>, sample_rate: u32) -> Self {
        let (ratio, gain) = g.map_or((1.0, 1.0), |g| g.at(0.0));
        Self {
            g,
            ms_per_frame: 1000.0 / f64::from(sample_rate.max(1)),
            ratio,
            gain,
            ..Self::default()
        }
    }

    /// This sounding frame's (pitch ratio, loudness); (1, 1) without gestures.
    #[inline]
    pub(crate) fn next(&mut self) -> (f64, f32) {
        let Some(g) = &self.g else {
            return (1.0, 1.0);
        };
        if self.frame.is_multiple_of(CTRL) {
            let (r, e) = g.at(f64::from(self.frame + CTRL) * self.ms_per_frame);
            self.d_ratio = (r - self.ratio) / f64::from(CTRL);
            self.d_gain = (e - self.gain) / f64::from(CTRL);
        }
        let out = (self.ratio, self.gain as f32);
        self.ratio += self.d_ratio;
        self.gain += self.d_gain;
        self.frame = self.frame.saturating_add(1);
        out
    }
}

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
        assert!(Gestures::new(Some(&shifted), 100.0).is_none());

        // An octave bend reached after 10 ms, expr fading to half.
        let up = NotePerformance {
            bend: vec![[0.0, 0.0], [10.0, 1200.0]],
            expr: vec![[0.0, 1.0], [10.0, 0.5]],
            ..Default::default()
        };
        let mut f = Follower::new(Gestures::new(Some(&up), 1000.0), 48_000);
        assert_eq!(f.next(), (1.0, 1.0));
        let (r, e) = (0..1000).map(|_| f.next()).last().unwrap();
        assert!((r - 2.0).abs() < 1e-9 && (e - 0.5).abs() < 1e-6, "{r} {e}");
        assert_eq!(Follower::new(None, 48_000).next(), (1.0, 1.0));
    }
}
