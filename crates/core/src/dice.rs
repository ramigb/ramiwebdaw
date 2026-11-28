//! Dice: the seeded mutator pipeline behind the `dice` command
//! (docs/product.md:175, docs/architecture.md:126).
//!
//! Pure functions — no Loro, no [`crate::Core`]: given the same pattern,
//! instrument kind, strength and seed, [`mutate`] produces identical
//! notes on every peer, so a rolled alternative is reproducible by its
//! seed alone. The only randomness is a local SplitMix64 — no time, no
//! dependency, and no `HashMap` iteration order in the output path.

use std::collections::{BTreeMap, HashSet};

mod moves;
pub use moves::{apply_move, DiceMove, MoveOut};

use crate::model::{
    swing_warp, Clip, Instrument, Note, Pattern, Project, SamplerMode, TrackKind, TrackRole, PPQ,
    STEP_TICKS,
};

/// Which mutator family `dice` runs, resolved from the slot's track
/// instrument: a kit sampler gets the drum mutators, everything else
/// (synth, melodic sampler) gets the melodic ones in the project key.
#[derive(Debug, Clone)]
pub enum DiceKind {
    /// A drum kit: only these pads may be hit, classified with
    /// `sample_kind` on their sample names.
    Drums {
        /// The kit's pads.
        pads: Vec<DrumPad>,
    },
    /// A pitched instrument: every output note stays in this key.
    Melodic {
        /// Key root pitch class, 0–11.
        root_pc: u8,
        /// Semitone intervals from the root, ascending (the second
        /// tuple member of a [`crate::theory::SCALES`] row).
        scale: Vec<u8>,
    },
}

/// One kit pad the drum mutators may write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DrumPad {
    /// MIDI key that triggers the pad.
    pub key: u8,
    /// What the pad sounds like.
    pub kind: DrumKind,
}

/// Drum voice classification — `sample_kind`'s groups with the hats
/// split open/closed so hat swaps can pair them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrumKind {
    /// Kick drum.
    Kick,
    /// Snare drum.
    Snare,
    /// Clap.
    Clap,
    /// Closed hi-hat.
    HatClosed,
    /// Open hi-hat.
    HatOpen,
    /// Crash / ride / other cymbals.
    Cymbal,
    /// Tom.
    Tom,
    /// Rim / shaker / other percussion.
    Perc,
    /// Anything unrecognized.
    Other,
}

/// Which mutators may run — `dice`'s `focus` arg.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    /// Timing/position/length changes only.
    Rhythm,
    /// Note/pad changes only.
    Pitch,
    /// Dynamics only.
    Velocity,
    /// Everything (default).
    All,
}

impl Focus {
    /// The wire values `dice`'s `focus` accepts, for error messages.
    pub const NAMES: &'static [&'static str] = &["rhythm", "pitch", "velocity", "all"];

    /// Parses a `focus` wire value; `None` for anything else.
    pub fn parse(s: &str) -> Option<Focus> {
        match s {
            "rhythm" => Some(Focus::Rhythm),
            "pitch" => Some(Focus::Pitch),
            "velocity" => Some(Focus::Velocity),
            "all" => Some(Focus::All),
            _ => None,
        }
    }

    /// The wire value (`"rhythm"` … `"all"`), stored in the dice origin.
    pub fn as_str(self) -> &'static str {
        match self {
            Focus::Rhythm => "rhythm",
            Focus::Pitch => "pitch",
            Focus::Velocity => "velocity",
            Focus::All => "all",
        }
    }

    /// Whether mutators in `group` may run under this focus.
    fn allows(self, group: Group) -> bool {
        match self {
            Focus::All => true,
            Focus::Rhythm => group == Group::Rhythm,
            Focus::Pitch => group == Group::Pitch,
            Focus::Velocity => group == Group::Velocity,
        }
    }
}

/// The mutator group `focus` filters on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    Rhythm,
    Pitch,
    Velocity,
}

/// The drum mutators.
#[derive(Debug, Clone, Copy)]
enum DrumMut {
    Ghosts,
    KickShift,
    Fill,
    HatSwap,
    OpenHat,
    Humanize,
}

/// The melodic mutators.
#[derive(Debug, Clone, Copy)]
enum MelMut {
    Shift,
    Length,
    Octave,
    Neighbour,
    Humanize,
}

/// The pull the active taste profile applies to a dice roll
/// (docs/product.md §6.17): the profile's mean swing (0–1) and the
/// slot's track-role mean velocity (0–1). A `None` field means "no
/// data — that axis is not pulled". Built in `core.rs` from the
/// profile's `TasteStats`; treated as untrusted (non-finite or
/// out-of-range values are sanitized on use, never panic).
#[derive(Debug, Clone, Copy, Default)]
pub struct TastePull {
    /// Profile mean swing (0–1).
    pub swing: Option<f64>,
    /// Profile mean velocity for the slot's track role (0–1).
    pub vel: Option<f64>,
}

/// What a dice roll produces: the new pattern's notes, its new swing,
/// and whether a taste pull shaped the result.
#[derive(Debug, Clone)]
pub struct DiceOut {
    /// The rolled notes (same invariants as [`mutate`]).
    pub notes: Vec<Note>,
    /// The rolled swing — `pattern.swing` unless the swing mutator ran.
    pub swing: f64,
    /// `true` only when a [`TastePull`] value was actually applied.
    pub taste_used: bool,
}

/// Runs the seeded mutator pipeline and returns the new pattern's
/// notes. Deterministic: identical inputs → identical output.
///
/// `strength` 0–1 scales both how many mutators run (`ceil(strength ×
/// mutators)`, at least 1 when strength > 0) and how many notes each
/// touches (≈ `strength × note count`, at least 1). The output
/// invariants are enforced at the end, not hoped for: every note sits
/// inside `pattern.length_ticks` (`start < len`, `start + len ≤ len`,
/// `len` ≥ 1), `vel` is in 0–1, keys stay legal (a kit pad for drums,
/// in-scale for melodic), no two notes share `key` + `start`, and every
/// note gets a fresh unique id. Strength > 0 on a non-empty pattern
/// guarantees at least one change.
///
/// This is [`mutate_full`] with no taste pull, returning only the
/// notes — `fill_from_curve` and the tests call it.
pub fn mutate(
    pattern: &Pattern,
    kind: &DiceKind,
    strength: f64,
    seed: u64,
    focus: Focus,
) -> Vec<Note> {
    mutate_full(pattern, kind, strength, seed, focus, TastePull::default()).notes
}

/// [`mutate`] plus the swing mutator and an optional [`TastePull`] —
/// the full roll the `dice` command writes.
///
/// When `focus` is rhythm or all, `strength` > 0 and the pattern has
/// notes, a new swing is drawn off the SAME seeded stream, after every
/// note-affecting draw, so `notes` is bit-identical to [`mutate`] on
/// the same inputs: `clamp(old + strength × uniform(−0.35, 0.35), 0,
/// 0.75)`. Pitch/velocity focus leaves `pattern.swing` untouched.
///
/// With `pull.swing` set, the drawn swing is lerped 60% toward the
/// profile mean. With `pull.vel` set and `focus` velocity or all,
/// every note's `vel` is lerped 50% toward the profile's role mean
/// after the mutators, before [`enforce`]'s 0–1 clamp; the strength >
/// 0 `guarantee_change` floor still runs last. [`DiceOut::taste_used`]
/// reports whether either pull applied.
pub fn mutate_full(
    pattern: &Pattern,
    kind: &DiceKind,
    strength: f64,
    seed: u64,
    focus: Focus,
    pull: TastePull,
) -> DiceOut {
    let mut rng = Rng::new(seed);
    let len = pattern.length_ticks.max(1);
    let strength = if strength.is_finite() {
        strength.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let mut swing = if pattern.swing.is_finite() {
        pattern.swing
    } else {
        0.0
    };
    let mut taste_used = false;
    // A fixed working order makes every downstream pick deterministic.
    let mut notes = pattern.notes.clone();
    notes.sort_by_key(|n| (n.start, n.key));
    if strength > 0.0 && !notes.is_empty() {
        match kind {
            DiceKind::Drums { pads } => {
                run_drum_mutators(&mut notes, pads, len, strength, focus, &mut rng);
            }
            DiceKind::Melodic { root_pc, scale } => {
                run_melodic_mutators(&mut notes, *root_pc, scale, len, strength, focus, &mut rng);
            }
        }
        // Taste pull on velocity — after the mutators, before
        // `enforce`'s clamp, exactly where the pipeline orders it.
        if focus.allows(Group::Velocity) {
            if let Some(target) = pull.vel.filter(|v| v.is_finite()) {
                let target = target.clamp(0.0, 1.0);
                for n in &mut notes {
                    n.vel += (target - n.vel) * 0.5;
                }
                taste_used = true;
            }
        }
    }
    enforce(&mut notes, kind, len);
    // The strength > 0 floor: however the mutators landed, the output
    // must visibly differ from the source.
    if strength > 0.0 && !notes.is_empty() && same_notes(&pattern.notes, &notes) {
        guarantee_change(&mut notes, &mut rng);
    }
    // The swing mutator draws last — nothing downstream of it consumes
    // the stream, so the notes above are identical to a plain `mutate`
    // on the same inputs. The taste pull then leans 60% toward the
    // profile's mean swing.
    if strength > 0.0 && !notes.is_empty() && focus.allows(Group::Rhythm) {
        let drawn = (swing + strength * (rng.f() - 0.5) * 0.7).clamp(0.0, 0.75);
        swing = match pull.swing.filter(|s| s.is_finite()) {
            Some(mean) => {
                taste_used = true;
                (drawn + (mean - drawn) * 0.6).clamp(0.0, 0.75)
            }
            None => drawn,
        };
    }
    DiceOut {
        notes,
        swing,
        taste_used,
    }
}

/// Vary the phrase played by one placement, retaining its swing and opening hook.
pub(crate) fn vary_clip(
    pattern: &Pattern,
    kind: &DiceKind,
    strength: f64,
    seed: u64,
    pull: TastePull,
    project: &Project,
    clip: &Clip,
) -> DiceOut {
    let mut out = DiceOut {
        notes: pattern.notes.clone(),
        swing: pattern.swing,
        taste_used: false,
    };
    let Clip::PatternClip {
        slot,
        start,
        len,
        offset,
        ..
    } = clip
    else {
        return out;
    };
    if strength == 0.0 {
        return out;
    }

    let loop_len = pattern.length_ticks;
    // One answer per pattern. The first audible pass sets its context on a looping clip.
    let end = offset + (*len).min(loop_len);
    let tail = end.saturating_sub(u64::from(PPQ)).max(*offset);
    let step = STEP_TICKS / 2;
    let positions = (tail.div_ceil(step) * step..end).step_by(step as usize);
    let audible = |at: u64, duration: u64| {
        let warp = |t| swing_warp(t, pattern.swing * 80.0);
        let warped = warp(at);
        let pass = if warped < *offset as f64 {
            loop_len as f64
        } else {
            0.0
        };
        let on = warped + pass;
        // The caller supplies a duration in pattern ticks.
        let off = warp(at.saturating_add(duration)) + pass;
        (at < loop_len && on < end as f64).then(|| {
            let base = *start as f64 - *offset as f64;
            (base + on, base + off.min(end as f64))
        })
    };
    let mut rng = Rng::new(seed);
    let first_new = out.notes.len();
    let mut changed = first_new..first_new;
    match kind {
        DiceKind::Drums { pads } => {
            let preferred = |p: &DrumPad| {
                matches!(
                    p.kind,
                    DrumKind::Snare | DrumKind::Tom | DrumKind::Perc | DrumKind::Clap
                )
            };
            let mut pads: Vec<_> = pads.iter().collect();
            pads.sort_by_key(|p| (!preferred(p), p.key));
            let hits = budget(strength, 3);
            let mut fills = Vec::new();
            for at in positions {
                for pad in pads.iter().take(4) {
                    let fill: Vec<_> = (0..hits)
                        .map(|i| at + i as u64 * step)
                        .take_while(|&pos| pos < end)
                        .map(|pos| pos % loop_len)
                        .take_while(|&pos| {
                            audible(pos, step).is_some()
                                && !pattern
                                    .notes
                                    .iter()
                                    .any(|n| n.start.abs_diff(pos) < step && n.key == pad.key)
                        })
                        .map(|pos| Note {
                            id: String::new(),
                            key: pad.key,
                            start: pos,
                            len: step.min(loop_len - pos),
                            vel: 0.32 + 0.12 * strength,
                            detune: 0.0,
                        })
                        .collect();
                    if !fill.is_empty() {
                        fills.push((preferred(pad), fill));
                    }
                }
            }
            if let Some(best) = fills
                .iter()
                .map(|(preferred, hits)| (*preferred, hits.len()))
                .max()
            {
                fills.retain(|(preferred, hits)| (*preferred, hits.len()) == best);
                let (_, fill) = fills.swap_remove(rng.below(fills.len()));
                out.notes.extend(fill);
                changed = first_new..out.notes.len();
            }
        }
        DiceKind::Melodic { root_pc, scale } => {
            let mut phrase: Vec<_> = pattern
                .notes
                .iter()
                .enumerate()
                .filter(|(_, n)| n.vel > 0.0)
                .filter_map(|(i, n)| audible(n.start, n.len).map(|(on, off)| (on, off, i, n)))
                .collect();
            phrase.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.3.key.cmp(&b.3.key)));
            if let Some(&(last_on, _, last_i, last)) = phrase.last() {
                let phrase_end = phrase.iter().map(|&(_, off, _, _)| off).fold(0.0, f64::max);
                let radius = 2 + budget(strength, 4) as u8;
                let scale = scale_keys(*root_pc, scale);
                let mut answers = Vec::new();
                let try_answer = |at, duration, replace: Option<usize>, answers: &mut Vec<_>| {
                    let Some((on, off)) = audible(at, duration) else {
                        return;
                    };
                    if off <= on || (replace.is_none() && on < phrase_end) {
                        return;
                    }
                    let harmony = harmony_mask(project, slot, on, off);
                    for &key in &scale {
                        let distance = key.abs_diff(last.key);
                        if distance == 0 || distance > radius || harmony & (1 << (key % 12)) == 0 {
                            continue;
                        }
                        if pattern.notes.iter().enumerate().any(|(i, n)| {
                            Some(i) != replace
                                && n.key == key
                                && n.start < at + duration
                                && at < n.start + n.len
                        }) {
                            continue;
                        }
                        answers.push((
                            replace,
                            Note {
                                id: String::new(),
                                key,
                                start: at,
                                len: duration,
                                vel: if replace.is_some() {
                                    last.vel
                                } else {
                                    last.vel * 0.8
                                },
                                detune: 0.0,
                            },
                        ));
                    }
                };
                for at in positions.map(|at| at % loop_len) {
                    try_answer(at, STEP_TICKS.min(loop_len - at), None, &mut answers);
                }
                // A phrase with no tail rest can answer by changing its final pitch.
                if answers.is_empty() && last_on > phrase[0].0 && last.len <= u64::from(PPQ) {
                    try_answer(last.start, last.len, Some(last_i), &mut answers);
                }
                if !answers.is_empty() {
                    let (index, answer) = answers.swap_remove(rng.below(answers.len()));
                    let index = index.unwrap_or(first_new);
                    if index == first_new {
                        out.notes.push(answer);
                    } else {
                        out.notes[index] = answer;
                    }
                    changed = index..index + 1;
                }
            }
        }
    }
    if let Some(target) = pull.vel.filter(|v| v.is_finite()) {
        for index in changed {
            let vel = &mut out.notes[index].vel;
            *vel += (target.clamp(0.0, 1.0) - *vel) * 0.5;
            out.taste_used = true;
        }
    }
    out.notes.sort_by_key(|n| (n.start, n.key));
    out
}

/// Pitch classes present throughout a proposed answer wherever backing MIDI sounds.
fn harmony_mask(project: &Project, target_slot: &str, on: f64, off: f64) -> u16 {
    let any_solo = project.tracks.iter().any(|track| track.solo);
    let mut edges = Vec::new();
    for track in &project.tracks {
        let TrackKind::Instrument { instrument } = &track.kind else {
            continue;
        };
        if track.mute
            || (any_solo && !track.solo)
            || matches!(
                instrument,
                Instrument::Slicer { .. }
                    | Instrument::Sampler {
                        mode: SamplerMode::Kit { .. }
                    }
            )
            || track.role == TrackRole::Drums
        {
            continue;
        }
        for clip in &track.clips {
            let Clip::PatternClip {
                slot,
                start,
                len,
                offset,
                muted: false,
                ..
            } = clip
            else {
                continue;
            };
            let start = *start as f64;
            let clip_end = start + *len as f64;
            if slot == target_slot || start >= off || clip_end <= on {
                continue;
            }
            let slot = &project.slots[slot];
            let pattern = &project.patterns[&slot.variants[slot.active]];
            let period = pattern.length_ticks as f64;
            let base = start - *offset as f64;
            let warp = |t| swing_warp(t, pattern.swing * 80.0);
            for note in pattern
                .notes
                .iter()
                .filter(|n| n.vel > 0.0 && n.start < pattern.length_ticks)
            {
                let note_on = base + warp(note.start);
                let note_off = base + warp(note.start + note.len);
                let first = (((on - note_off) / period).floor() + 1.0).max(0.0) as u64;
                let end = ((off.min(clip_end) - note_on) / period).ceil().max(0.0) as u64;
                let pc = (i32::from(note.key) + note.detune.round() as i32).rem_euclid(12) as usize;
                for pass in first..end {
                    let shift = pass as f64 * period;
                    let hit = note_on + shift;
                    let release = (note_off + shift).min(clip_end).min(off);
                    if hit >= start && hit.max(on) < release {
                        edges.push((hit.max(on), pc, 1_i32));
                        edges.push((release, pc, -1_i32));
                    }
                }
            }
        }
    }
    edges.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut allowed = 0x0fff;
    let mut counts = [0; 12];
    let mut edges = edges.into_iter().peekable();
    while let Some((time, pc, delta)) = edges.next() {
        counts[pc] += delta;
        if edges.peek().is_some_and(|edge| edge.0 == time) {
            continue;
        }
        let mask = counts
            .iter()
            .enumerate()
            .fold(0, |mask, (pc, &count)| mask | (u16::from(count > 0) << pc));
        if mask != 0 {
            allowed &= mask;
        }
    }
    allowed
}

/// A note's musical identity for change counting: `(key, start, len,
/// vel rounded to 1/1000)`. Ids are ignored — dice rewrites them.
pub fn fingerprint(n: &Note) -> (u8, u64, u64, i64) {
    (n.key, n.start, n.len, (n.vel * 1000.0).round() as i64)
}

/// Multiset symmetric-difference count of two note lists' fingerprints:
/// a moved note counts twice (left its old spot, arrived at the new
/// one), an added or removed note once. `dice` reports this as
/// `changed_notes`.
pub fn changed_notes(before: &[Note], after: &[Note]) -> usize {
    let mut counts: BTreeMap<(u8, u64, u64, i64), i64> = BTreeMap::new();
    for n in before {
        *counts.entry(fingerprint(n)).or_default() += 1;
    }
    for n in after {
        *counts.entry(fingerprint(n)).or_default() -= 1;
    }
    counts.values().map(|c| c.unsigned_abs() as usize).sum()
}

/// Multiset equality on [`fingerprint`]s — "did anything change".
fn same_notes(a: &[Note], b: &[Note]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut counts: BTreeMap<(u8, u64, u64, i64), i64> = BTreeMap::new();
    for n in a {
        *counts.entry(fingerprint(n)).or_default() += 1;
    }
    for n in b {
        *counts.entry(fingerprint(n)).or_default() -= 1;
    }
    counts.values().all(|&c| c == 0)
}

/// A mutator's touch budget: `strength × n` rounded, at least 1.
fn budget(strength: f64, n: usize) -> usize {
    (strength * n as f64).round().max(1.0) as usize
}

/// The seeded subsequence of `ms` that runs: a shuffled order, the
/// first `ceil(strength × ms.len())` taken (at least 1).
fn pick_mutators<T: Copy>(ms: &[T], strength: f64, rng: &mut Rng) -> Vec<T> {
    if ms.is_empty() {
        return Vec::new();
    }
    let mut order = ms.to_vec();
    rng.shuffle(&mut order);
    let take = ((strength * order.len() as f64).ceil() as usize).clamp(1, order.len());
    order.truncate(take);
    order
}

/// Indices of `eligible` entries to touch, seeded and deduped.
fn pick(rng: &mut Rng, eligible: &[usize], k: usize) -> Vec<usize> {
    let mut v = eligible.to_vec();
    rng.shuffle(&mut v);
    v.truncate(k.min(v.len()));
    v
}

// ---- drums ----

/// Runs the focus-filtered, applicable drum mutators.
fn run_drum_mutators(
    notes: &mut Vec<Note>,
    pads: &[DrumPad],
    len: u64,
    strength: f64,
    focus: Focus,
    rng: &mut Rng,
) {
    let kit_has = |kind: DrumKind| pads.iter().any(|p| p.kind == kind);
    let on_kind = |kind: DrumKind| {
        notes
            .iter()
            .any(|n| pads.iter().any(|p| p.key == n.key && p.kind == kind))
    };
    let on_kit = || notes.iter().any(|n| pads.iter().any(|p| p.key == n.key));
    let mut ms: Vec<DrumMut> = Vec::new();
    if focus.allows(Group::Rhythm) {
        if on_kit() {
            ms.push(DrumMut::Ghosts);
        }
        if on_kind(DrumKind::Kick) {
            ms.push(DrumMut::KickShift);
        }
        if !pads.is_empty() {
            ms.push(DrumMut::Fill);
        }
    }
    if focus.allows(Group::Pitch) {
        if kit_has(DrumKind::HatClosed)
            && kit_has(DrumKind::HatOpen)
            && (on_kind(DrumKind::HatClosed) || on_kind(DrumKind::HatOpen))
        {
            ms.push(DrumMut::HatSwap);
        }
        if kit_has(DrumKind::HatOpen) {
            ms.push(DrumMut::OpenHat);
        }
    }
    if focus.allows(Group::Velocity) {
        ms.push(DrumMut::Humanize);
    }
    for m in pick_mutators(&ms, strength, rng) {
        let k = budget(strength, notes.len());
        match m {
            DrumMut::Ghosts => drum_ghosts(notes, pads, len, rng, k),
            DrumMut::KickShift => drum_kick_shift(notes, pads, len, rng, k),
            DrumMut::Fill => drum_fill(notes, pads, len, rng, k),
            DrumMut::HatSwap => drum_hat_swap(notes, pads, rng, k),
            DrumMut::OpenHat => drum_open_hat(notes, pads, len, rng, k),
            DrumMut::Humanize => humanize(notes, rng, k),
        }
    }
}

/// Ghost notes: quiet doubles a half-step early/late or a step late on
/// the same pad.
fn drum_ghosts(notes: &mut Vec<Note>, pads: &[DrumPad], len: u64, rng: &mut Rng, k: usize) {
    let eligible: Vec<usize> = (0..notes.len())
        .filter(|&i| pads.iter().any(|p| p.key == notes[i].key))
        .collect();
    let step = STEP_TICKS as i64;
    let mut added = Vec::new();
    for i in pick(rng, &eligible, k) {
        let src = notes[i].clone();
        let off = [step / 2, -step / 2, step][rng.below(3)];
        added.push(Note {
            id: String::new(),
            key: src.key,
            start: (src.start as i64 + off).rem_euclid(len as i64) as u64,
            len: src.len.clamp(1, STEP_TICKS),
            vel: (src.vel * (0.25 + 0.2 * rng.f())).clamp(0.05, 0.45),
            detune: src.detune,
        });
    }
    notes.extend(added);
}

/// Kick displacement: slide up to `k` kick hits one step early or late
/// (wrapping around the loop).
fn drum_kick_shift(notes: &mut [Note], pads: &[DrumPad], len: u64, rng: &mut Rng, k: usize) {
    shift_matching(notes, len, rng, k, |n| {
        pads.iter()
            .any(|p| p.key == n.key && p.kind == DrumKind::Kick)
    });
}

/// Shared body of the displace-by-a-step mutators.
fn shift_matching(
    notes: &mut [Note],
    len: u64,
    rng: &mut Rng,
    k: usize,
    pred: impl Fn(&Note) -> bool,
) {
    let eligible: Vec<usize> = (0..notes.len()).filter(|&i| pred(&notes[i])).collect();
    let step = STEP_TICKS as i64;
    for i in pick(rng, &eligible, k) {
        notes[i].start = (notes[i].start as i64 + step * rng.sign()).rem_euclid(len as i64) as u64;
    }
}

/// End fill: a rising line of hits on the step grid of the last beat.
fn drum_fill(notes: &mut Vec<Note>, pads: &[DrumPad], len: u64, rng: &mut Rng, k: usize) {
    // Fill voices, tasteful first: snare/tom/perc/clap, else anything.
    let mut keys: Vec<u8> = Vec::new();
    for kind in [
        DrumKind::Snare,
        DrumKind::Tom,
        DrumKind::Perc,
        DrumKind::Clap,
    ] {
        keys.extend(keys_of(pads, kind));
    }
    if keys.is_empty() {
        keys = pads.iter().map(|p| p.key).collect();
    }
    if keys.is_empty() {
        return;
    }
    let region_start = len.saturating_sub(u64::from(PPQ).min(len));
    let mut positions: Vec<u64> = (region_start..len).step_by(STEP_TICKS as usize).collect();
    rng.shuffle(&mut positions);
    let span = (len - region_start).max(1) as f64;
    let mut added = Vec::new();
    for pos in positions.into_iter().take(k) {
        let frac = (pos - region_start) as f64 / span;
        added.push(Note {
            id: String::new(),
            key: keys[rng.below(keys.len())],
            start: pos,
            len: STEP_TICKS,
            vel: (0.55 + 0.4 * frac).min(1.0),
            detune: 0.0,
        });
    }
    notes.extend(added);
}

/// Hat swaps: up to `k` hat notes trade closed ↔ open pad.
fn drum_hat_swap(notes: &mut [Note], pads: &[DrumPad], rng: &mut Rng, k: usize) {
    let closed = keys_of(pads, DrumKind::HatClosed);
    let open = keys_of(pads, DrumKind::HatOpen);
    if closed.is_empty() || open.is_empty() {
        return;
    }
    let eligible: Vec<usize> = (0..notes.len())
        .filter(|&i| closed.contains(&notes[i].key) || open.contains(&notes[i].key))
        .collect();
    for i in pick(rng, &eligible, k) {
        let key = notes[i].key;
        notes[i].key = if closed.contains(&key) {
            open[rng.below(open.len())]
        } else {
            closed[rng.below(closed.len())]
        };
    }
}

/// Open-hat accents: hits on the off-beat "and" of beats that don't
/// already have an open hat.
fn drum_open_hat(notes: &mut Vec<Note>, pads: &[DrumPad], len: u64, rng: &mut Rng, k: usize) {
    let open = keys_of(pads, DrumKind::HatOpen);
    let Some(&key) = open.first() else {
        return;
    };
    // Free spots first — a hit on an occupied slot would only dedupe away.
    let mut free: Vec<u64> = offbeat_positions(len)
        .into_iter()
        .filter(|&p| !notes.iter().any(|n| n.key == key && n.start == p))
        .collect();
    rng.shuffle(&mut free);
    let mut added = Vec::new();
    for pos in free.into_iter().take(k) {
        added.push(Note {
            id: String::new(),
            key,
            start: pos,
            len: STEP_TICKS,
            vel: 0.65 + 0.25 * rng.f(),
            detune: 0.0,
        });
    }
    notes.extend(added);
}

// ---- melodic ----

/// Runs the focus-filtered, applicable melodic mutators.
fn run_melodic_mutators(
    notes: &mut [Note],
    root_pc: u8,
    scale: &[u8],
    len: u64,
    strength: f64,
    focus: Focus,
    rng: &mut Rng,
) {
    let keys = scale_keys(root_pc, scale);
    let mut ms: Vec<MelMut> = Vec::new();
    if focus.allows(Group::Rhythm) {
        if len > STEP_TICKS {
            ms.push(MelMut::Shift);
        }
        ms.push(MelMut::Length);
    }
    if focus.allows(Group::Pitch) {
        ms.push(MelMut::Octave);
        if keys.len() >= 2 {
            ms.push(MelMut::Neighbour);
        }
    }
    if focus.allows(Group::Velocity) {
        ms.push(MelMut::Humanize);
    }
    for m in pick_mutators(&ms, strength, rng) {
        let k = budget(strength, notes.len());
        match m {
            MelMut::Shift => shift_matching(notes, len, rng, k, |_| true),
            MelMut::Length => change_lengths(notes, len, rng, k),
            MelMut::Octave => octave_jumps(notes, rng, k),
            MelMut::Neighbour => neighbour_moves(notes, &keys, rng, k),
            MelMut::Humanize => humanize(notes, rng, k),
        }
    }
}

/// Octave jumps: move up to `k` notes a whole octave, direction picked
/// inside the MIDI range.
fn octave_jumps(notes: &mut [Note], rng: &mut Rng, k: usize) {
    let eligible: Vec<usize> = (0..notes.len()).collect();
    for i in pick(rng, &eligible, k) {
        let key = notes[i].key;
        let delta: i16 = match rng.sign() {
            1 if key <= 115 => 12,
            -1 if key >= 12 => -12,
            _ if key >= 12 => -12,
            _ => 12,
        };
        notes[i].key = (i16::from(key) + delta) as u8;
    }
}

/// Scale-neighbour moves: push up to `k` notes one scale degree up or
/// down (off-key notes snap to the nearest scale note first).
fn neighbour_moves(notes: &mut [Note], keys: &[u8], rng: &mut Rng, k: usize) {
    if keys.len() < 2 {
        return;
    }
    let eligible: Vec<usize> = (0..notes.len()).collect();
    for i in pick(rng, &eligible, k) {
        let cur = notes[i].key;
        let idx = keys.partition_point(|&x| x < cur);
        let new = if idx < keys.len() && keys[idx] == cur {
            let dir = rng.sign();
            let last = keys.len() as i64 - 1;
            let mut next = (idx as i64 + dir).clamp(0, last);
            if next == idx as i64 {
                next = (idx as i64 - dir).clamp(0, last);
            }
            keys[next as usize]
        } else {
            // Off-key: snap to the nearer neighbour.
            match (idx.checked_sub(1), keys.get(idx)) {
                (Some(lo), Some(&hi)) => {
                    if cur - keys[lo] <= hi - cur {
                        keys[lo]
                    } else {
                        hi
                    }
                }
                (Some(lo), None) => keys[lo],
                (None, Some(&hi)) => hi,
                (None, None) => cur,
            }
        };
        notes[i].key = new;
    }
}

/// Length changes: halve or double up to `k` note lengths, clamped to
/// the pattern.
fn change_lengths(notes: &mut [Note], len: u64, rng: &mut Rng, k: usize) {
    let eligible: Vec<usize> = (0..notes.len()).collect();
    for i in pick(rng, &eligible, k) {
        let max_len = len.saturating_sub(notes[i].start).max(1);
        let old = notes[i].len;
        let factor = if rng.chance(0.5) { 0.5 } else { 2.0 };
        let new = ((old as f64 * factor).round() as u64).clamp(1, max_len);
        if new != old {
            notes[i].len = new;
            continue;
        }
        let alt = ((old as f64 / factor).round() as u64).clamp(1, max_len);
        if alt != old {
            notes[i].len = alt;
        }
    }
}

// ---- shared ----

/// Velocity humanize: a ±12% wobble on up to `k` notes — always a real
/// change (a clamped result retries the other direction).
fn humanize(notes: &mut [Note], rng: &mut Rng, k: usize) {
    let eligible: Vec<usize> = (0..notes.len()).collect();
    for i in pick(rng, &eligible, k) {
        let old = notes[i].vel;
        let d = (rng.f() - 0.5) * 0.24;
        let new = (old + d).clamp(0.05, 1.0);
        notes[i].vel = if same_vel(old, new) {
            let retry = (old - d).clamp(0.05, 1.0);
            if same_vel(old, retry) {
                old
            } else {
                retry
            }
        } else {
            new
        };
    }
}

/// Fingerprint-equality on velocity (1/1000 resolution).
fn same_vel(a: f64, b: f64) -> bool {
    (a * 1000.0).round() == (b * 1000.0).round()
}

/// The strength > 0 floor: when the pipeline produced nothing the
/// fingerprint can see, nudge one note's velocity — always possible,
/// since ±0.1 fits 0–1 in at least one direction from any value.
fn guarantee_change(notes: &mut [Note], rng: &mut Rng) {
    if notes.is_empty() {
        return;
    }
    let i = rng.below(notes.len());
    let old = notes[i].vel;
    let down = (old - 0.1).clamp(0.0, 1.0);
    notes[i].vel = if same_vel(old, down) {
        (old + 0.1).clamp(0.0, 1.0)
    } else {
        down
    };
}

/// The output invariants, enforced — never merely hoped for: notes sit
/// inside the pattern (`start < len`, `start + len ≤ len`, `len` ≥ 1),
/// `vel` in 0–1, keys stay legal (a kit pad for drums, in-scale for
/// melodic), no two notes share `key` + `start`, fresh unique ids.
fn enforce(notes: &mut Vec<Note>, kind: &DiceKind, len: u64) {
    for n in notes.iter_mut() {
        n.start %= len;
        n.len = n.len.clamp(1, len - n.start);
        n.vel = if n.vel.is_finite() {
            n.vel.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if !n.detune.is_finite() {
            n.detune = 0.0;
        }
    }
    match kind {
        DiceKind::Drums { pads } => {
            if !pads.is_empty() {
                for n in notes.iter_mut() {
                    n.key = nearest(pads.iter().map(|p| p.key), n.key);
                }
            }
        }
        DiceKind::Melodic { root_pc, scale } => {
            let keys = scale_keys(*root_pc, scale);
            if !keys.is_empty() {
                for n in notes.iter_mut() {
                    n.key = snap_key(&keys, n.key);
                }
            }
        }
    }
    // Stable sort keeps pre-existing notes before appended ones at the
    // same (start, key), so dedupe keeps the original.
    notes.sort_by_key(|n| (n.start, n.key));
    let mut seen = HashSet::new();
    notes.retain(|n| seen.insert((n.key, n.start)));
    for (i, n) in notes.iter_mut().enumerate() {
        n.id = format!("d{i}");
    }
}

/// Keys of every pad of `kind`, in pad order.
fn keys_of(pads: &[DrumPad], kind: DrumKind) -> Vec<u8> {
    pads.iter()
        .filter(|p| p.kind == kind)
        .map(|p| p.key)
        .collect()
}

/// Off-beat positions — the "and" of every beat that fits the pattern.
fn offbeat_positions(len: u64) -> Vec<u64> {
    let ppq = u64::from(PPQ);
    (0..)
        .map(|b| b * ppq + ppq / 2)
        .take_while(|&p| p < len)
        .collect()
}

/// Every MIDI key whose pitch class is in `scale` (semitone intervals
/// from `root_pc`), ascending — the melodic mutators' legal note space.
fn scale_keys(root_pc: u8, scale: &[u8]) -> Vec<u8> {
    let root = root_pc % 12;
    (0u8..=127)
        .filter(|k| scale.contains(&((*k % 12 + 12 - root) % 12)))
        .collect()
}

/// The key in `keys` closest to `key` (ties → the first encountered),
/// for snapping an off-pad or off-scale key into the legal set.
fn nearest(keys: impl Iterator<Item = u8>, key: u8) -> u8 {
    keys.min_by_key(|k| i16::from(*k).abs_diff(i16::from(key)))
        .unwrap_or(key)
}

/// `key` itself when it is already in `keys`, else its nearest member.
fn snap_key(keys: &[u8], key: u8) -> u8 {
    if keys.contains(&key) {
        key
    } else {
        nearest(keys.iter().copied(), key)
    }
}

/// SplitMix64: a tiny deterministic PRNG — the pipeline's only source
/// of randomness, so a seed fully determines the output.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in [0, 1).
    fn f(&mut self) -> f64 {
        // 2^53 mantissa bits.
        (self.next_u64() >> 11) as f64 * (1.0 / 9_007_199_254_740_992.0)
    }

    /// Uniform in 0..n (`n` ≥ 1).
    fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }

    /// True with probability `p`.
    fn chance(&mut self, p: f64) -> bool {
        self.f() < p
    }

    /// ±1.
    fn sign(&mut self) -> i64 {
        if self.chance(0.5) {
            1
        } else {
            -1
        }
    }

    /// Fisher–Yates.
    fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            let j = self.below(i + 1);
            v.swap(i, j);
        }
    }
}
