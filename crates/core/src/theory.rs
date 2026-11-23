//! Pure music theory: note roots, scale interval tables, and chord
//! spelling.
//!
//! Everything here is a pure function over strings and MIDI note
//! numbers — no Loro, no [`crate::Core`]. `set_key`/`scale_notes`/
//! `chord_notes` use these tables to validate args and spell notes, and
//! materialize uses them to validate the `key` written into the doc by
//! untrusted peers.

/// Canonical sharp spellings by pitch class (`ROOT_NAMES[0]` = `"C"` …
/// `ROOT_NAMES[11]` = `"B"`). Flats are accepted on input; `set_key`
/// stores the enharmonic sharp (`Db` → `C#`) — but `scale_notes` and
/// `chord_notes` report names spelled in the key's accidentals via
/// [`RootSpelling`].
pub const ROOT_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

/// Flat spellings by pitch class (`FLAT_NAMES[1]` = `"Db"` …
/// `FLAT_NAMES[10]` = `"Bb"`) — the enharmonic partners of
/// [`ROOT_NAMES`], used when a key calls for flats.
pub const FLAT_NAMES: [&str; 12] = [
    "C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B",
];

/// Letter names in diatonic order — every note is spelled as one of
/// these plus an accidental.
const LETTER_NAMES: [&str; 7] = ["C", "D", "E", "F", "G", "A", "B"];

/// The pitch class of each natural letter (`LETTER_PCS[0]` = C = 0,
/// `LETTER_PCS[6]` = B = 11).
const LETTER_PCS: [u8; 7] = [0, 2, 4, 5, 7, 9, 11];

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

/// A note root spelled as a letter plus one accidental — `"Bb"` is
/// `letter` 6 (B) with `acc` −1, `"F#"` letter 3 with `acc` +1.
/// Scales and chords spell their tones by stepping letters from the
/// root's, so an Eb key names `Eb`/`Ab`/`Bb` rather than
/// `D#`/`G#`/`A#`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RootSpelling {
    /// Letter index 0–6 into `C D E F G A B`.
    pub letter: usize,
    /// Accidental in semitones: −1 flat, 0 natural, +1 sharp.
    pub acc: i8,
}

impl RootSpelling {
    /// The spelled name — `"Eb"`, `"F#"`, `"C"`.
    pub fn name(&self) -> String {
        let acc = match self.acc {
            -1 => "b",
            1 => "#",
            _ => "",
        };
        format!("{}{acc}", LETTER_NAMES[self.letter])
    }

    /// The pitch class this spelling names, 0–11.
    pub fn pc(&self) -> u8 {
        (i16::from(LETTER_PCS[self.letter]) + i16::from(self.acc)).rem_euclid(12) as u8
    }

    /// `true` when the root is written with a flat (`"Bb"`, `"Eb"`).
    pub fn is_flat(&self) -> bool {
        self.acc < 0
    }
}

/// The everyday enharmonic spellings of each pitch class, sharp name
/// first: `ENHARMONICS[6]` = F♯ then G♭; naturals have just one.
const ENHARMONICS: [&[RootSpelling]; 12] = [
    &[RootSpelling { letter: 0, acc: 0 }],
    &[
        RootSpelling { letter: 0, acc: 1 },
        RootSpelling { letter: 1, acc: -1 },
    ],
    &[RootSpelling { letter: 1, acc: 0 }],
    &[
        RootSpelling { letter: 1, acc: 1 },
        RootSpelling { letter: 2, acc: -1 },
    ],
    &[RootSpelling { letter: 2, acc: 0 }],
    &[RootSpelling { letter: 3, acc: 0 }],
    &[
        RootSpelling { letter: 3, acc: 1 },
        RootSpelling { letter: 4, acc: -1 },
    ],
    &[RootSpelling { letter: 4, acc: 0 }],
    &[
        RootSpelling { letter: 4, acc: 1 },
        RootSpelling { letter: 5, acc: -1 },
    ],
    &[RootSpelling { letter: 5, acc: 0 }],
    &[
        RootSpelling { letter: 5, acc: 1 },
        RootSpelling { letter: 6, acc: -1 },
    ],
    &[RootSpelling { letter: 6, acc: 0 }],
];

/// The everyday enharmonic spellings of `pc` — `[C#, Db]` for 1 —
/// sharp name first, one entry for naturals.
pub fn enharmonics(pc: u8) -> &'static [RootSpelling] {
    ENHARMONICS[usize::from(pc % 12)]
}

/// Parses a note root — a letter A–G with an optional `#` or `b`
/// accidental, case-insensitive (`"db"`, `"Db"`, `"DB"` all parse).
/// Returns `(pitch_class 0–11, canonical sharp spelling)`: flats map to
/// the enharmonic sharp (`Db` → `C#`, `Bb` → `A#`) and out-of-letter
/// sharps/flats fold (`E#` → `F`, `Cb` → `B`).
pub fn parse_root(s: &str) -> Option<(u8, &'static str)> {
    parse_root_spelling(s).map(|(pc, _)| (pc, ROOT_NAMES[usize::from(pc)]))
}

/// Like [`parse_root`] but keeps the spelling as written —
/// `"Db"` → letter D flat, `"E#"` → letter E sharp (the pitch class
/// still folds: `E#` is pc 5, `Cb` pc 11). The spelling is what
/// `scale_notes`/`chord_notes` step letters from when the root was
/// literally typed with a flat, and what `chord_notes` always steps
/// from for a chord symbol.
pub fn parse_root_spelling(s: &str) -> Option<(u8, RootSpelling)> {
    let s = s.trim();
    let mut chars = s.chars();
    let letter = chars.next()?.to_ascii_uppercase();
    let (base, letter) = match letter {
        'C' => (0u8, 0usize),
        'D' => (2, 1),
        'E' => (4, 2),
        'F' => (5, 3),
        'G' => (7, 4),
        'A' => (9, 5),
        'B' => (11, 6),
        _ => return None,
    };
    let (pc, acc) = match chars.as_str() {
        "" => (base, 0),
        "#" => (base + 1, 1),
        "b" | "B" => (base + 11, -1), // −1 semitone
        _ => return None,
    };
    Some((pc % 12, RootSpelling { letter, acc }))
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
    /// The root spelling exactly as written (`"Bb"` stays B flat,
    /// `"A#"` stays A sharp) — chord tones are letter-stepped from it.
    pub root_spelling: RootSpelling,
    /// Canonical quality suffix (`""` = major triad).
    pub quality: &'static str,
    /// Semitone intervals from the chord root.
    pub intervals: &'static [u8],
}

impl Chord {
    /// The canonical symbol — the root as spelled plus the quality
    /// (`"Bb"` stays `"Bb"`, `"F#DIM"` → `"F#dim"`).
    pub fn symbol(&self) -> String {
        format!("{}{}", self.root_spelling.name(), self.quality)
    }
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
    let (pc, root_spelling) = parse_root_spelling(&s[..end.min(s.len())])?;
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
        root_spelling,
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

/// [`note_name`] with the flat spellings of [`FLAT_NAMES`]:
/// 61 → `"Db4"`, 63 → `"Eb4"`.
pub fn note_name_flat(key: u8) -> String {
    let pc = usize::from(key % 12);
    let octave = i32::from(key) / 12 - 1;
    format!("{}{octave}", FLAT_NAMES[pc])
}

/// The accidental `letter` needs to reach pitch class `pc` — `None`
/// when that takes a double flat/sharp (callers then fall back to
/// the sharp name, so output never contains `bb`/`##`).
fn letter_accidental(letter: usize, pc: u8) -> Option<i8> {
    match (pc + 12 - LETTER_PCS[letter]) % 12 {
        0 => Some(0),
        1 => Some(1),
        11 => Some(-1),
        _ => None,
    }
}

/// Spell `pc` on the letter `steps` diatonic steps above `root`'s
/// (`steps` wraps mod 7): a third above Eb is a G-something, so
/// `pc` 6 gives `"Gb"`. Falls back to the canonical sharp name when
/// the pitch needs a double accidental.
fn spell_pc(root: RootSpelling, steps: usize, pc: u8) -> String {
    let letter = (root.letter + steps) % 7;
    match letter_accidental(letter, pc) {
        Some(0) => LETTER_NAMES[letter].to_string(),
        Some(1) => format!("{}#", LETTER_NAMES[letter]),
        Some(-1) => format!("{}b", LETTER_NAMES[letter]),
        _ => ROOT_NAMES[usize::from(pc)].to_string(),
    }
}

/// [`note_name`] spelled on a diatonic letter — `steps` is the
/// letter distance above `root` (scale degree − 1, or a chord
/// tone's [`chord_letter_step`]): `spell_key(Eb, 0, 63)` = `"Eb4"`,
/// `spell_key(C, 2, 63)` = `"Eb4"` too (a third above C is an
/// E-something). Falls back to the sharp name when a double
/// accidental would be needed.
pub fn spell_key(root: RootSpelling, steps: usize, key: u8) -> String {
    let octave = i32::from(key) / 12 - 1;
    format!("{}{octave}", spell_pc(root, steps, key % 12))
}

/// The spelling of `pc` forced onto the letter `steps` diatonic
/// steps above `root`'s — how a degree chord's root inherits the
/// key's accidental (degree 1 of an Eb key is `Eb`, not `D#`).
/// Falls back to the sharp-name spelling when the pitch needs a
/// double accidental.
pub fn spelling_on_step(root: RootSpelling, steps: usize, pc: u8) -> RootSpelling {
    let letter = (root.letter + steps) % 7;
    match letter_accidental(letter, pc) {
        Some(acc) => RootSpelling { letter, acc },
        None => enharmonics(pc)[0],
    }
}

/// Count the accidentals (`#`/`b` chars) in the letter-stepped
/// spelling of a 7-note `scale` from `root`.
fn scale_accidentals(root: RootSpelling, scale: &[u8]) -> usize {
    let pc = root.pc();
    scale
        .iter()
        .enumerate()
        .map(|(i, iv)| spell_pc(root, i, (pc + iv) % 12))
        .map(|name| name.matches(['#', 'b']).count())
        .sum()
}

/// The root spelling that gives the 7-note `scale` the fewest
/// accidentals across its letter-stepped degree names — both
/// enharmonic names of `root_pc` are tried (`D#`/`Eb`, `F#`/`Gb`;
/// naturals have only themselves) and ties go to the sharp name, so
/// pc 3 + major → `Eb` but pc 6 + major → `F#` (6 sharps vs
/// 6 flats).
pub fn choose_root_spelling(root_pc: u8, scale: &[u8]) -> RootSpelling {
    debug_assert_eq!(scale.len(), 7, "choose_root_spelling needs a 7-note scale");
    *enharmonics(root_pc)
        .iter()
        .min_by_key(|s| scale_accidentals(**s, scale))
        .expect("enharmonics is never empty")
}

/// `true` when spelling `scale` letter-stepped from `root` names at
/// least one tone with a flat — the accidental type
/// pentatonic/blues scales inherit from their 7-note parent.
pub fn scale_uses_flats(root: RootSpelling, scale: &[u8]) -> bool {
    let pc = root.pc();
    scale
        .iter()
        .enumerate()
        .any(|(i, iv)| spell_pc(root, i, (pc + iv) % 12).contains('b'))
}

/// The 7-note scale a non-heptatonic id borrows its root spelling
/// from — `major_pentatonic` → major, `minor_pentatonic`/`blues` →
/// minor. `None` for heptatonic ids (they spell themselves) and
/// `chromatic` (sharps unless the root was written flat).
pub fn parent_scale(scale_id: &str) -> Option<&'static [u8]> {
    let parent = match scale_id {
        "major_pentatonic" => "major",
        "minor_pentatonic" | "blues" => "minor",
        _ => return None,
    };
    SCALES
        .iter()
        .find(|(name, _)| *name == parent)
        .map(|(_, iv)| *iv)
}

/// The diatonic letter step a chord interval (semitones above the
/// chord root) is spelled on: `0` (root) → +0; `1`, `2` and `14`
/// (9ths, sus2) → +1; `3`, `4` (thirds) → +2; `5` (sus4/11) → +3;
/// `6`, `7`, `8` (b5, fifth, #5) → +4; `9` (the sixth) → +5 —
/// except in a `dim7` chord, where 9 semitones is the
/// doubly-flatted seventh → +6; `10`, `11` (sevenths) → +6.
/// Returns `None` for anything without a chord role — callers use
/// the plain sharp name.
pub fn chord_letter_step(iv: u8, dim7: bool) -> Option<usize> {
    Some(match iv {
        0 => 0,
        1 | 2 | 14 => 1,
        3 | 4 => 2,
        5 => 3,
        6..=8 => 4,
        9 if dim7 => 6,
        9 => 5,
        10 | 11 => 6,
        _ => return None,
    })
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
        assert_eq!((c.root_pc, c.quality), (9, "m7"));
        assert_eq!(c.root_spelling.name(), "A");
        assert_eq!(c.intervals, &[0, 3, 7, 10]);

        // The root stays spelled as written, and symbol() shows it.
        let c = parse_chord("Bb").unwrap();
        assert_eq!((c.root_pc, c.quality), (10, ""));
        assert_eq!(c.root_spelling.name(), "Bb");
        assert_eq!(c.symbol(), "Bb");

        let c = parse_chord("F#dim").unwrap();
        assert_eq!((c.root_pc, c.quality), (6, "dim"));
        assert_eq!(c.root_spelling.name(), "F#");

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
        assert_eq!(note_name_flat(61), "Db4");
        assert_eq!(note_name_flat(63), "Eb4");
        assert_eq!(note_name_flat(60), "C4");
    }

    #[test]
    fn parse_root_spelling_keeps_the_written_accidental() {
        assert_eq!(
            parse_root_spelling("Bb"),
            Some((10, RootSpelling { letter: 6, acc: -1 }))
        );
        assert_eq!(
            parse_root_spelling("a#"),
            Some((10, RootSpelling { letter: 5, acc: 1 }))
        );
        assert_eq!(
            parse_root_spelling("E"),
            Some((4, RootSpelling { letter: 2, acc: 0 }))
        );
        // Out-of-letter accidentals fold by pitch class but keep the
        // written spelling.
        let (pc, sp) = parse_root_spelling("Cb").unwrap();
        assert_eq!((pc, sp.name().as_str()), (11, "Cb"));
        assert!(parse_root_spelling("H").is_none());
    }

    #[test]
    fn spell_pc_steps_letters_and_falls_back() {
        let c = RootSpelling { letter: 0, acc: 0 };
        // Cm7: a third above C at pc 3 is E-something → "Eb"; the
        // seventh on B → "Bb".
        assert_eq!(spell_pc(c, 2, 3), "Eb");
        assert_eq!(spell_pc(c, 6, 10), "Bb");
        // Eb major: every degree letter-steps from E.
        let eb = RootSpelling { letter: 2, acc: -1 };
        let names: Vec<String> = [0u8, 2, 4, 5, 7, 9, 11]
            .iter()
            .enumerate()
            .map(|(i, iv)| spell_pc(eb, i, (eb.pc() + iv) % 12))
            .collect();
        assert_eq!(names, ["Eb", "F", "G", "Ab", "Bb", "C", "D"]);
        // Double accidentals fall back to the sharp name: E# major's
        // third is really G## → "A"; C dim7's bb7 is Bbb → "A".
        let e_sharp = RootSpelling { letter: 2, acc: 1 };
        assert_eq!(spell_pc(e_sharp, 2, 9), "A");
        assert_eq!(spell_pc(c, 6, 9), "A");
    }

    #[test]
    fn spell_key_adds_the_octave() {
        let c = RootSpelling { letter: 0, acc: 0 };
        assert_eq!(spell_key(c, 0, 60), "C4");
        assert_eq!(spell_key(c, 2, 63), "Eb4");
        assert_eq!(spell_key(c, 6, 70), "Bb4");
        // The ninth of C9 is a D-sounding letter an octave up.
        assert_eq!(spell_key(c, 1, 74), "D5");
    }

    #[test]
    fn choose_root_spelling_picks_fewest_accidentals() {
        let major = &[0u8, 2, 4, 5, 7, 9, 11];
        let minor = &[0u8, 2, 3, 5, 7, 8, 10];
        assert_eq!(choose_root_spelling(3, major).name(), "Eb");
        assert_eq!(choose_root_spelling(10, minor).name(), "Bb");
        assert_eq!(choose_root_spelling(1, major).name(), "Db");
        // Tie → the sharp name (6 sharps vs 6 flats).
        assert_eq!(choose_root_spelling(6, major).name(), "F#");
        // Naturals have a single spelling.
        assert_eq!(choose_root_spelling(0, minor).name(), "C");
        assert_eq!(choose_root_spelling(9, minor).name(), "A");
        assert!(!scale_uses_flats(choose_root_spelling(6, major), major));
        assert!(scale_uses_flats(choose_root_spelling(3, major), major));
    }

    #[test]
    fn parent_scales_for_non_heptatonic() {
        assert_eq!(parent_scale("major_pentatonic"), Some(SCALES[0].1));
        assert_eq!(parent_scale("minor_pentatonic"), Some(SCALES[1].1));
        assert_eq!(parent_scale("blues"), Some(SCALES[1].1));
        assert!(parent_scale("chromatic").is_none());
        assert!(parent_scale("major").is_none());
    }

    #[test]
    fn spelling_on_step_forces_the_letter() {
        let eb = RootSpelling { letter: 2, acc: -1 };
        // Degree 1 and 4 of Eb major.
        assert_eq!(spelling_on_step(eb, 0, 3).name(), "Eb");
        assert_eq!(spelling_on_step(eb, 3, 8).name(), "Ab");
        // Needs a double accidental on that letter → sharp name.
        assert_eq!(spelling_on_step(eb, 6, 9).name(), "A");
    }

    #[test]
    fn chord_letter_steps_cover_the_qualities() {
        assert_eq!(chord_letter_step(0, false), Some(0));
        assert_eq!(chord_letter_step(2, false), Some(1)); // sus2
        assert_eq!(chord_letter_step(3, false), Some(2)); // minor third
        assert_eq!(chord_letter_step(4, false), Some(2)); // major third
        assert_eq!(chord_letter_step(5, false), Some(3)); // sus4
        assert_eq!(chord_letter_step(6, false), Some(4)); // b5
        assert_eq!(chord_letter_step(8, false), Some(4)); // #5
        assert_eq!(chord_letter_step(9, false), Some(5)); // sixth
        assert_eq!(chord_letter_step(9, true), Some(6)); // dim7's bb7
        assert_eq!(chord_letter_step(10, false), Some(6));
        assert_eq!(chord_letter_step(11, false), Some(6));
        assert_eq!(chord_letter_step(14, false), Some(1)); // the 9th
        assert_eq!(chord_letter_step(12, false), None);
    }
}
