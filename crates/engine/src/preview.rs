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

use rdaw_core::{Instrument, Pad, SamplerMode, PAD_GAIN_MAX_DB, PAD_GAIN_MIN_DB};

use crate::compile::{db_to_lin, pad_params, slicer_pad_params, synth_patch, DIRECT_BUS};
use crate::gm;
use crate::kit;
use crate::synth::{SynthPool, MIN_FADE};

/// Seconds an instrument audition holds the note before note-off.
const GATE_SECS: f64 = 0.5;
/// Hard cap on a rendered instrument audition, in seconds.
const MAX_SECS: f64 = 2.0;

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
    /// True: a new preview cuts the sounding ones (sample browser).
    /// False: it layers on them, so PC-keyboard auditions play chords.
    pub cuts: bool,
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
            cuts: true,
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
/// `audio` is the decoded buffer of an imported-audio pad (the host's
/// decode cache); `kit:` pads ignore it. `None` when the sample
/// can't resolve (unknown kit name, no or empty buffer).
///
/// [`compile`]: crate::compile
pub fn audition(
    pad: &Pad,
    velocity: f64,
    out_sample_rate: u32,
    audio: Option<Arc<[f32]>>,
) -> Option<Preview> {
    let buffer = match pad.sample.strip_prefix("kit:") {
        Some(name) => kit::buffer(name)?,
        None => audio.filter(|b| !b.is_empty())?,
    };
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
        cuts: false,
    })
}

/// `audition_note` on a non-kit instrument track: build the [`Preview`]
/// for `key` exactly the way playback would sound it — all on the
/// calling (control) thread, so allocation is fine here.
///
/// - `Instrument::Synth` (`synth_basic`, `808`): the param map compiles
///   to a [`SynthPatch`] and one synth voice renders the note into a
///   mono buffer — the same [`SynthPool`] code a scheduled note uses,
///   not a second synth. The buffer plays flat (the patch's gain and
///   the velocity are already baked in).
/// - `SamplerMode::Melodic`: the kit buffer pitched by
///   `2^((key − root)/12)` — the same rate a scheduled melodic event
///   computes — gated `GATE_SECS`, then the `MIN_FADE` tail a melodic
///   note-off applies.
/// - `Instrument::Slicer`: slice `key − root_key` resolved through
///   [`slicer_pad_params`], the same params a scheduled slice compiles
///   to. `audio` is the slice file's decoded buffer (resolved by the
///   host); `None` while it is unsynced or undecodable → `None`, silent
///   like playback.
///
/// `None` when the note cannot sound: a kit instrument (use
/// [`audition`]), a melodic sample ref compile would also skip
/// (non-`kit:` or an unknown kit name), a slicer key with no slice.
pub fn audition_instrument(
    instrument: &Instrument,
    key: u8,
    velocity: f64,
    out_sample_rate: u32,
    audio: Option<Arc<[f32]>>,
) -> Option<Preview> {
    let sr = out_sample_rate.max(1);
    let vel = clamp_finite(velocity, 0.0, 1.0, rdaw_core::DEFAULT_VELOCITY) as f32;
    let gate = (f64::from(sr) * GATE_SECS) as u32;
    match instrument {
        Instrument::Synth { params } => {
            let patch = synth_patch(params, sr);
            // Note-on for `gate` frames, then the amp release — the
            // voice floors a 0 release at MIN_FADE — plus a short
            // margin, the whole take capped at MAX_SECS.
            let release = patch.amp_release.max(MIN_FADE);
            // A mono synth plays one note at a time in playback, so its
            // auditions cut each other too; a poly synth plays chords.
            let mono = patch.mono;
            let frames = (u64::from(gate) + u64::from(release) + u64::from(MIN_FADE))
                .min((f64::from(sr) * MAX_SECS) as u64)
                .max(1) as usize;
            let mut pool = SynthPool::new();
            pool.trigger(patch, 0, 0, gate, key, vel, 0.0, sr, DIRECT_BUS, None);
            let mut stereo = vec![0.0f32; frames * 2];
            pool.render_into(&mut [], 0, frames, &mut stereo);
            let mut samples: Vec<f32> = stereo.chunks_exact(2).map(|c| c[0]).collect();
            // A capped render may end mid-release: fade the tail so
            // the flat preview's natural end never clicks.
            let fade = (MIN_FADE as usize).min(samples.len());
            let base = samples.len() - fade;
            for (i, s) in samples[base..].iter_mut().enumerate() {
                *s *= (fade - i) as f32 / fade.max(1) as f32;
            }
            Some(Preview {
                cuts: mono,
                ..Preview::flat(Arc::from(samples.as_slice()), 0.0, 1.0)
            })
        }
        Instrument::Gm { .. } | Instrument::SoundFont { .. } => {
            let voice = gm::voice_of(instrument)?;
            // Auditions use the same note renderer as compiled playback. The
            // note's velocity is part of the SoundFont render, so the preview
            // itself plays at unity gain.
            let gate = gm::gate_frames(voice.percussion, u64::from(gate), sr);
            let parts = gm::key_for(voice, key, velocity, gate, sr, None);
            let buffer = gm::render_note(parts, None)?;
            Some(Preview {
                cuts: false,
                ..Preview::flat(buffer, 0.0, 1.0)
            })
        }
        Instrument::Sampler {
            mode: SamplerMode::Melodic { sample, root },
        } => {
            let name = sample.strip_prefix("kit:")?;
            let buffer = kit::buffer(name)?;
            // Gated like a scheduled melodic note: hold `gate` output
            // frames, then the MIN_FADE release — `end` advances
            // through the buffer at `rate`, so the voice stops
            // gate+MIN_FADE output frames in. A buffer shorter than
            // that plays out naturally (no tail fade).
            let rate = 2f64.powf((f64::from(key) - f64::from(*root)) / 12.0) as f32;
            let held = (f64::from(gate) + f64::from(MIN_FADE)) * f64::from(rate);
            let end = (held.round() as u32).clamp(1, buffer.len().min(u32::MAX as usize) as u32);
            Some(Preview {
                buffer,
                gain: vel,
                pan_l: 1.0,
                pan_r: 1.0,
                rate,
                start: 0,
                end,
                attack: 0,
                decay: 0,
                sustain: 1.0,
                release: MIN_FADE,
                cuts: false,
            })
        }
        Instrument::Slicer {
            markers_sec,
            root_key,
            ..
        } => {
            let buffer = audio?;
            let p = slicer_pad_params(markers_sec, *root_key, key, 0, buffer.len(), sr)?;
            Some(Preview {
                buffer,
                gain: p.gain * vel,
                pan_l: p.pan_l,
                pan_r: p.pan_r,
                rate: p.rate,
                start: p.start,
                end: p.end,
                attack: p.attack,
                decay: p.decay,
                sustain: p.sustain,
                release: p.release,
                cuts: false,
            })
        }
        Instrument::Resynth { model } => {
            let patch = crate::resynth::ResynthPatch::compile(model, audio);
            let dur_sec = (model.duration_sec * model.decay_stretch).clamp(0.15, 2.0);
            let total = (f64::from(dur_sec) * f64::from(sr)).round().max(64.0) as usize;
            let mut pool = crate::resynth::ResynthPool::new(sr);
            pool.trigger(
                0,
                0,
                &patch,
                0,
                total.saturating_sub((0.03 * sr as f32) as usize) as u32,
                key,
                vel,
                0.0,
                None,
                |_| {},
            );
            let patches = [patch];
            let mut samples = vec![0.0f32; total];
            for slot in &mut samples {
                pool.render_sample(&patches, |_, s| *slot += s, |_| {});
            }
            let end = samples.len() as u32;
            Some(Preview {
                buffer: Arc::from(samples),
                gain: 1.0,
                pan_l: 1.0,
                pan_r: 1.0,
                rate: 1.0,
                start: 0,
                end,
                attack: 0,
                decay: 0,
                sustain: 1.0,
                release: MIN_FADE,
                cuts: false,
            })
        }
        // A kit track auditions its pad — `audition` covers it.
        _ => None,
    }
}
