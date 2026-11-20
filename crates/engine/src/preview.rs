//! The preview voice: one-shot sounds that play over — or without —
//! the transport. Two commands drive it: `preview_sample` (hear a
//! sample-browser hit) and `audition_note` (PC keyboard as piano: hear
//! what a key on a track would play).
//!
//! Everything here runs on the control thread: file I/O, WAV decoding
//! and pad resolution all happen before a [`Preview`] crosses the
//! control ring, so the audio thread only stores it into a voice slot.

use std::path::Path;
use std::sync::Arc;

use rdaw_core::{Pad, PAD_GAIN_MAX_DB, PAD_GAIN_MIN_DB};

use crate::compile::{db_to_lin, pad_params};
use crate::kit;

/// Clamp a possibly non-finite value into `lo..=hi`; `fallback` when
/// NaN/∞ — a hand-built [`Preview`] or pad may carry anything.
fn clamp_finite(v: f64, lo: f64, hi: f64, fallback: f64) -> f64 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        fallback
    }
}

/// One preview playback: a decoded mono buffer plus the voice params,
/// fully resolved on the control thread. [`Engine::preview`] maps the
/// fields straight onto a voice — nothing is computed on the audio
/// thread.
///
/// [`Engine::preview`]: crate::Engine::preview
#[derive(Debug, Clone)]
pub struct Preview {
    /// The decoded mono sample buffer. Folder-file buffers are NOT
    /// `OnceLock`-pinned like kit buffers: when a voice lets go of the
    /// last ref it must be retired off the audio thread (the
    /// `AudioRenderer` retire ring does this).
    pub buffer: Arc<[f32]>,
    /// Linear gain: pad `gain_db` × velocity for an audition, preview
    /// `gain_db` for a sample preview.
    pub gain: f32,
    /// Equal-power stereo multipliers; both 1.0 at center.
    pub pan_l: f32,
    /// See [`Self::pan_l`].
    pub pan_r: f32,
    /// Playback rate: 2^(pitch/12) for pads; `source_rate/out_rate`
    /// for a previewed file decoded at another sample rate. 1.0 =
    /// native.
    pub rate: f32,
    /// First buffer frame played.
    pub start: u32,
    /// Buffer frame where playback stops (exclusive), ≤ buffer len.
    pub end: u32,
    /// Amp attack length in output frames; 0 = none.
    pub attack: u32,
    /// Amp decay length in output frames; 0 = none.
    pub decay: u32,
    /// Held sustain level 0..=1.
    pub sustain: f32,
    /// Amp release length in output frames; 0 = the engine's fixed
    /// 64-frame fade (never clicks).
    pub release: u32,
}

impl Preview {
    /// A flat whole-buffer one-shot: linear gain from `gain_db`
    /// (clamped to the pad range −60–12), center pan, no envelope —
    /// the sample plays exactly as stored.
    fn flat(buffer: Arc<[f32]>, gain_db: f64, rate: f32) -> Self {
        let gain_db = clamp_finite(gain_db, PAD_GAIN_MIN_DB, PAD_GAIN_MAX_DB, 0.0);
        Self {
            end: buffer.len() as u32,
            buffer,
            gain: db_to_lin(gain_db),
            pan_l: 1.0,
            pan_r: 1.0,
            rate,
            start: 0,
            attack: 0,
            decay: 0,
            sustain: 1.0,
            release: 0,
        }
    }
}

/// `preview_sample` for a `"kit:<name>"` target: the kit buffer played
/// flat (preview `gain_db`, no pad processing). `name` is the part
/// after `kit:` — callers already validated it; `None` means a stale
/// or bad call, never a panic.
pub fn kit_sample(name: &str, gain_db: f64) -> Option<Preview> {
    let buffer = kit::buffer(name)?;
    Some(Preview::flat(buffer, gain_db, 1.0))
}

/// `preview_sample` for a library-folder `.wav`: reads and decodes
/// `path` NOW, on the calling (control) thread — never call this from
/// the audio path. The buffer plays flat; `rate` becomes
/// `source_rate/out_rate` so a file decoded at another sample rate
/// plays at the right speed (the engine's linear-interp reader is the
/// only resampler today). `None` when the file can't be read or
/// decoded.
pub fn wav_file(path: &Path, gain_db: f64, out_sample_rate: u32) -> Option<Preview> {
    let bytes = std::fs::read(path).ok()?;
    let (buffer, src_rate) = kit::decode_wav(&bytes)?;
    let rate = if src_rate > 0 && out_sample_rate > 0 {
        src_rate as f32 / out_sample_rate as f32
    } else {
        1.0
    };
    Some(Preview::flat(buffer, gain_db, rate))
}

/// `audition_note`: resolve `pad` exactly the way [`compile`] does for
/// a note — kit buffer, `gain_db` × `velocity`, equal-power pan, pitch
/// rate, start/end trims and the ADSR — minus timeline position,
/// choke and note-off (an audition is a one instant hit: a gated pad
/// rings its sample out rather than stopping at a note length).
/// `None` when the pad's sample ref can't resolve (non-`kit:` or
/// unknown kit name).
///
/// [`compile`]: crate::compile
pub fn audition(pad: &Pad, velocity: f64, out_sample_rate: u32) -> Option<Preview> {
    let name = pad.sample.strip_prefix("kit:")?;
    let buffer = kit::buffer(name)?;
    let p = pad_params(pad, 0, buffer.len(), out_sample_rate);
    let vel = clamp_finite(velocity, 0.0, 1.0, rdaw_core::DEFAULT_VELOCITY);
    Some(Preview {
        buffer,
        gain: p.gain * vel as f32,
        pan_l: p.pan_l,
        pan_r: p.pan_r,
        rate: p.rate,
        start: p.start,
        end: p.end,
        attack: p.attack,
        decay: p.decay,
        sustain: p.sustain,
        release: p.release,
    })
}
