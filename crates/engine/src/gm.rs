//! Built-in General MIDI sound backend.
//!
//! The document stores only GM identities (`Instrument::Gm`). This module is
//! one replaceable implementation of those identities: the bundled public-
//! domain JNS-GM 2.0 SoundFont rendered through the MIT-licensed `rustysynth`
//! crate. Because notes are rendered while compiling (never on the audio
//! thread), the realtime engine keeps its fixed allocation-free voice pool;
//! replacing this module with a streaming SoundFont synth, better samples or
//! a plugin backend later does not change project data.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::{Arc, Mutex, OnceLock};

use rustysynth::{SoundFont, Synthesizer, SynthesizerSettings};

/// JNS-GM 2.0 by Jordi Navarro Subirana, marked public domain/CC0 by the
/// author/publisher. Bundled so the module works offline and needs no plugin.
const SF2_BYTES: &[u8] = include_bytes!("../../../assets/gm/Jnsgm2.sf2");

/// Longest rendered melodic gate. Longer notes still play for twelve seconds
/// per trigger, but are not pre-rendered unboundedly (memory stays bounded).
pub(crate) const MAX_GATE_SECONDS: u32 = 12;
/// Extra release rendered after note-off.
const RELEASE_SECONDS: f64 = 1.75;
/// Percussion renders are note-length independent (GM percussion is one-shot).
const PERCUSSION_SECONDS: f64 = 2.5;
/// Maximum distinct rendered note buffers kept in the process-wide cache.
const CACHE_CAP: usize = 32;

type CacheKey = (u8, bool, u8, u8, u32, u32);

fn sound_font() -> Option<Arc<SoundFont>> {
    static SF: OnceLock<Option<Arc<SoundFont>>> = OnceLock::new();
    SF.get_or_init(|| {
        let mut cursor = Cursor::new(SF2_BYTES);
        SoundFont::new(&mut cursor).ok().map(Arc::new)
    })
    .clone()
}

fn cache() -> &'static Mutex<HashMap<CacheKey, Arc<[f32]>>> {
    static CACHE: OnceLock<Mutex<HashMap<CacheKey, Arc<[f32]>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The cache key fields for one rendered GM note. `gate_frames` is the exact
/// note gate for melodic programs and zero for percussion.
pub(crate) fn key_for(
    program: u8,
    percussion: bool,
    key: u8,
    velocity: f64,
    gate_frames: u32,
    sample_rate: u32,
) -> (u8, bool, u8, u8, u32, u32) {
    let vel7 = (velocity.clamp(0.0, 1.0) * 127.0).round() as u8;
    (
        program.min(127),
        percussion,
        key.min(127),
        vel7,
        gate_frames,
        sample_rate,
    )
}

/// Effective pre-render gate: percussion is duration-independent; melodic
/// notes are capped so an extreme note length cannot allocate unbounded memory.
pub(crate) fn gate_frames(percussion: bool, note_frames: u64, sample_rate: u32) -> u32 {
    if percussion {
        0
    } else {
        note_frames.min(u64::from(MAX_GATE_SECONDS) * u64::from(sample_rate)) as u32
    }
}

/// Render one note to mono f32 at `sample_rate`, using the process-wide cache.
/// Returns `None` only if the embedded SoundFont cannot be parsed — callers
/// silently skip the note, honoring the engine's never-panic compile contract.
pub(crate) fn render_note(parts: CacheKey) -> Option<Arc<[f32]>> {
    if let Some(buf) = cache().lock().ok()?.get(&parts).cloned() {
        return Some(buf);
    }
    let (program, percussion, key, vel7, gate_frames, sample_rate) = parts;
    let sf = sound_font()?;
    let mut settings = SynthesizerSettings::new(sample_rate as i32);
    settings.block_size = 64;
    settings.maximum_polyphony = 32;
    settings.enable_reverb_and_chorus = false;
    let mut synth = Synthesizer::new(&sf, &settings).ok()?;
    let channel = if percussion { 9 } else { 0 };
    if !percussion {
        synth.process_midi_message(channel, 0xC0, i32::from(program), 0);
    }
    let gate = if percussion {
        (PERCUSSION_SECONDS * f64::from(sample_rate)).round() as usize
    } else {
        gate_frames as usize
    };
    let release = (RELEASE_SECONDS * f64::from(sample_rate)).round() as usize;
    let total = gate.saturating_add(release).max(1);
    let mut left = vec![0.0f32; total];
    let mut right = vec![0.0f32; total];
    synth.note_on(channel, i32::from(key), i32::from(vel7.max(1)));
    let gate = gate.min(total);
    synth.render(&mut left[..gate], &mut right[..gate]);
    synth.note_off(channel, i32::from(key));
    synth.render(&mut left[gate..], &mut right[gate..]);
    let mono: Vec<f32> = left
        .iter()
        .zip(right.iter())
        .map(|(l, r)| (l + r) * 0.5)
        .collect();
    let buf: Arc<[f32]> = mono.into();
    if let Ok(mut cache) = cache().lock() {
        if cache.len() >= CACHE_CAP {
            // Buffers already handed to compiled projects stay alive through
            // their Arcs; this only bounds future cache growth.
            cache.clear();
        }
        cache.insert(parts, Arc::clone(&buf));
    }
    Some(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soundfont_loads_and_renders_melodic_and_percussion() {
        let sr = 48_000;
        let piano = render_note(key_for(0, false, 60, 0.9, sr / 2, sr)).expect("piano renders");
        assert!(piano.len() > (sr / 2) as usize);
        assert!(piano.iter().any(|s| s.abs() > 0.001));
        let drum = render_note(key_for(0, true, 36, 0.9, 0, sr)).expect("drum renders");
        assert!(drum.iter().any(|s| s.abs() > 0.001));
    }

    #[test]
    fn bundled_soundfont_has_every_gm_program_and_standard_percussion_key() {
        let sr = 48_000;
        let sf = sound_font().expect("soundfont loads");
        let mut settings = SynthesizerSettings::new(sr as i32);
        settings.enable_reverb_and_chorus = false;
        let mut synth = Synthesizer::new(&sf, &settings).expect("synthesizer");
        let frames = (sr as usize) / 4;
        let mut left = vec![0.0f32; frames];
        let mut right = vec![0.0f32; frames];
        for program in 0..128 {
            synth.process_midi_message(0, 0xC0, program, 0);
            synth.note_on(0, 60, 100);
            left.fill(0.0);
            right.fill(0.0);
            synth.render(&mut left, &mut right);
            synth.note_off(0, 60);
            assert!(
                left.iter().chain(right.iter()).any(|s| s.abs() > 0.0001),
                "GM program {program} rendered silence"
            );
        }

        let frames = (sr as usize) / 2;
        let mut left = vec![0.0f32; frames];
        let mut right = vec![0.0f32; frames];
        for key in 35u8..=81 {
            synth.note_on(9, i32::from(key), 100);
            left.fill(0.0);
            right.fill(0.0);
            synth.render(&mut left, &mut right);
            synth.note_off(9, i32::from(key));
            assert!(
                left.iter().chain(right.iter()).any(|s| s.abs() > 0.0001),
                "GM percussion key {key} rendered silence"
            );
        }
    }
}
