//! A single biquad section (transposed direct form II), shared by the
//! K-weighting filter and the octave band-pass filters.

/// Biquad with pre-normalized coefficients (`a0` folded in) and
/// transposed-DF-II state `z1`, `z2`.
pub struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    /// A section with numerator `b0 + b1·z⁻¹ + b2·z⁻²` over
    /// denominator `1 + a1·z⁻¹ + a2·z⁻²` (already normalized).
    pub fn new(b0: f64, b1: f64, b2: f64, a1: f64, a2: f64) -> Self {
        Self {
            b0,
            b1,
            b2,
            a1,
            a2,
            z1: 0.0,
            z2: 0.0,
        }
    }

    /// RBJ band-pass with constant 0 dB peak gain (`|H(f0)| = 1`) —
    /// used for the octave bands, where `q = f0 / bandwidth`.
    pub fn bandpass(f0: f64, q: f64, rate: f64) -> Self {
        let w0 = 2.0 * std::f64::consts::PI * f0 / rate;
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self::new(
            alpha / a0,
            0.0,
            -alpha / a0,
            -2.0 * w0.cos() / a0,
            (1.0 - alpha) / a0,
        )
    }

    /// One sample through the section.
    pub fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}
