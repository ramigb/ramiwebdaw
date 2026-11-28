//! Dice moves (Rami, 2026-11-28): named variations you can hear:
//! Fill, Busier, Sparser, Groove, ... Each move is a pure, seeded
//! transform of the active pattern. super::enforce keeps every output
//! legal (inside the pattern, on kit pads / in key, no duplicate
//! key + start), so the dice invariants hold for moves too.

use super::{enforce, keys_of, same_notes, scale_keys, snap_key, DiceKind, DrumKind, DrumPad, Rng};
use crate::model::{Note, Pattern, PPQ, STEP_TICKS};

const BEAT: u64 = PPQ as u64;
const BAR: u64 = 4 * BEAT;
const STEP: u64 = STEP_TICKS;

/// One named Dice move. Which moves apply depends on the instrument:
/// DiceMove::DRUMS for kits, DiceMove::MELODIC for everything else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiceMove {
    /// Drums: the end of the loop becomes a snare/tom fill (crash on top
    /// at high strength).
    Fill,
    /// More notes: 16th hats and ghost snares (drums); approach notes and
    /// re-struck long notes (melodic).
    Busier,
    /// Fewer notes: ghosts and off-grid hits go first; kept melodic notes
    /// stretch to fill the gaps.
    Sparser,
    /// Feel: accents, a pushed note or two, and more swing.
    Groove,
    /// Drums: snare moves to beat 3 (or back to 2 and 4 if already half-time).
    Halftime,
    /// A fresh take from the same sounds: a new beat from a groove
    /// template (drums) or a new melody on the same rhythm (melodic).
    Remix,
    /// Melodic: the second half answers the first, same rhythm, moved
    /// up or down the scale, landing on the root.
    Answer,
    /// Melodic: the line moves an octave (low strength) or pops every
    /// other note up an octave (high strength).
    Octave,
    /// Melodic: same notes in order, a new rhythm.
    Rhythm,
    /// Melodic: chords (or each note's triad) become 16th arpeggios.
    Arp,
}

impl DiceMove {
    /// Moves a drum kit offers, in UI order.
    pub const DRUMS: &'static [DiceMove] = &[
        DiceMove::Fill,
        DiceMove::Busier,
        DiceMove::Sparser,
        DiceMove::Groove,
        DiceMove::Halftime,
        DiceMove::Remix,
    ];
    /// Moves a pitched instrument offers, in UI order.
    pub const MELODIC: &'static [DiceMove] = &[
        DiceMove::Answer,
        DiceMove::Busier,
        DiceMove::Sparser,
        DiceMove::Groove,
        DiceMove::Octave,
        DiceMove::Rhythm,
        DiceMove::Arp,
        DiceMove::Remix,
    ];

    /// The moves this instrument kind offers.
    pub fn for_kind(kind: &DiceKind) -> &'static [DiceMove] {
        match kind {
            DiceKind::Drums { .. } => Self::DRUMS,
            DiceKind::Melodic { .. } => Self::MELODIC,
        }
    }

    /// Parses a wire name ("fill", "busier", ...).
    pub fn parse(s: &str) -> Option<DiceMove> {
        [
            DiceMove::Fill,
            DiceMove::Busier,
            DiceMove::Sparser,
            DiceMove::Groove,
            DiceMove::Halftime,
            DiceMove::Remix,
            DiceMove::Answer,
            DiceMove::Octave,
            DiceMove::Rhythm,
            DiceMove::Arp,
        ]
        .into_iter()
        .find(|m| m.as_str() == s)
    }

    /// The wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            DiceMove::Fill => "fill",
            DiceMove::Busier => "busier",
            DiceMove::Sparser => "sparser",
            DiceMove::Groove => "groove",
            DiceMove::Halftime => "halftime",
            DiceMove::Remix => "remix",
            DiceMove::Answer => "answer",
            DiceMove::Octave => "octave",
            DiceMove::Rhythm => "rhythm",
            DiceMove::Arp => "arp",
        }
    }

    /// The display name the new alternative carries.
    pub fn label(self) -> &'static str {
        match self {
            DiceMove::Fill => "Fill",
            DiceMove::Busier => "Busier",
            DiceMove::Sparser => "Sparser",
            DiceMove::Groove => "Groove",
            DiceMove::Halftime => "Half-time",
            DiceMove::Remix => "Remix",
            DiceMove::Answer => "Answer",
            DiceMove::Octave => "Octave",
            DiceMove::Rhythm => "New rhythm",
            DiceMove::Arp => "Arp",
        }
    }
}

/// What a move produces.
#[derive(Debug, Clone)]
pub struct MoveOut {
    /// The new notes (dice invariants enforced).
    pub notes: Vec<Note>,
    /// The new swing (only Groove changes it).
    pub swing: f64,
}

/// Applies a move to the pattern. None when the move does not apply to
/// this instrument or has nothing to change in this pattern (e.g.
/// Sparser on one note): the caller then reports it or tries another.
pub fn apply_move(
    pattern: &Pattern,
    kind: &DiceKind,
    mv: DiceMove,
    strength: f64,
    seed: u64,
) -> Option<MoveOut> {
    if !DiceMove::for_kind(kind).contains(&mv) {
        return None;
    }
    let mut rng = Rng::new(seed ^ 0x5EED_D1CE ^ ((mv as u64) << 40));
    let len = pattern.length_ticks.max(1);
    let s = if strength.is_finite() {
        strength.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let mut notes = pattern.notes.clone();
    notes.sort_by_key(|n| (n.start, n.key));
    let old_swing = if pattern.swing.is_finite() {
        pattern.swing
    } else {
        0.0
    };
    let mut swing = old_swing;
    match kind {
        DiceKind::Drums { pads } => {
            if pads.is_empty() {
                return None;
            }
            match mv {
                DiceMove::Fill => drum_fill(&mut notes, pads, len, s, &mut rng),
                DiceMove::Busier => drum_busier(&mut notes, pads, len, s, &mut rng),
                DiceMove::Sparser => drum_sparser(&mut notes, pads, s),
                DiceMove::Groove => {
                    drum_groove(&mut notes, pads, len, s, &mut rng);
                    groove_ghosts(&mut notes, pads, s, &mut rng);
                    swing = more_swing(old_swing, s);
                }
                DiceMove::Halftime => drum_halftime(&mut notes, pads, len),
                DiceMove::Remix => drum_remix(&mut notes, pads, len, s, &mut rng),
                _ => return None,
            }
        }
        DiceKind::Melodic { root_pc, scale } => {
            let keys = scale_keys(*root_pc, scale);
            if keys.is_empty() || notes.is_empty() {
                return None;
            }
            match mv {
                DiceMove::Answer => mel_answer(&mut notes, &keys, *root_pc, len, s, &mut rng),
                DiceMove::Busier => mel_busier(&mut notes, &keys, len, s, &mut rng),
                DiceMove::Sparser => mel_sparser(&mut notes, len, s, &mut rng),
                DiceMove::Groove => {
                    mel_groove(&mut notes, s, &mut rng);
                    swing = more_swing(old_swing, s);
                }
                DiceMove::Octave => mel_octave(&mut notes, s),
                DiceMove::Rhythm => mel_rhythm(&mut notes, len, s, &mut rng),
                DiceMove::Arp => mel_arp(&mut notes, &keys, len, s, &mut rng),
                DiceMove::Remix => mel_remix(&mut notes, &keys, *root_pc, scale, s, &mut rng),
                _ => return None,
            }
        }
    }
    enforce(&mut notes, kind, len);
    let changed = !same_notes(&pattern.notes, &notes) || (swing - old_swing).abs() > 1e-9;
    (!notes.is_empty() && changed).then_some(MoveOut { notes, swing })
}

/// Groove's swing: clearly more than before (0.15-0.5 by strength).
fn more_swing(old: f64, s: f64) -> f64 {
    let target = 0.15 + 0.35 * s;
    if old + 0.05 < target {
        target
    } else {
        (old + 0.12).min(0.6)
    }
}

fn hit(key: u8, start: u64, len: u64, vel: f64) -> Note {
    Note {
        id: String::new(),
        key,
        start,
        len: len.max(1),
        vel: vel.clamp(0.05, 1.0),
        detune: 0.0,
    }
}

// ---- drums ----

fn pad_kind(pads: &[DrumPad], key: u8) -> DrumKind {
    pads.iter()
        .find(|p| p.key == key)
        .map_or(DrumKind::Other, |p| p.kind)
}

/// The key the pattern already uses for these kinds (first kind first),
/// else the kit's first pad of that kind.
fn voice(notes: &[Note], pads: &[DrumPad], kinds: &[DrumKind]) -> Option<u8> {
    for &k in kinds {
        if let Some(n) = notes.iter().find(|n| pad_kind(pads, n.key) == k) {
            return Some(n.key);
        }
        if let Some(&key) = keys_of(pads, k).first() {
            return Some(key);
        }
    }
    None
}

fn is_hat(k: DrumKind) -> bool {
    matches!(k, DrumKind::HatClosed | DrumKind::HatOpen)
}

fn drum_fill(notes: &mut Vec<Note>, pads: &[DrumPad], len: u64, s: f64, rng: &mut Rng) {
    let span = (if s >= 0.6 { 2 * BEAT } else { BEAT })
        .min(len / 2)
        .max(STEP.min(len));
    let start = len - span;
    let snare = voice(notes, pads, &[DrumKind::Snare, DrumKind::Clap]);
    let mut toms = keys_of(pads, DrumKind::Tom);
    toms.sort_unstable_by(|a, b| b.cmp(a)); // high tom first, floor tom last
    let mut seq: Vec<u8> = snare.into_iter().chain(toms).collect();
    if seq.is_empty() {
        seq = voice(
            notes,
            pads,
            &[DrumKind::Perc, DrumKind::Other, DrumKind::Kick],
        )
        .into_iter()
        .collect();
    }
    if seq.is_empty() {
        return;
    }
    // Clear the fill region; a kick on its first step stays as the anchor.
    notes.retain(|n| {
        n.start < start || (n.start == start && pad_kind(pads, n.key) == DrumKind::Kick)
    });
    let step = if s >= 0.3 { STEP } else { 2 * STEP };
    let count = (span / step).max(1);
    let gallop = rng.chance(0.4);
    for i in 0..count {
        // Gallop: drop the 2nd 16th of every beat ("1 . 3 4").
        if gallop && step == STEP && i % 4 == 1 && i + 1 < count {
            continue;
        }
        let frac = i as f64 / count as f64;
        let key = seq[((frac * seq.len() as f64) as usize).min(seq.len() - 1)];
        let vel = 0.5 + 0.45 * frac + (rng.f() - 0.5) * 0.06;
        notes.push(hit(key, start + i * step, step, vel));
    }
    // A crash on the downbeat lands right after the fill when it loops.
    if s >= 0.7 {
        if let Some(c) = voice(notes, pads, &[DrumKind::Cymbal]) {
            notes.retain(|n| !(n.start == 0 && n.key == c));
            notes.push(hit(c, 0, 2 * STEP, 0.9));
        }
    }
}

fn drum_busier(notes: &mut Vec<Note>, pads: &[DrumPad], len: u64, s: f64, rng: &mut Rng) {
    let mut add: Vec<Note> = Vec::new();
    let taken = |notes: &[Note], add: &[Note], key: u8, at: u64| {
        notes
            .iter()
            .chain(add)
            .any(|n| n.key == key && n.start == at)
    };
    // Hats: fill each gap in the hat line at the next finer grid.
    if let Some(hat) = voice(
        notes,
        pads,
        &[DrumKind::HatClosed, DrumKind::Cymbal, DrumKind::Perc],
    ) {
        let mut line: Vec<u64> = notes
            .iter()
            .filter(|n| n.key == hat || is_hat(pad_kind(pads, n.key)))
            .map(|n| n.start)
            .collect();
        line.sort_unstable();
        line.dedup();
        if line.is_empty() {
            for at in (0..len).step_by((BEAT / 2) as usize) {
                let vel = if at % BEAT == 0 { 0.7 } else { 0.5 };
                add.push(hit(hat, at, STEP, vel));
            }
        } else {
            for (i, &a) in line.iter().enumerate() {
                let b = line.get(i + 1).copied().unwrap_or(line[0] + len);
                if b - a >= 2 * STEP && rng.chance(0.45 + 0.55 * s) {
                    let mid = (a + (b - a) / 2) / STEP * STEP % len;
                    if !taken(notes, &add, hat, mid) {
                        add.push(hit(hat, mid, STEP, 0.38 + 0.1 * rng.f()));
                    }
                }
            }
        }
    }
    // Ghost snares around the backbeats.
    if let Some(sn) = voice(notes, pads, &[DrumKind::Snare, DrumKind::Clap]) {
        let backbeats: Vec<u64> = notes
            .iter()
            .filter(|n| n.key == sn && n.vel >= 0.5)
            .map(|n| n.start)
            .collect();
        for b in backbeats {
            for at in [b.checked_sub(STEP), Some(b + 3 * STEP)]
                .into_iter()
                .flatten()
            {
                if at < len && rng.chance(0.25 + 0.6 * s) && !taken(notes, &add, sn, at) {
                    add.push(hit(sn, at, STEP, 0.2 + 0.1 * rng.f()));
                }
            }
        }
    }
    // An extra syncopated kick per bar at medium+ strength.
    if s >= 0.4 {
        if let Some(k) = voice(notes, pads, &[DrumKind::Kick]) {
            let mut bar = 0;
            while bar < len {
                let options = [
                    bar + 3 * STEP,
                    bar + 7 * STEP,
                    bar + 10 * STEP,
                    bar + 14 * STEP,
                ];
                let free: Vec<u64> = options
                    .into_iter()
                    .filter(|&at| at < len && !taken(notes, &add, k, at))
                    .collect();
                if !free.is_empty() {
                    add.push(hit(k, free[rng.below(free.len())], STEP, 0.75));
                }
                bar += BAR;
            }
        }
    }
    notes.extend(add);
}

fn drum_sparser(notes: &mut Vec<Note>, pads: &[DrumPad], s: f64) {
    let before = notes.len();
    // Default strength already thins 8th hats to quarters: a breakdown
    // you can hear, not a polite trim.
    let hat_grid = if s >= 0.35 { BEAT } else { BEAT / 2 };
    notes.retain(|n| {
        let k = pad_kind(pads, n.key);
        if n.vel < 0.35 && n.start % BAR != 0 {
            return false; // ghosts go first
        }
        match k {
            DrumKind::HatClosed | DrumKind::HatOpen | DrumKind::Perc | DrumKind::Cymbal => {
                n.start % hat_grid == 0
            }
            DrumKind::Kick => s < 0.5 || n.start % BAR == 0,
            DrumKind::Tom => s < 0.5,
            _ => true,
        }
    });
    if notes.len() == before && notes.len() > 2 {
        // Nothing was off-grid: keep every other hit of the busiest voice.
        let mut by_key: std::collections::BTreeMap<u8, usize> = std::collections::BTreeMap::new();
        for n in notes.iter() {
            *by_key.entry(n.key).or_default() += 1;
        }
        if let Some((&key, &count)) = by_key.iter().max_by_key(|(_, c)| **c) {
            if count >= 2 {
                let mut i = 0;
                notes.retain(|n| {
                    if n.key != key {
                        return true;
                    }
                    i += 1;
                    i % 2 == 1
                });
            }
        }
    }
}

fn drum_groove(notes: &mut [Note], pads: &[DrumPad], len: u64, s: f64, rng: &mut Rng) {
    for n in notes.iter_mut() {
        let k = pad_kind(pads, n.key);
        if is_hat(k) || matches!(k, DrumKind::Cymbal | DrumKind::Perc) {
            let accent = if n.start % BEAT == 0 {
                0.92
            } else if n.start % (BEAT / 2) == 0 {
                0.5
            } else {
                0.35
            };
            n.vel = n.vel * (1.0 - s) * 0.5 + accent * (0.5 + s * 0.5) + (rng.f() - 0.5) * 0.08;
        }
    }
    // Push one off-downbeat kick a 16th early (syncopation).
    let kicks: Vec<usize> = (0..notes.len())
        .filter(|&i| {
            pad_kind(pads, notes[i].key) == DrumKind::Kick && !notes[i].start.is_multiple_of(BAR)
        })
        .collect();
    if !kicks.is_empty() {
        let i = kicks[rng.below(kicks.len())];
        notes[i].start = (notes[i].start + len - STEP) % len;
    }
}

/// Groove's ghost snares: a quiet hit on the last 16th before each backbeat.
fn groove_ghosts(notes: &mut Vec<Note>, pads: &[DrumPad], s: f64, rng: &mut Rng) {
    let Some(sn) = voice(notes, pads, &[DrumKind::Snare, DrumKind::Clap]) else {
        return;
    };
    let backbeats: Vec<u64> = notes
        .iter()
        .filter(|n| n.key == sn && n.vel >= 0.5 && n.start >= STEP)
        .map(|n| n.start - STEP)
        .collect();
    for at in backbeats {
        if rng.chance(0.5 + 0.5 * s) && !notes.iter().any(|n| n.key == sn && n.start == at) {
            notes.push(hit(sn, at, STEP, 0.22 + 0.08 * rng.f()));
        }
    }
}

fn drum_halftime(notes: &mut Vec<Note>, pads: &[DrumPad], len: u64) {
    let is_snare = |n: &Note| matches!(pad_kind(pads, n.key), DrumKind::Snare | DrumKind::Clap);
    let on = |n: &Note, beats: &[u64]| beats.iter().any(|b| n.start % BAR == b * BEAT);
    let backbeats: Vec<Note> = notes
        .iter()
        .filter(|n| is_snare(n) && on(n, &[1, 3]))
        .cloned()
        .collect();
    let threes: Vec<Note> = notes
        .iter()
        .filter(|n| is_snare(n) && on(n, &[2]))
        .cloned()
        .collect();
    let Some(sn) = backbeats.first().or(threes.first()).map(|n| n.key) else {
        return;
    };
    let vel = backbeats
        .iter()
        .chain(&threes)
        .map(|n| n.vel)
        .fold(0.0, f64::max)
        .max(0.8);
    let mut bar = 0;
    if !backbeats.is_empty() {
        // Half-time: snare on 3, the kick under it moves off.
        notes.retain(|n| !(is_snare(n) && on(n, &[1, 3])));
        notes.retain(|n| !(pad_kind(pads, n.key) == DrumKind::Kick && on(n, &[2])));
        while bar + 2 * BEAT < len {
            notes.push(hit(sn, bar + 2 * BEAT, STEP, vel));
            bar += BAR;
        }
    } else {
        // Already half-time: double it back to 2 and 4.
        notes.retain(|n| !(is_snare(n) && on(n, &[2])));
        while bar < len {
            for b in [1, 3] {
                if bar + b * BEAT < len {
                    notes.push(hit(sn, bar + b * BEAT, STEP, vel));
                }
            }
            bar += BAR;
        }
    }
}

/// Groove templates for Remix: (voice, 16th steps in a bar, velocity).
type Row = (DrumKind, &'static [u64], f64);
const TEMPLATES: &[&[Row]] = &[
    // Boom bap
    &[
        (DrumKind::Kick, &[0, 7, 10], 0.95),
        (DrumKind::Snare, &[4, 12], 0.95),
        (DrumKind::HatClosed, &[0, 2, 4, 6, 8, 10, 12, 14], 0.6),
    ],
    // Four on the floor
    &[
        (DrumKind::Kick, &[0, 4, 8, 12], 0.95),
        (DrumKind::Clap, &[4, 12], 0.9),
        (DrumKind::HatOpen, &[2, 6, 10, 14], 0.65),
        (
            DrumKind::HatClosed,
            &[0, 1, 3, 4, 5, 7, 8, 9, 11, 12, 13, 15],
            0.4,
        ),
    ],
    // Trap (half-time snare, rolling hats)
    &[
        (DrumKind::Kick, &[0, 6, 11], 0.95),
        (DrumKind::Snare, &[8], 0.95),
        (
            DrumKind::HatClosed,
            &[0, 2, 4, 6, 7, 8, 10, 12, 13, 14, 15],
            0.55,
        ),
    ],
    // Breakbeat
    &[
        (DrumKind::Kick, &[0, 2, 10], 0.95),
        (DrumKind::Snare, &[4, 12], 0.95),
        (DrumKind::Snare, &[7, 15], 0.3),
        (DrumKind::HatClosed, &[0, 2, 4, 6, 8, 10, 12, 14], 0.55),
    ],
    // Dembow
    &[
        (DrumKind::Kick, &[0, 4, 8, 12], 0.95),
        (DrumKind::Snare, &[3, 6, 11, 14], 0.85),
        (DrumKind::HatClosed, &[0, 2, 4, 6, 8, 10, 12, 14], 0.5),
    ],
];

fn drum_remix(notes: &mut Vec<Note>, pads: &[DrumPad], len: u64, s: f64, rng: &mut Rng) {
    let fallback = |k: DrumKind| -> &'static [DrumKind] {
        match k {
            DrumKind::Kick => &[DrumKind::Kick, DrumKind::Tom],
            DrumKind::Snare => &[DrumKind::Snare, DrumKind::Clap, DrumKind::Perc],
            DrumKind::Clap => &[DrumKind::Clap, DrumKind::Snare, DrumKind::Perc],
            DrumKind::HatOpen => &[DrumKind::HatOpen, DrumKind::Cymbal],
            _ => &[DrumKind::HatClosed, DrumKind::Perc, DrumKind::Cymbal],
        }
    };
    let first = rng.below(TEMPLATES.len());
    // Try templates in seeded order until one differs from the input.
    for t in 0..TEMPLATES.len() {
        let template = TEMPLATES[(first + t) % TEMPLATES.len()];
        let rows: Vec<(u8, &[u64], f64)> = template
            .iter()
            .filter_map(|&(k, steps, vel)| {
                voice(notes, pads, fallback(k)).map(|key| (key, steps, vel))
            })
            .collect();
        if rows.is_empty() {
            return;
        }
        let mut out = Vec::new();
        let mut bar = 0;
        while bar < len {
            for &(key, steps, vel) in &rows {
                for &st in steps {
                    let at = bar + st * STEP;
                    if at < len {
                        let accent = if st % 4 == 0 { 0.05 } else { 0.0 };
                        out.push(hit(key, at, STEP, vel + accent + (rng.f() - 0.5) * 0.08));
                    }
                }
            }
            bar += BAR;
        }
        let mut starts: Vec<(u64, u8)> = out.iter().map(|n| (n.start, n.key)).collect();
        starts.sort_unstable();
        let mut old: Vec<(u64, u8)> = notes.iter().map(|n| (n.start, n.key)).collect();
        old.sort_unstable();
        if starts != old || t + 1 == TEMPLATES.len() {
            *notes = out;
            break;
        }
    }
    // Wild remixes end on a short fill.
    if s >= 0.6 && len >= 2 * BEAT {
        drum_fill(notes, pads, len, 0.4, rng);
    }
}

// ---- melodic ----

/// Index of the key (snapped into the scale) in keys.
fn degree(keys: &[u8], key: u8) -> usize {
    let k = snap_key(keys, key);
    keys.partition_point(|&x| x < k).min(keys.len() - 1)
}

/// The key moved d scale degrees.
fn by_degrees(keys: &[u8], key: u8, d: i64) -> u8 {
    let i = degree(keys, key) as i64 + d;
    keys[i.clamp(0, keys.len() as i64 - 1) as usize]
}

/// Onset groups: notes sharing a start, in time order (input sorted).
fn groups(notes: &[Note]) -> Vec<Vec<Note>> {
    let mut out: Vec<Vec<Note>> = Vec::new();
    for n in notes {
        match out.last_mut() {
            Some(g) if g[0].start == n.start => g.push(n.clone()),
            _ => out.push(vec![n.clone()]),
        }
    }
    out
}

/// Each note ends where the next onset starts (or the pattern ends).
fn legato(notes: &mut [Note], len: u64) {
    let mut starts: Vec<u64> = notes.iter().map(|n| n.start).collect();
    starts.sort_unstable();
    starts.dedup();
    for n in notes.iter_mut() {
        let next = starts.iter().copied().find(|&s| s > n.start).unwrap_or(len);
        n.len = (next - n.start).max(1);
    }
}

fn nearest_pc(keys: &[u8], key: u8, pc: u8) -> u8 {
    keys.iter()
        .copied()
        .filter(|k| k % 12 == pc % 12)
        .min_by_key(|k| k.abs_diff(key))
        .unwrap_or(key)
}

fn mel_answer(notes: &mut Vec<Note>, keys: &[u8], root_pc: u8, len: u64, s: f64, rng: &mut Rng) {
    let half = len / 2 / STEP * STEP;
    if half < STEP {
        return;
    }
    let call: Vec<Note> = notes.iter().filter(|n| n.start < half).cloned().collect();
    if call.is_empty() {
        return;
    }
    let shifts: &[i64] = if s < 0.35 {
        &[1, -1]
    } else {
        &[2, -2, 3, -3, 4]
    };
    let shift = shifts[rng.below(shifts.len())];
    notes.retain(|n| n.start < half);
    let mut answer: Vec<Note> = call
        .iter()
        .map(|n| {
            let start = n.start + half;
            hit(
                by_degrees(keys, n.key, shift),
                start,
                n.len.min(len - start),
                n.vel * 0.95,
            )
        })
        .collect();
    // Resolve: the last answer note lands on the root.
    if let Some(last_start) = answer.iter().map(|n| n.start).max() {
        for n in answer.iter_mut().filter(|n| n.start == last_start) {
            n.key = nearest_pc(keys, n.key, root_pc);
        }
    }
    notes.extend(answer);
}

fn mel_busier(notes: &mut Vec<Note>, keys: &[u8], len: u64, s: f64, rng: &mut Rng) {
    let gs = groups(notes);
    let mut add = Vec::new();
    for (i, g) in gs.iter().enumerate() {
        let a = g.iter().max_by_key(|n| n.key).expect("group is non-empty");
        let (b_start, b_key) = match gs.get(i + 1) {
            Some(next) => (
                next[0].start,
                next.iter().map(|n| n.key).max().unwrap_or(a.key),
            ),
            None => (len, gs[0].iter().map(|n| n.key).max().unwrap_or(a.key)),
        };
        if b_start - a.start >= 2 * STEP && rng.chance(0.45 + 0.55 * s) {
            // Approach the next note from a scale step away.
            let dir = if b_key >= a.key { -1 } else { 1 };
            add.push(hit(
                by_degrees(keys, b_key, dir),
                b_start - STEP,
                STEP,
                a.vel * 0.8,
            ));
        }
        // Long notes re-strike in 8ths at high strength.
        if s >= 0.6 && a.len >= 4 * STEP {
            let mut at = a.start + 2 * STEP;
            while at + STEP <= (a.start + a.len).min(b_start.saturating_sub(STEP)) {
                add.push(hit(a.key, at, STEP, a.vel * 0.75));
                at += 2 * STEP;
            }
        }
    }
    notes.extend(add);
    notes.sort_by_key(|n| (n.start, n.key));
    // Long notes stop where the new notes start.
    let starts: Vec<u64> = notes.iter().map(|n| n.start).collect();
    for n in notes.iter_mut() {
        if let Some(&next) = starts.iter().find(|&&st| st > n.start) {
            n.len = n.len.min(next - n.start);
        }
    }
}

fn mel_sparser(notes: &mut Vec<Note>, len: u64, s: f64, rng: &mut Rng) {
    let gs = groups(notes);
    if gs.len() < 2 {
        return;
    }
    let first = gs[0][0].start;
    let weak = |st: u64, grid: u64| !st.is_multiple_of(grid);
    let mut drop: Vec<u64> = Vec::new();
    for g in &gs[1..] {
        let st = g[0].start;
        let short = g.iter().all(|n| n.len <= 2 * STEP);
        if (weak(st, 2 * STEP) || (s >= 0.5 && weak(st, BEAT) && short))
            && rng.chance(0.5 + 0.5 * s)
        {
            drop.push(st);
        }
    }
    if drop.is_empty() {
        // Nothing off the grid: drop every other onset after the first.
        drop = gs[1..].iter().step_by(2).map(|g| g[0].start).collect();
    }
    notes.retain(|n| n.start == first || !drop.contains(&n.start));
    legato(notes, len);
}

fn mel_groove(notes: &mut [Note], s: f64, rng: &mut Rng) {
    for n in notes.iter_mut() {
        if n.start % BEAT == 0 {
            // Push on-beat notes a 16th early (anticipation).
            if n.start >= BEAT && rng.chance(0.35 + 0.5 * s) {
                n.start -= STEP;
                n.len += STEP;
            }
        } else if n.len > STEP {
            // Off-beat notes go short and bouncy.
            n.len = STEP;
        }
        let accent = if n.start % BEAT == 0 { 0.92 } else { 0.66 };
        n.vel = n.vel * (1.0 - 0.5 * s) + accent * 0.5 * s + (rng.f() - 0.5) * 0.06;
    }
}

fn mel_octave(notes: &mut [Note], s: f64) {
    let avg = notes.iter().map(|n| f64::from(n.key)).sum::<f64>() / notes.len().max(1) as f64;
    let up = avg < 64.0;
    let shift = |k: u8| -> u8 {
        if up && k <= 115 {
            k + 12
        } else if !up && k >= 12 {
            k - 12
        } else {
            k
        }
    };
    if s < 0.5 {
        for n in notes.iter_mut() {
            n.key = shift(n.key);
        }
    } else {
        // Octave pops: every other onset jumps.
        let mut starts: Vec<u64> = notes.iter().map(|n| n.start).collect();
        starts.sort_unstable();
        starts.dedup();
        for n in notes.iter_mut() {
            let i = starts.partition_point(|&st| st < n.start);
            if i % 2 == 1 {
                n.key = shift(n.key);
            }
        }
    }
}

const RHYTHMS: &[&[u64]] = &[
    &[0, 3, 6, 8, 10, 12, 14],
    &[0, 2, 3, 6, 8, 11, 12, 14],
    &[0, 4, 6, 8, 12, 14],
    &[0, 3, 6, 9, 12, 14],
    &[0, 2, 4, 7, 8, 10, 12, 15],
    &[0, 6, 8, 14],
    &[0, 3, 4, 7, 8, 11, 12, 15],
];

fn mel_rhythm(notes: &mut Vec<Note>, len: u64, s: f64, rng: &mut Rng) {
    let gs = groups(notes);
    let first = rng.below(RHYTHMS.len());
    let mut out = Vec::new();
    for attempt in 0..RHYTHMS.len() {
        out.clear();
        let rhythm = RHYTHMS[(first + attempt) % RHYTHMS.len()];
        let mut onsets: Vec<u64> = Vec::new();
        let mut bar = 0;
        while bar < len {
            onsets.extend(
                rhythm
                    .iter()
                    .map(|st| bar + st * STEP)
                    .filter(|&at| at < len),
            );
            bar += BAR;
        }
        for (j, &at) in onsets.iter().enumerate() {
            let accent = if at % BEAT == 0 { 0.06 } else { -0.04 };
            for n in &gs[j % gs.len()] {
                out.push(hit(n.key, at, STEP, n.vel + accent * s));
            }
        }
        legato(&mut out, len);
        out.sort_by_key(|n| (n.start, n.key));
        if !same_notes(notes, &out) {
            break;
        }
    }
    *notes = out;
}

fn mel_arp(notes: &mut Vec<Note>, keys: &[u8], len: u64, s: f64, rng: &mut Rng) {
    let gs = groups(notes);
    let shape = rng.below(3); // 0 up, 1 down, 2 up-down
    let mut out = Vec::new();
    for (i, g) in gs.iter().enumerate() {
        let start = g[0].start;
        let next = gs.get(i + 1).map_or(len, |n| n[0].start);
        let mut chord: Vec<u8> = g.iter().map(|n| n.key).collect();
        chord.sort_unstable();
        chord.dedup();
        if chord.len() == 1 {
            let k = chord[0];
            chord = vec![k, by_degrees(keys, k, 2), by_degrees(keys, k, 4)];
            chord.dedup();
        }
        if s >= 0.6 && chord[0] <= 115 {
            chord.push(chord[0] + 12);
        }
        let seq: Vec<u8> = match shape {
            0 => chord.clone(),
            1 => chord.iter().rev().copied().collect(),
            _ => chord
                .iter()
                .copied()
                .chain(
                    chord
                        .iter()
                        .rev()
                        .skip(1)
                        .take(chord.len().saturating_sub(2))
                        .copied(),
                )
                .collect(),
        };
        let span = (next - start).max(STEP);
        let vel = g.iter().map(|n| n.vel).fold(0.0, f64::max);
        let mut at = start;
        let mut j = 0;
        while at < start + span && at < len {
            let v = if j == 0 { vel } else { vel * 0.82 };
            out.push(hit(seq[j % seq.len()], at, STEP, v));
            at += STEP;
            j += 1;
        }
    }
    *notes = out;
}

fn mel_remix(notes: &mut [Note], keys: &[u8], root_pc: u8, scale: &[u8], s: f64, rng: &mut Rng) {
    let gs = groups(notes);
    let tops: Vec<u8> = gs
        .iter()
        .map(|g| g.iter().map(|n| n.key).max().unwrap_or(60))
        .collect();
    let mut sorted = tops.clone();
    sorted.sort_unstable();
    let center = degree(keys, sorted[sorted.len() / 2]) as i64;
    // Chord tones of the key: scale degrees 1, 3, 5.
    let chord_pcs: Vec<u8> = [0usize, 2, 4]
        .iter()
        .filter_map(|&d| scale.get(d % scale.len().max(1)))
        .map(|iv| (root_pc + iv) % 12)
        .collect();
    let leaps: &[i64] = if s >= 0.6 {
        &[-3, -2, -1, 1, 2, 3, 4, -4]
    } else {
        &[-2, -1, -1, 1, 1, 2]
    };
    let mut cur = center + [-2i64, 0, 2][rng.below(3)];
    // Low strength keeps the first half and rewrites the rest.
    let from = if s < 0.35 { gs.len() / 2 } else { 0 };
    for (i, g) in gs.iter().enumerate() {
        if i < from {
            continue;
        }
        cur += leaps[rng.below(leaps.len())];
        if (cur - center).abs() > 7 {
            cur = center + (cur - center).signum() * 5;
        }
        let mut target = keys[cur.clamp(0, keys.len() as i64 - 1) as usize];
        let last = i + 1 == gs.len();
        if last || (g[0].start % BEAT == 0 && rng.chance(0.6)) {
            let root = [root_pc % 12];
            let pcs: &[u8] = if last { &root } else { &chord_pcs };
            if let Some(k) = keys
                .iter()
                .copied()
                .filter(|k| pcs.contains(&(k % 12)))
                .min_by_key(|k| k.abs_diff(target))
            {
                target = k;
                cur = degree(keys, k) as i64;
            }
        }
        let d = degree(keys, target) as i64 - degree(keys, tops[i]) as i64;
        let start = g[0].start;
        for n in notes.iter_mut().filter(|n| n.start == start) {
            n.key = by_degrees(keys, n.key, d);
        }
    }
}
