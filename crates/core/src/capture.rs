//! The pure half of hum/beatbox capture (docs/product.md §6.15): the
//! host runs the ML — pitch tracking on a hummed take, onset +
//! hit labeling on a beatboxed one — and passes the detected events
//! here in seconds. These functions convert seconds to ticks at the
//! project tempo, quantize to the 16th grid, snap pitches into the
//! project key and map hit labels onto kit pads: deterministic and
//! testable without a model.
//!
//! `Core::land_hum`/`Core::land_beatbox` do the doc write (one
//! commit, one undo step); everything here is untrusted-input
//! repair — events that cannot land are dropped, never panicked on.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::model::{Note, DEFAULT_VELOCITY, PPQ, STEP_TICKS};

/// One pitched note the host's hum transcription detected, in seconds
/// from the take's start.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HumNote {
    /// Note start in seconds — finite and quantizing to step ≥ 0 to
    /// be kept.
    pub start_sec: f64,
    /// Note end in seconds — finite to be kept. A span ≤ 0 still
    /// lands a one-step note.
    pub end_sec: f64,
    /// Detected MIDI pitch — values above 127 are dropped.
    pub midi: u8,
    /// Note velocity — clamped to 0..=1 (non-finite → default).
    pub velocity: f32,
}

/// What the host's beatbox classifier heard on one hit — the pad
/// families a kit maps by sample name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BeatLabel {
    /// Kick drum.
    Kick,
    /// Snare drum.
    Snare,
    /// Hi-hat.
    Hat,
}

/// One labeled drum hit the host's beatbox transcription detected.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BeatHit {
    /// Hit time in seconds from the take's start — finite and
    /// quantizing to step ≥ 0 to be kept.
    pub time_sec: f64,
    /// Which pad family the hit lands on.
    pub label: BeatLabel,
    /// Hit velocity — clamped to 0..=1 (non-finite → default).
    pub velocity: f32,
}

/// Ticks per second at `bpm` ([`PPQ`] ticks per beat, 4/4).
fn ticks_per_sec(bpm: f64) -> f64 {
    bpm * f64::from(PPQ) / 60.0
}

/// `ticks` → the nearest 16th-step index (round half away from zero).
fn quantize_step(ticks: f64) -> i64 {
    (ticks / STEP_TICKS as f64).round() as i64
}

/// A finite velocity clamped to 0..=1 — non-finite becomes the
/// default (untrusted input is repaired, not fatal).
fn velocity(v: f32) -> f64 {
    if v.is_finite() {
        f64::from(v).clamp(0.0, 1.0)
    } else {
        DEFAULT_VELOCITY
    }
}

/// `land_hum`'s pure half: detected note events → quantized [`Note`]s
/// on the 16th grid. Returned notes have BLANK ids — the caller
/// assigns one per note before the doc write.
///
/// - start rounds to the nearest step; len rounds to steps with a
///   one-step floor, so a zero/negative span still lands a step.
/// - `key_snap` with a non-empty `key_pcs` moves each out-of-key note
///   to the nearest in-key pitch — an equidistant snap goes DOWN and
///   the search never leaves 0..=127.
/// - Dropped: non-finite times, a quantized start < 0, a `midi`
///   above 127.
/// - Exact duplicates (same key + start) merge into one note; the
///   output sorts by (start, key).
pub fn hum_to_notes(notes: &[HumNote], bpm: f64, key_snap: bool, key_pcs: &[u8]) -> Vec<Note> {
    notes_on_grid(notes, bpm, key_snap, key_pcs, STEP_TICKS)
}

/// [`hum_to_notes`] on any grid: `grid` ticks per cell (240 = 16th,
/// 160 = 16th triplet, 320 = 8th triplet), or 0 for no quantize —
/// start and len round to the nearest tick, len ≥ 1 tick. Same key
/// snap, drop and merge rules.
pub fn notes_on_grid(
    notes: &[HumNote],
    bpm: f64,
    key_snap: bool,
    key_pcs: &[u8],
    grid: u64,
) -> Vec<Note> {
    let tps = ticks_per_sec(bpm);
    let cell = grid.max(1) as f64;
    let q = |ticks: f64| (ticks / cell).round() as i64;
    let snap = key_snap && !key_pcs.is_empty();
    let mut out: Vec<Note> = notes
        .iter()
        .filter_map(|n| {
            if !n.start_sec.is_finite() || !n.end_sec.is_finite() || n.midi > 127 {
                return None;
            }
            let start = q(n.start_sec * tps);
            if start < 0 {
                return None;
            }
            let len = q((n.end_sec - n.start_sec) * tps).max(1);
            let key = if snap {
                snap_to_key(n.midi, key_pcs)
            } else {
                n.midi
            };
            Some(Note {
                id: String::new(),
                key,
                start: start as u64 * grid.max(1),
                len: len as u64 * grid.max(1),
                vel: velocity(n.velocity),
                detune: 0.0,
            })
        })
        .collect();
    dedup_sorted(&mut out);
    out
}

/// `land_beatbox`'s pure half: labeled hits → one-step [`Note`]s on
/// the kit pad keys `keys` maps each label to (`Core::land_beatbox`
/// resolves the map from the kit's pad sample names — a label with
/// no entry is dropped, which cannot happen when the caller resolved
/// every label present in `hits`). Blank ids — the caller assigns
/// them. Same drop/quantize/merge rules as [`hum_to_notes`]: a hit
/// with a non-finite time or one quantizing before tick 0 is
/// dropped.
pub fn beat_hits_to_notes(hits: &[BeatHit], bpm: f64, keys: &BTreeMap<BeatLabel, u8>) -> Vec<Note> {
    let tps = ticks_per_sec(bpm);
    let mut out: Vec<Note> = hits
        .iter()
        .filter_map(|h| {
            if !h.time_sec.is_finite() {
                return None;
            }
            let start = quantize_step(h.time_sec * tps);
            if start < 0 {
                return None;
            }
            let key = *keys.get(&h.label)?;
            Some(Note {
                id: String::new(),
                key,
                start: start as u64 * STEP_TICKS,
                len: STEP_TICKS,
                vel: velocity(h.velocity),
                detune: 0.0,
            })
        })
        .collect();
    dedup_sorted(&mut out);
    out
}

/// Sort by (start, key) and merge exact duplicates — two events that
/// quantize onto the same cell land as one note (the first survives).
fn dedup_sorted(notes: &mut Vec<Note>) {
    notes.sort_by_key(|n| (n.start, n.key));
    notes.dedup_by(|a, b| a.start == b.start && a.key == b.key);
}

/// The nearest pitch to `key` whose pitch class is in `pcs`, staying
/// inside 0..=127; an equidistant choice goes DOWN. A `key` already
/// in key returns itself.
fn snap_to_key(key: u8, pcs: &[u8]) -> u8 {
    if pcs.contains(&(key % 12)) {
        return key;
    }
    for d in 1..=11i32 {
        let down = i32::from(key) - d;
        if down >= 0 && pcs.contains(&(down as u8 % 12)) {
            return down as u8;
        }
        let up = i32::from(key) + d;
        if up <= 127 && pcs.contains(&(up as u8 % 12)) {
            return up as u8;
        }
    }
    key
}

#[cfg(test)]
mod tests {
    use super::*;

    const C_MAJOR: &[u8] = &[0, 2, 4, 5, 7, 9, 11];

    fn hum(start_sec: f64, end_sec: f64, midi: u8, velocity: f32) -> HumNote {
        HumNote {
            start_sec,
            end_sec,
            midi,
            velocity,
        }
    }

    fn hit(time_sec: f64, label: BeatLabel) -> BeatHit {
        BeatHit {
            time_sec,
            label,
            velocity: 0.8,
        }
    }

    /// 120 BPM → 1920 ticks per second → one 16th step every 0.125 s.
    #[test]
    fn hum_to_notes_quantizes_start_and_len() {
        let notes = hum_to_notes(
            &[
                hum(0.0, 0.5, 60, 0.9),   // start 0, dur 960 ticks → 4 steps
                hum(0.30, 0.42, 67, 0.5), // start 576 → step 2 (480); dur 230 → 1 step
                hum(0.60, 0.60, 64, 1.0), // 1152 ticks → step 5; zero span → one step
            ],
            120.0,
            false,
            &[],
        );
        assert_eq!(notes.len(), 3);
        assert_eq!((notes[0].start, notes[0].len, notes[0].key), (0, 960, 60));
        assert_eq!((notes[1].start, notes[1].len), (480, 240));
        assert_eq!((notes[2].start, notes[2].len), (1200, 240));
        assert!((notes[0].vel - f64::from(0.9f32)).abs() < 1e-12);
    }

    #[test]
    fn hum_to_notes_snaps_into_key_and_ties_down() {
        // C# (61) → C (60) and F# (66) → F (65) in C major.
        let notes = hum_to_notes(
            &[hum(0.0, 0.2, 61, 0.8), hum(0.5, 0.7, 66, 0.8)],
            120.0,
            true,
            C_MAJOR,
        );
        assert_eq!(notes[0].key, 60);
        assert_eq!(notes[1].key, 65);
        // An equidistant snap goes DOWN: pcs {0,4}, key 62 sits between
        // 60 and 64 — lands on 60.
        let notes = hum_to_notes(&[hum(0.0, 0.2, 62, 0.8)], 120.0, true, &[0, 4]);
        assert_eq!(notes[0].key, 60);
        // Snapping stays inside 0..=127: key 0 in pcs {1} snaps up to 1.
        let notes = hum_to_notes(&[hum(0.0, 0.2, 0, 0.8)], 120.0, true, &[1]);
        assert_eq!(notes[0].key, 1);
    }

    /// 120 BPM: 1920 ticks/s. Triplet 16ths (160) and no grid.
    #[test]
    fn notes_on_grid_triplet_and_off() {
        let n = [hum(0.09, 0.2, 60, 0.8)]; // start 172.8 ticks, dur 211.2
        let t = notes_on_grid(&n, 120.0, false, &[], 160);
        assert_eq!((t[0].start, t[0].len), (160, 160));
        let off = notes_on_grid(&n, 120.0, false, &[], 0);
        assert_eq!((off[0].start, off[0].len), (173, 211));
        let tiny = notes_on_grid(&[hum(0.0, 0.0, 60, 0.8)], 120.0, false, &[], 0);
        assert_eq!(tiny[0].len, 1);
    }

    #[test]
    fn hum_to_notes_snap_off_keeps_chromatic() {
        let notes = hum_to_notes(&[hum(0.0, 0.2, 61, 0.8)], 120.0, false, C_MAJOR);
        assert_eq!(notes[0].key, 61);
    }

    #[test]
    fn hum_to_notes_drops_out_of_range_and_bad_times() {
        let notes = hum_to_notes(
            &[
                hum(0.0, 0.2, 200, 0.8),          // MIDI > 127
                hum(f64::NAN, 0.2, 60, 0.8),      // non-finite start
                hum(0.0, f64::INFINITY, 60, 0.8), // non-finite end
                hum(-0.3, 0.2, 60, 0.8),          // start quantizes < 0
                hum(0.0, 0.2, 60, 0.8),           // the one keeper
            ],
            120.0,
            false,
            &[],
        );
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].key, 60);
    }

    #[test]
    fn hum_to_notes_merges_exact_duplicates() {
        let notes = hum_to_notes(
            &[
                hum(0.0, 0.2, 61, 0.8),  // snaps to 60 at start 0…
                hum(0.01, 0.2, 60, 0.9), // …with this 60 → merge
                hum(0.25, 0.4, 60, 0.8), // same key, later start survives
            ],
            120.0,
            true,
            C_MAJOR,
        );
        assert_eq!(notes.len(), 2);
        assert_eq!((notes[0].key, notes[0].start), (60, 0));
        assert_eq!((notes[1].key, notes[1].start), (60, 480));
    }

    #[test]
    fn beatbox_to_pattern_maps_labels_to_pad_keys() {
        let keys = BTreeMap::from([
            (BeatLabel::Kick, 36),
            (BeatLabel::Snare, 38),
            (BeatLabel::Hat, 42),
        ]);
        let notes = beat_hits_to_notes(
            &[
                hit(0.0, BeatLabel::Kick),
                hit(0.125, BeatLabel::Hat),    // exactly step 1
                hit(0.26, BeatLabel::Snare),   // 499 ticks → step 2
                hit(0.26, BeatLabel::Snare),   // same cell → merge
                hit(-0.4, BeatLabel::Kick),    // before 0 → dropped
                hit(f64::NAN, BeatLabel::Hat), // dropped
            ],
            120.0,
            &keys,
        );
        assert_eq!(notes.len(), 3);
        assert_eq!((notes[0].key, notes[0].start, notes[0].len), (36, 0, 240));
        assert_eq!((notes[1].key, notes[1].start), (42, 240));
        assert_eq!((notes[2].key, notes[2].start), (38, 480));
    }
}
