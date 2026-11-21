//! Per-strip peak meters: lock-free "peak since last read" levels the
//! audio thread publishes and the control thread drains.
//!
//! The tap is a fixed-size, preallocated array shared by `Arc` between
//! the [`Engine`](crate::Engine) (or the `AudioRenderer` wrapping it)
//! and the [`EngineHandle`](crate::EngineHandle): metering a finished
//! bus block costs two `fetch_max`es — no allocation, locks or logging
//! on the audio thread, no lock on the reader either. The control side
//! maps bus index → strip id itself (it knows the compiled
//! [`Mixer`](crate::Mixer) order: tracks, returns, master); the audio
//! thread only ever sees bus numbers.

use std::sync::atomic::{AtomicU32, Ordering};

/// How many buses the tap can hold — two atomics each (L, R). Buses at
/// or beyond this simply are not metered: the mixer keeps sounding,
/// their slots stay zero. 256 covers tracks + returns + master of any
/// realistic project while keeping the tap a fixed 2 KiB preallocated
/// array — sized at construction so metering never allocates.
pub const METER_BUS_CAP: usize = 256;

/// Lock-free per-bus peak tap. Two atomics per bus — `[bus * 2]` is L,
/// `[bus * 2 + 1]` is R — each holding `f32::to_bits` of the absolute
/// peak seen since the last [`Self::take`]. Non-negative `f32` bit
/// patterns order like `u32`, so `fetch_max` is a correct
/// "raise the peak" update and `take` swapping back to 0 gives
/// "peak since last read" semantics: silence reports 0.0 linear.
#[derive(Debug)]
pub struct SharedMeters {
    peaks: [AtomicU32; METER_BUS_CAP * 2],
}

impl SharedMeters {
    /// A zeroed tap — built once, off the audio thread, at engine
    /// construction.
    pub fn new() -> Self {
        Self {
            peaks: std::array::from_fn(|_| AtomicU32::new(0)),
        }
    }

    /// Audio-thread side: raise bus `bus`'s peak to the absolute peaks
    /// `l`/`r` of the block it just produced (post-insert, post-fader —
    /// what the bus feeds its outputs). A bus at or beyond
    /// [`METER_BUS_CAP`] is not metered.
    #[inline]
    pub(crate) fn report(&self, bus: usize, l: f32, r: f32) {
        if bus >= METER_BUS_CAP {
            return;
        }
        // `.max(0.0)` keeps NaN out: its bit pattern orders above every
        // real level and would pin the meter to nonsense forever.
        self.peaks[bus * 2].fetch_max(l.abs().max(0.0).to_bits(), Ordering::Relaxed);
        self.peaks[bus * 2 + 1].fetch_max(r.abs().max(0.0).to_bits(), Ordering::Relaxed);
    }

    /// Control-thread side: swap every accumulated peak back to zero
    /// and report the linear stereo peak of each of the first `n` buses
    /// ("peak since last take"). `out` is cleared, then holds exactly
    /// `n` entries — buses at/beyond [`METER_BUS_CAP`] and strips that
    /// made no sound read `(0.0, 0.0)`.
    pub fn take(&self, n: usize, out: &mut Vec<(f32, f32)>) {
        out.clear();
        out.reserve(n);
        for i in 0..n.min(METER_BUS_CAP) {
            let l = self.peaks[i * 2].swap(0, Ordering::Relaxed);
            let r = self.peaks[i * 2 + 1].swap(0, Ordering::Relaxed);
            out.push((f32::from_bits(l), f32::from_bits(r)));
        }
        out.resize(n, (0.0, 0.0));
    }
}

impl Default for SharedMeters {
    fn default() -> Self {
        Self::new()
    }
}
