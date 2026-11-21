//! Octave-band energies.

use crate::biquad::Biquad;
use crate::DB_FLOOR;
use std::f64::consts::SQRT_2;

/// Octave-band center frequencies used by [`spectrum_bands`], in Hz.
pub const BAND_CENTERS: [f32; 10] = [
    31.5, 63.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];

/// Energy of mono `x` at `rate` Hz in 10 octave bands centered at
/// [`BAND_CENTERS`], in dB. Each band is an RBJ band-pass biquad with
/// Q = √2 — a one-octave passband at 0 dB peak gain — and the band's
/// value is `10·log10` of the filtered mean square, so a sine lands
/// in its band at its own RMS level. Bands at or above Nyquist, and
/// empty or silent input, read [`DB_FLOOR`]. Non-finite samples count
/// as 0.
pub fn spectrum_bands(x: &[f32], rate: u32) -> [f32; 10] {
    let mut out = [DB_FLOOR; 10];
    if x.is_empty() || rate == 0 {
        return out;
    }
    for (i, &fc) in BAND_CENTERS.iter().enumerate() {
        // An octave band is centered at √2·f_low; a center at or
        // above Nyquist has no passband at all.
        if f64::from(fc) * 2.0 >= f64::from(rate) {
            continue;
        }
        let mut bp = Biquad::bandpass(f64::from(fc), SQRT_2, f64::from(rate));
        let mut sum = 0.0f64;
        for &s in x {
            let s = if s.is_finite() { f64::from(s) } else { 0.0 };
            let y = bp.process(s);
            sum += y * y;
        }
        let ms = sum / x.len() as f64;
        if ms > 0.0 {
            out[i] = (10.0 * ms.log10()) as f32;
        }
    }
    out
}
