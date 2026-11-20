//! Pure music theory: note roots, scale interval tables, and chord
//! spelling.
//!
//! Everything here is a pure function over strings and MIDI note
//! numbers — no Loro, no [`crate::Core`]. `set_key`/`scale_notes`/
//! `chord_notes` use these tables to validate args and spell notes, and
//! materialize uses them to validate the `key` written into the doc by
//! untrusted peers.

/// Canonical sharp spellings by pitch class (`ROOT_NAMES[0]` = `"C"` …
/// `ROOT_NAMES[11]` = `"B"`). Flats are accepted on input but always
/// stored/reported as the enharmonic sharp (`Db` → `C#`).
pub const ROOT_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

/// The scales `set_key` and `scale_notes` accept: id (snake_case,
/// matched case-insensitively) + semitone intervals from the root,
/// ascending and starting at 0.
pub const SCALES: &[(&str, &[u8])] = &[
    ("major", &[0, 2, 4, 5, 7, 9, 11]),
    ("minor", &[0, 2, 3, 5, 7, 8, 10]),
    ("dorian", &[0, 2, 3, 5, 7, 9, 10]),
    ("phrygian", &[0, 1, 3, 5, 7, 8, 10]),
    ("lydian", &[0, 2, 4, 6, 7, 9, 11]),
    ("mixolydian", &[0, 2, 4, 5, 7, 9, 10]),
    ("locrian", &[0, 1, 3, 5, 6, 8, 10]),
    ("harmonic_minor", &[0, 2, 3, 5, 7, 8, 11]),
    ("melodic_minor", &[0, 2, 3, 5, 7, 9, 11]),
    ("major_pentatonic", &[0, 2, 4, 7, 9]),
    ("minor_pentatonic", &[0, 3, 5, 7, 10]),
    ("blues", &[0, 3, 5, 6, 7, 10]),
    ("chromatic", &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]),
];

/// The chord qualities `chord_notes` parses after the root: suffix as it
/// appears in a chord symbol + semitone intervals from the chord root.
/// `""` is a plain major triad (`"A"` = A major).
pub const CHORD_QUALITIES: &[(&str, &[u8])] = &[
    ("", &[0, 4, 7]),
    ("m", &[0, 3, 7]),
    ("dim", &[0, 3, 6]),
    ("aug", &[0, 4, 8]),
    ("sus2", &[0, 2, 7]),
    ("sus4", &[0, 5, 7]),
    ("6", &[0, 4, 7, 9]),
    ("m6", &[0, 3, 7, 9]),
    ("7", &[0, 4, 7, 10]),
    ("maj7", &[0, 4, 7, 11]),
    ("m7", &[0, 3, 7, 10]),
    ("dim7", &[0, 3, 6, 9]),
    ("m7b5", &[0, 3, 6, 10]),
    ("9", &[0, 4, 7, 10, 14]),
    ("add9", &[0, 4, 7, 14]),
];

/// Names for diatonic-chord interval sets [`CHORD_QUALITIES`] does not
/// accept as input — only produced by [`diatonic_chord`] on harmonic /
/// melodic minor degrees.
const EXTRA_QUALITY_NAMES: &[(&[u8], &str)] =
    &[(&[0, 3, 7, 11], "m(maj7)"), (&[0, 4, 8, 11], "aug(maj7)")];

/// Parses a note root — a letter A–G with an optional `#` or `b`
/// accidental, case-insensitive (`"db"`, `"Db"`, `"DB"` all parse).
/// Returns `(pitch_class 0–11, canonical sharp spelling)`: flats map to
/// the enharmonic sharp (`Db` → `C#`, `Bb` → `A#`) and out-of-letter
/// sharps/flats fold (`E#` → `F`, `Cb` → `B`).
pub fn parse_root(s: &str) -> Option<(u8, &'static str)> {
    let s = s.trim();
    let mut chars = s.chars();
    let letter = chars.next()?.to_ascii_uppercase();
    let base = match letter {
        'C' => 0u8,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let rest = chars.as_str();
    let pc = match rest {
        "" => base,
        "#" => base + 1,
        "b" | "B" => base + 11, // −1 semitone
        _ => return None,
    } % 12;
    Some((pc, ROOT_NAMES[pc as usize]))
}

/// Looks up a scale id, case-insensitively (`"Minor"`, `"MINOR"` parse).
/// Returns `(canonical id, semitone intervals from the root)`.
pub fn parse_scale(s: &str) -> Option<(&'static str, &'static [u8])> {
    let lower = s.trim().to_lowercase();
    SCALES
        .iter()
        .find(|(name, _)| *name == lower)
        .map(|(name, intervals)| (*name, *intervals))
}

/// A parsed chord symbol like `"Am7"` or `"F#dim"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chord {
    /// Chord root pitch class, 0–11.
    pub root_pc: u8,
    /// Canonical sharp spelling of the root (`"Bb"` → `"A#"`).
    pub root: &'static str,
    /// Canonical quality suffix (`""` = major triad).
    pub quality: &'static str,
    /// Semitone intervals from the chord root.
    pub intervals: &'static [u8],
}

/// Parses a chord symbol: root (A–G, optional `#`/`b`, case-insensitive)
/// followed by a quality suffix. The quality is tried verbatim first,
/// then lowercased, so `"Am7"`, `"AM7"` and `"F#DIM"` all parse. Returns
/// `None` when the root letter or the quality is not recognized.
pub fn parse_chord(s: &str) -> Option<Chord> {
    let s = s.trim();
    if !s.is_ascii() {
        return None;
    }
    let bytes = s.as_bytes();
    let mut end = 1;
    if bytes.len() >= 2 && matches!(bytes[1], b'#' | b'b' | b'B') {
        end = 2;
    }
    let (pc, root) = parse_root(&s[..end.min(s.len())])?;
    let quality_raw = &s[end.min(s.len())..];
    let quality = CHORD_QUALITIES
        .iter()
        .find(|(q, _)| *q == quality_raw)
        .or_else(|| {
            let lower = quality_raw.to_lowercase();
            CHORD_QUALITIES.iter().find(|(q, _)| *q == lower)
        })?;
    Some(Chord {
        root_pc: pc,
        root,
        quality: quality.0,
        intervals: quality.1,
    })
}

/// Builds the diatonic triad (or seventh chord when `seventh`) on
/// `degree` (1-based) of a 7-note `scale` (semitone intervals from the
/// key root, ascending): scale steps `d`, `d+2`, `d+4` (+ `d+6`).
///
/// Returns `(degree root offset in semitones, chord intervals relative
/// to that root, chord suffix)` — the suffix is the [`CHORD_QUALITIES`]
/// name for the resulting quality (`"m"`, `"dim7"`, …) or a name from
/// [`EXTRA_QUALITY_NAMES`], or `None` when the chord matches no named
/// quality. Returns `None` when the scale is not heptatonic or `degree`
/// is outside 1–7.
pub fn diatonic_chord(
    scale: &[u8],
    degree: usize,
    seventh: bool,
) -> Option<(u8, Vec<u8>, Option<String>)> {
    if scale.len() != 7 || !(1..=7).contains(&degree) {
        return None;
    }
    let step = |i: usize| -> u16 { u16::from(scale[i % 7]) + 12 * (i / 7) as u16 };
    let root_off = step(degree - 1);
    let mut intervals: Vec<u8> = (0..if seventh { 4 } else { 3 })
        .map(|k| (step(degree - 1 + 2 * k) - root_off) as u8)
        .collect();
    intervals.dedup();
    let name = CHORD_QUALITIES
        .iter()
        .find(|(_, iv)| *iv == intervals.as_slice())
        .map(|(q, _)| q.to_string())
        .or_else(|| {
            EXTRA_QUALITY_NAMES
                .iter()
                .find(|(iv, _)| *iv == intervals.as_slice())
                .map(|(_, q)| q.to_string())
        });
    Some((root_off as u8, intervals, name))
}

/// MIDI key → scientific pitch name with sharps: 60 → `"C4"`,
/// 0 → `"C-1"`, 61 → `"C#4"`.
pub fn note_name(key: u8) -> String {
    let pc = usize::from(key % 12);
    let octave = i32::from(key) / 12 - 1;
    format!("{}{octave}", ROOT_NAMES[pc])
}

/// Comma-joined list of every valid scale id, for error messages.
pub fn scale_names() -> String {
    SCALES
        .iter()
        .map(|(n, _)| *n)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Comma-joined list of every valid chord quality suffix, for error
/// messages (`""` shown as `"" (major)`).
pub fn quality_names() -> String {
    CHORD_QUALITIES
        .iter()
        .map(|(q, _)| {
            if q.is_empty() {
                "\"\" (major)".to_string()
            } else {
                format!("\"{q}\"")
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_root_canonicalizes() {
        assert_eq!(parse_root("C"), Some((0, "C")));
        assert_eq!(parse_root("c"), Some((0, "C")));
        assert_eq!(parse_root("Db"), Some((1, "C#")));
        assert_eq!(parse_root("dB"), Some((1, "C#")));
        assert_eq!(parse_root("Eb"), Some((3, "D#")));
        assert_eq!(parse_root("Gb"), Some((6, "F#")));
        assert_eq!(parse_root("Ab"), Some((8, "G#")));
        assert_eq!(parse_root("Bb"), Some((10, "A#")));
        assert_eq!(parse_root(" a "), Some((9, "A")));
        assert_eq!(parse_root("E#"), Some((5, "F")));
        assert_eq!(parse_root("Cb"), Some((11, "B")));
        for bad in ["", "H", "C##", "Cbb", "C4", "sharp", "#C"] {
            assert!(parse_root(bad).is_none(), "bad={bad}");
        }
    }

    #[test]
    fn parse_scale_case_insensitive() {
        assert_eq!(
            parse_scale("minor"),
            Some(("minor", &[0, 2, 3, 5, 7, 8, 10][..]))
        );
        assert_eq!(parse_scale("Major").unwrap().0, "major");
        assert_eq!(parse_scale("DORIAN").unwrap().0, "dorian");
        assert!(parse_scale("ionian").is_none());
        assert!(parse_scale("").is_none());
    }

    #[test]
    fn parse_chord_symbols() {
        let c = parse_chord("Am7").unwrap();
        assert_eq!((c.root_pc, c.root, c.quality), (9, "A", "m7"));
        assert_eq!(c.intervals, &[0, 3, 7, 10]);

        let c = parse_chord("Bb").unwrap();
        assert_eq!((c.root_pc, c.root, c.quality), (10, "A#", ""));

        let c = parse_chord("F#dim").unwrap();
        assert_eq!((c.root_pc, c.root, c.quality), (6, "F#", "dim"));

        assert_eq!(parse_chord("Cm7b5").unwrap().quality, "m7b5");
        assert_eq!(parse_chord("Gadd9").unwrap().quality, "add9");
        assert_eq!(parse_chord("AMaj7").unwrap().quality, "maj7");
        for bad in ["", "H7", "Ablah", "7", "A#m7b9"] {
            assert!(parse_chord(bad).is_none(), "bad={bad}");
        }
    }

    #[test]
    fn diatonic_chords() {
        let major = &[0, 2, 4, 5, 7, 9, 11];
        let minor = &[0, 2, 3, 5, 7, 8, 10];
        // Degree 5 of C minor = G minor triad.
        let (off, iv, q) = diatonic_chord(minor, 5, false).unwrap();
        assert_eq!(
            (off, iv.as_slice(), q.as_deref()),
            (7, &[0, 3, 7][..], Some("m"))
        );
        // Degree 2 of C major with seventh = Dm7.
        let (off, iv, q) = diatonic_chord(major, 2, true).unwrap();
        assert_eq!(
            (off, iv.as_slice(), q.as_deref()),
            (2, &[0, 3, 7, 10][..], Some("m7"))
        );
        // Degree 7 of C major = B dim; with seventh = Bm7b5.
        assert_eq!(
            diatonic_chord(major, 7, false).unwrap().2.as_deref(),
            Some("dim")
        );
        assert_eq!(
            diatonic_chord(major, 7, true).unwrap().2.as_deref(),
            Some("m7b5")
        );
        // Harmonic minor degree 7 + seventh = dim7.
        let harm = &[0, 2, 3, 5, 7, 8, 11];
        assert_eq!(
            diatonic_chord(harm, 7, true).unwrap().2.as_deref(),
            Some("dim7")
        );
        // Pentatonic and out-of-range degrees are rejected.
        assert!(diatonic_chord(&[0, 2, 4, 7, 9], 1, false).is_none());
        assert!(diatonic_chord(major, 0, false).is_none());
        assert!(diatonic_chord(major, 8, false).is_none());
    }

    #[test]
    fn note_names() {
        assert_eq!(note_name(60), "C4");
        assert_eq!(note_name(0), "C-1");
        assert_eq!(note_name(61), "C#4");
        assert_eq!(note_name(57), "A3");
        assert_eq!(note_name(127), "G9");
    }
}
