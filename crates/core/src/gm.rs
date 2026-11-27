//! General MIDI instrument identity tables.
//!
//! These names and numbers are part of the musical document, not of any one
//! sound implementation. A project stores "GM program 0" or "GM percussion";
//! the engine is free to render those identities with the bundled SoundFont
//! today or a better synth/sample library tomorrow without rewriting notes.

/// Official General MIDI melodic program names, indexed by MIDI program
/// number 0–127. Humans often number them 1–128; commands and docs use the
/// MIDI-native 0–127 form used everywhere else in RamiWebDAW.
pub const GM_PROGRAM_NAMES: [&str; 128] = [
    "Acoustic Grand Piano",
    "Bright Acoustic Piano",
    "Electric Grand Piano",
    "Honky-tonk Piano",
    "Electric Piano 1",
    "Electric Piano 2",
    "Harpsichord",
    "Clavinet",
    "Celesta",
    "Glockenspiel",
    "Music Box",
    "Vibraphone",
    "Marimba",
    "Xylophone",
    "Tubular Bells",
    "Dulcimer",
    "Drawbar Organ",
    "Percussive Organ",
    "Rock Organ",
    "Church Organ",
    "Reed Organ",
    "Accordion",
    "Harmonica",
    "Tango Accordion",
    "Acoustic Guitar (nylon)",
    "Acoustic Guitar (steel)",
    "Electric Guitar (jazz)",
    "Electric Guitar (clean)",
    "Electric Guitar (muted)",
    "Overdriven Guitar",
    "Distortion Guitar",
    "Guitar Harmonics",
    "Acoustic Bass",
    "Electric Bass (finger)",
    "Electric Bass (pick)",
    "Fretless Bass",
    "Slap Bass 1",
    "Slap Bass 2",
    "Synth Bass 1",
    "Synth Bass 2",
    "Violin",
    "Viola",
    "Cello",
    "Contrabass",
    "Tremolo Strings",
    "Pizzicato Strings",
    "Orchestral Harp",
    "Timpani",
    "String Ensemble 1",
    "String Ensemble 2",
    "Synth Strings 1",
    "Synth Strings 2",
    "Choir Aahs",
    "Voice Oohs",
    "Synth Voice",
    "Orchestra Hit",
    "Trumpet",
    "Trombone",
    "Tuba",
    "Muted Trumpet",
    "French Horn",
    "Brass Section",
    "Synth Brass 1",
    "Synth Brass 2",
    "Soprano Sax",
    "Alto Sax",
    "Tenor Sax",
    "Baritone Sax",
    "Oboe",
    "English Horn",
    "Bassoon",
    "Clarinet",
    "Piccolo",
    "Flute",
    "Recorder",
    "Pan Flute",
    "Blown Bottle",
    "Shakuhachi",
    "Whistle",
    "Ocarina",
    "Square Lead",
    "Saw Lead",
    "Calliope Lead",
    "Chiff Lead",
    "Charang Lead",
    "Voice Lead",
    "Fifths Lead",
    "Bass + Lead",
    "Synth Pad (new age)",
    "Synth Pad (warm)",
    "Synth Pad (polysynth)",
    "Synth Pad (choir)",
    "Synth Pad (bowed)",
    "Synth Pad (metallic)",
    "Synth Pad (halo)",
    "Synth Pad (sweep)",
    "FX (rain)",
    "FX (soundtrack)",
    "FX (crystal)",
    "FX (atmosphere)",
    "FX (brightness)",
    "FX (goblins)",
    "FX (echoes)",
    "FX (sci-fi)",
    "Sitar",
    "Banjo",
    "Shamisen",
    "Koto",
    "Kalimba",
    "Bagpipe",
    "Fiddle",
    "Shanai",
    "Tinkle Bell",
    "Agogo",
    "Steel Drums",
    "Woodblock",
    "Taiko Drum",
    "Melodic Tom",
    "Synth Drum",
    "Reverse Cymbal",
    "Guitar Fret Noise",
    "Breath Noise",
    "Seashore",
    "Bird Tweet",
    "Telephone Ring",
    "Helicopter",
    "Applause",
    "Gunshot",
];

/// The canonical preset id of a melodic GM program: `gm_000` … `gm_127`.
pub fn gm_program_preset_id(program: u8) -> String {
    format!("gm_{program:03}")
}

/// Parse a melodic GM preset id written by [`gm_program_preset_id`].
pub fn parse_gm_program_preset_id(id: &str) -> Option<u8> {
    let digits = id.strip_prefix("gm_")?;
    if digits.len() != 3 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u8>().ok().filter(|p| *p < 128)
}

/// The percussion preset id for the standard GM drum map.
pub const GM_PERCUSSION_PRESET_ID: &str = "gm_percussion_standard";

/// `(MIDI key, name)` rows of the standard General MIDI percussion map.
/// Keys outside this list are still valid MIDI notes; they simply have no
/// standardized GM percussion name.
pub const GM_PERCUSSION: &[(u8, &str)] = &[
    (35, "Acoustic Bass Drum"),
    (36, "Bass Drum 1"),
    (37, "Side Stick"),
    (38, "Acoustic Snare"),
    (39, "Hand Clap"),
    (40, "Electric Snare"),
    (41, "Low Floor Tom"),
    (42, "Closed Hi-Hat"),
    (43, "High Floor Tom"),
    (44, "Pedal Hi-Hat"),
    (45, "Low Tom"),
    (46, "Open Hi-Hat"),
    (47, "Low-Mid Tom"),
    (48, "Hi-Mid Tom"),
    (49, "Crash Cymbal 1"),
    (50, "High Tom"),
    (51, "Ride Cymbal 1"),
    (52, "Chinese Cymbal"),
    (53, "Ride Bell"),
    (54, "Tambourine"),
    (55, "Splash Cymbal"),
    (56, "Cowbell"),
    (57, "Crash Cymbal 2"),
    (58, "Vibraslap"),
    (59, "Ride Cymbal 2"),
    (60, "Hi Bongo"),
    (61, "Low Bongo"),
    (62, "Mute Hi Conga"),
    (63, "Open Hi Conga"),
    (64, "Low Conga"),
    (65, "High Timbale"),
    (66, "Low Timbale"),
    (67, "High Agogo"),
    (68, "Low Agogo"),
    (69, "Cabasa"),
    (70, "Maracas"),
    (71, "Short Whistle"),
    (72, "Long Whistle"),
    (73, "Short Guiro"),
    (74, "Long Guiro"),
    (75, "Claves"),
    (76, "Hi Wood Block"),
    (77, "Low Wood Block"),
    (78, "Mute Cuica"),
    (79, "Open Cuica"),
    (80, "Mute Triangle"),
    (81, "Open Triangle"),
];

/// A UI/agent-friendly broad role for a GM program. This is only a default
/// for newly created tracks; users can change the role afterwards.
pub fn gm_program_role(program: u8) -> &'static str {
    match program {
        32..=39 => "bass",
        80..=87 => "lead",
        96..=103 | 120..=127 => "fx",
        112..=119 => "drums",
        40..=55 | 56..=63 | 88..=95 => "chords",
        _ => "lead",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gm_tables_cover_the_standard() {
        assert_eq!(GM_PROGRAM_NAMES.len(), 128);
        assert!(GM_PROGRAM_NAMES.iter().all(|n| !n.trim().is_empty()));
        assert!(GM_PERCUSSION.len() >= 47);
        assert_eq!(GM_PERCUSSION[0].0, 35);
        assert_eq!(GM_PERCUSSION.last().unwrap().0, 81);
    }

    #[test]
    fn gm_preset_ids_round_trip() {
        for program in [0, 1, 32, 127] {
            assert_eq!(
                parse_gm_program_preset_id(&gm_program_preset_id(program)),
                Some(program)
            );
        }
        assert_eq!(parse_gm_program_preset_id("gm_128"), None);
        assert_eq!(parse_gm_program_preset_id("gm_percussion_standard"), None);
    }
}
