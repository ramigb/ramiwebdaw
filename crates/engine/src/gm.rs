//! SoundFont sound backend: the built-in General MIDI identities and
//! user-loaded `.sf2` fonts (`Instrument::SoundFont`).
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
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use rdaw_core::Instrument;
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
/// Maximum user fonts kept parsed in memory (rustysynth holds every sample).
const FONT_CAP: usize = 6;
/// Largest user font file accepted (the media-blob cap).
const FONT_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Which sound one note renders with. `font` is a user font's blob hash
/// (`None` = the bundled GM font); `bank` ≥ 128 is a drum-kit bank.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Voice<'a> {
    pub font: Option<&'a str>,
    pub bank: u16,
    pub program: u8,
    pub percussion: bool,
}

/// The voice an instrument plays through this backend, if any.
pub(crate) fn voice_of(instrument: &Instrument) -> Option<Voice<'_>> {
    match instrument {
        Instrument::Gm {
            program,
            percussion,
        } => Some(Voice {
            font: None,
            bank: 0,
            program: *program,
            percussion: *percussion,
        }),
        Instrument::SoundFont {
            font, bank, preset, ..
        } => Some(Voice {
            font: Some(font.as_str()),
            bank: *bank,
            program: *preset,
            percussion: *bank >= 128,
        }),
        _ => None,
    }
}

/// Cache key of one rendered note: (font, bank, program, percussion, key,
/// velocity 0–127, gate frames, sample rate).
pub(crate) type CacheKey = (Option<String>, u16, u8, bool, u8, u8, u32, u32);

fn bundled_font() -> Option<Arc<SoundFont>> {
    static SF: OnceLock<Option<Arc<SoundFont>>> = OnceLock::new();
    SF.get_or_init(|| {
        let mut cursor = Cursor::new(SF2_BYTES);
        SoundFont::new(&mut cursor).ok().map(Arc::new)
    })
    .clone()
}

fn fonts() -> &'static Mutex<HashMap<String, Arc<SoundFont>>> {
    static FONTS: OnceLock<Mutex<HashMap<String, Arc<SoundFont>>>> = OnceLock::new();
    FONTS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Parse the user font at `path` (blob `hash`) into the process-wide font
/// table, unless it is already there. Fonts are untrusted (imported or
/// synced): oversize files and parse failures — including a panic inside the
/// parser — are `Err`s, never a crash. Call off the audio thread.
pub fn load_font(hash: &str, path: &Path) -> Result<(), String> {
    if fonts()
        .lock()
        .map_err(|_| "font table poisoned")?
        .contains_key(hash)
    {
        return Ok(());
    }
    let size = std::fs::metadata(path)
        .map_err(|e| format!("cannot read \"{}\": {e}", path.display()))?
        .len();
    if size > FONT_MAX_BYTES {
        return Err(format!("SoundFont is {size} bytes, over the 2 GB limit"));
    }
    let file = std::fs::File::open(path)
        .map_err(|e| format!("cannot read \"{}\": {e}", path.display()))?;
    let mut reader = std::io::BufReader::new(file);
    let sf = catch_unwind(AssertUnwindSafe(|| SoundFont::new(&mut reader)))
        .map_err(|_| "the SoundFont parser crashed on this file".to_string())?
        .map_err(|e| format!("not a readable SF2 SoundFont: {e:?}"))?;
    let mut table = fonts().lock().map_err(|_| "font table poisoned")?;
    if table.len() >= FONT_CAP {
        // shortcut: drops every loaded font; the next compile reloads the ones
        // still in use. Upgrade to LRU if projects use more than FONT_CAP fonts.
        table.clear();
    }
    table.insert(hash.to_string(), Arc::new(sf));
    Ok(())
}

fn font_for(font: Option<&str>) -> Option<Arc<SoundFont>> {
    match font {
        None => bundled_font(),
        Some(hash) => fonts().lock().ok()?.get(hash).cloned(),
    }
}

fn cache() -> &'static Mutex<HashMap<CacheKey, Arc<[f32]>>> {
    static CACHE: OnceLock<Mutex<HashMap<CacheKey, Arc<[f32]>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The cache key for one rendered note. `gate_frames` is the exact note
/// gate for melodic voices and zero for percussion.
pub(crate) fn key_for(
    voice: Voice<'_>,
    key: u8,
    velocity: f64,
    gate_frames: u32,
    sample_rate: u32,
) -> CacheKey {
    let vel7 = (velocity.clamp(0.0, 1.0) * 127.0).round() as u8;
    (
        voice.font.map(str::to_string),
        voice.bank,
        voice.program.min(127),
        voice.percussion,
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
/// Returns `None` when the font is not loaded (a user font not yet synced or
/// unreadable) or cannot render — callers silently skip the note, honoring
/// the engine's never-panic compile contract.
pub(crate) fn render_note(parts: CacheKey) -> Option<Arc<[f32]>> {
    if let Some(buf) = cache().lock().ok()?.get(&parts).cloned() {
        return Some(buf);
    }
    // Fonts are untrusted (synced blobs): a parser-accepted font with bad
    // indices must not take the host down mid-compile.
    let mono = catch_unwind(AssertUnwindSafe(|| render_mono(&parts))).ok()??;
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

fn render_mono(parts: &CacheKey) -> Option<Vec<f32>> {
    let (ref font, bank, program, percussion, key, vel7, gate_frames, sample_rate) = *parts;
    let sf = font_for(font.as_deref())?;
    let mut settings = SynthesizerSettings::new(sample_rate as i32);
    settings.block_size = 64;
    settings.maximum_polyphony = 32;
    settings.enable_reverb_and_chorus = false;
    let mut synth = Synthesizer::new(&sf, &settings).ok()?;
    let channel = if percussion { 9 } else { 0 };
    if font.is_some() {
        // Channel 9 adds 128 to the selected bank itself.
        let select = if percussion {
            bank.saturating_sub(128)
        } else {
            bank
        };
        synth.process_midi_message(channel, 0xB0, 0x00, i32::from(select.min(127)));
        synth.process_midi_message(channel, 0xC0, i32::from(program), 0);
    } else if !percussion {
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
    Some(mono)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soundfont_loads_and_renders_melodic_and_percussion() {
        let sr = 48_000;
        let gm = |program, percussion| Voice {
            font: None,
            bank: 0,
            program,
            percussion,
        };
        let piano = render_note(key_for(gm(0, false), 60, 0.9, sr / 2, sr)).expect("piano renders");
        assert!(piano.len() > (sr / 2) as usize);
        assert!(piano.iter().any(|s| s.abs() > 0.001));
        let drum = render_note(key_for(gm(0, true), 36, 0.9, 0, sr)).expect("drum renders");
        assert!(drum.iter().any(|s| s.abs() > 0.001));
    }

    #[test]
    fn bundled_soundfont_has_every_gm_program_and_standard_percussion_key() {
        let sr = 48_000;
        let sf = bundled_font().expect("soundfont loads");
        let mut settings = SynthesizerSettings::new(sr);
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

    #[test]
    fn user_font_renders_by_hash_and_keys_the_cache_by_font_and_bank() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("font.sf2");
        std::fs::write(&path, SF2_BYTES).unwrap();
        load_font("userfont", &path).expect("loads");
        let sr = 48_000;
        let user = Voice {
            font: Some("userfont"),
            bank: 0,
            program: 40,
            percussion: false,
        };
        let gm = Voice {
            font: None,
            bank: 0,
            program: 40,
            percussion: false,
        };
        assert_ne!(
            key_for(user, 60, 0.9, sr / 4, sr),
            key_for(gm, 60, 0.9, sr / 4, sr)
        );
        let banked = Voice { bank: 1, ..user };
        assert_ne!(
            key_for(user, 60, 0.9, sr / 4, sr),
            key_for(banked, 60, 0.9, sr / 4, sr)
        );
        let a = render_note(key_for(user, 60, 0.9, sr / 4, sr)).expect("user font renders");
        assert!(a.iter().any(|s| s.abs() > 0.001));
        let kit = Voice {
            bank: 128,
            program: 0,
            percussion: true,
            ..user
        };
        let d = render_note(key_for(kit, 38, 0.9, 0, sr)).expect("user drum kit renders");
        assert!(d.iter().any(|s| s.abs() > 0.001));
        // A font that never loaded renders nothing, it does not panic.
        let missing = Voice {
            font: Some("nope"),
            ..user
        };
        assert!(render_note(key_for(missing, 60, 0.9, 10, sr)).is_none());
    }

    #[test]
    fn garbage_font_is_an_error_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad.sf2");
        let mut bytes = SF2_BYTES[..4096].to_vec();
        bytes.extend_from_slice(&[0xff; 512]);
        std::fs::write(&path, bytes).unwrap();
        assert!(load_font("bad", &path).is_err());
        std::fs::write(&path, b"not a soundfont").unwrap();
        assert!(load_font("bad2", &path).is_err());
    }
}
