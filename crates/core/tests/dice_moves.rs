//! Dice moves (Rami, 2026-11-28): every named move keeps the dice
//! invariants (deterministic, inside the pattern, legal keys, no
//! duplicates, never empty) and does what its name says.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use rdaw_core::dice::{self, apply_move, DiceKind, DiceMove, DrumKind, DrumPad};
use rdaw_core::{Command, Core, NewNote, Note, Origin, Pattern, PatternOrigin};
use serde_json::Value;

const STEP: u64 = 240;
const BEAT: u64 = 960;
const BAR: u64 = 3840;

fn n(key: u8, start: u64, len: u64, vel: f64) -> Note {
    Note {
        id: format!("n{key}-{start}"),
        key,
        start,
        len,
        vel,
        detune: 0.0,
    }
}

fn pattern(notes: Vec<Note>, len: u64) -> Pattern {
    Pattern {
        id: "p".to_string(),
        name: "Beat".to_string(),
        length_ticks: len,
        swing: 0.0,
        row_lengths: BTreeMap::new(),
        notes,
        origin: PatternOrigin::Manual,
        performance: Default::default(),
    }
}

fn pads() -> Vec<DrumPad> {
    [
        (36, DrumKind::Kick),
        (38, DrumKind::Snare),
        (39, DrumKind::Clap),
        (42, DrumKind::HatClosed),
        (46, DrumKind::HatOpen),
        (45, DrumKind::Tom),
        (48, DrumKind::Tom),
        (49, DrumKind::Cymbal),
        (37, DrumKind::Perc),
    ]
    .into_iter()
    .map(|(key, kind)| DrumPad { key, kind })
    .collect()
}

fn drums() -> DiceKind {
    DiceKind::Drums { pads: pads() }
}

/// C minor.
fn minor() -> DiceKind {
    DiceKind::Melodic {
        root_pc: 0,
        scale: vec![0, 2, 3, 5, 7, 8, 10],
    }
}

/// Kick 1 and 3, snare 2 and 4, 8th hats, one bar.
fn beat(bars: u64) -> Pattern {
    let mut v = Vec::new();
    for b in 0..bars {
        let o = b * BAR;
        for s in [0, 8] {
            v.push(n(36, o + s * STEP, STEP, 0.95));
        }
        for s in [4, 12] {
            v.push(n(38, o + s * STEP, STEP, 0.9));
        }
        for s in (0..16).step_by(2) {
            v.push(n(42, o + s * STEP, STEP, 0.6));
        }
    }
    pattern(v, bars * BAR)
}

/// A one-bar C-minor line in 8ths.
fn line() -> Pattern {
    let keys = [60, 63, 67, 65, 63, 62, 60, 58];
    let v = keys
        .iter()
        .enumerate()
        .map(|(i, &k)| n(k, i as u64 * 2 * STEP, 2 * STEP, 0.8))
        .collect();
    pattern(v, BAR)
}

/// Two-beat chords (Cm, Ab, Bb, Gm-ish) over one bar.
fn chords() -> Pattern {
    let mut v = Vec::new();
    for (i, ch) in [[60, 63, 67], [56, 60, 63], [58, 62, 65], [55, 58, 62]]
        .iter()
        .enumerate()
    {
        for &k in ch {
            v.push(n(k, i as u64 * BEAT, BEAT, 0.7));
        }
    }
    pattern(v, BAR)
}

fn in_key(k: u8) -> bool {
    [0, 2, 3, 5, 7, 8, 10].contains(&(k % 12))
}

fn check_invariants(p: &Pattern, kind: &DiceKind, out: &[Note]) {
    assert!(!out.is_empty(), "never empty");
    let mut seen = HashSet::new();
    for x in out {
        assert!(x.start < p.length_ticks, "start inside: {x:?}");
        assert!(
            x.len >= 1 && x.start + x.len <= p.length_ticks,
            "len inside: {x:?}"
        );
        assert!((0.0..=1.0).contains(&x.vel), "vel 0..1: {x:?}");
        assert!(
            seen.insert((x.key, x.start)),
            "no duplicate key+start: {x:?}"
        );
        match kind {
            DiceKind::Drums { pads } => {
                assert!(pads.iter().any(|p| p.key == x.key), "on a pad: {x:?}")
            }
            DiceKind::Melodic { .. } => assert!(in_key(x.key), "in key: {x:?}"),
        }
    }
}

#[test]
fn every_move_keeps_the_invariants_and_is_deterministic() {
    let cases: Vec<(Pattern, DiceKind)> = vec![
        (beat(1), drums()),
        (beat(2), drums()),
        (line(), minor()),
        (chords(), minor()),
    ];
    for (p, kind) in &cases {
        for &mv in DiceMove::for_kind(kind) {
            for seed in 0..150u64 {
                for s in [0.0, 0.1, 0.5, 0.9, 1.0] {
                    let a = apply_move(p, kind, mv, s, seed);
                    let b = apply_move(p, kind, mv, s, seed);
                    match (&a, &b) {
                        (Some(a), Some(b)) => {
                            assert_eq!(
                                a.notes.iter().map(dice::fingerprint).collect::<Vec<_>>(),
                                b.notes.iter().map(dice::fingerprint).collect::<Vec<_>>(),
                                "same seed, same result ({mv:?})"
                            );
                            check_invariants(p, kind, &a.notes);
                        }
                        (None, None) => {}
                        _ => panic!("nondeterministic {mv:?}"),
                    }
                }
            }
        }
    }
}

#[test]
fn every_move_is_clearly_audible_at_default_strength() {
    for (p, kind) in [(beat(1), drums()), (line(), minor()), (chords(), minor())] {
        for &mv in DiceMove::for_kind(&kind) {
            for seed in 0..20u64 {
                let Some(o) = apply_move(&p, &kind, mv, 0.5, seed) else {
                    panic!("{mv:?} did nothing on {}", p.notes.len());
                };
                let changed = dice::changed_notes(&p.notes, &o.notes);
                let swung = (o.swing - p.swing).abs() >= 0.1;
                assert!(
                    changed >= 2 || swung,
                    "{mv:?} seed {seed}: only {changed} notes changed"
                );
            }
        }
    }
}

#[test]
fn moves_offered_match_the_instrument() {
    assert!(apply_move(&beat(1), &drums(), DiceMove::Arp, 0.5, 1).is_none());
    assert!(apply_move(&line(), &minor(), DiceMove::Fill, 0.5, 1).is_none());
}

fn kinds_at(out: &[Note], keys: &[u8], from: u64) -> usize {
    out.iter()
        .filter(|x| keys.contains(&x.key) && x.start >= from)
        .count()
}

#[test]
fn fill_rewrites_only_the_tail() {
    let p = beat(1);
    for seed in 0..50 {
        for s in [0.2, 0.5, 0.9] {
            let o = apply_move(&p, &drums(), DiceMove::Fill, s, seed).unwrap();
            let tail = BAR - if s >= 0.6 { 2 * BEAT } else { BEAT };
            let head = |v: &[Note]| -> BTreeSet<(u8, u64)> {
                v.iter()
                    .filter(|x| x.start < tail && x.start > 0)
                    .map(|x| (x.key, x.start))
                    .collect()
            };
            assert_eq!(
                head(&p.notes),
                head(&o.notes),
                "before the fill nothing moves"
            );
            assert!(
                kinds_at(&o.notes, &[38, 39, 45, 48], tail) >= 2,
                "a snare/tom fill"
            );
        }
    }
}

#[test]
fn busier_adds_and_sparser_removes() {
    for seed in 0..50 {
        let b = apply_move(&beat(1), &drums(), DiceMove::Busier, 0.5, seed).unwrap();
        assert!(b.notes.len() > beat(1).notes.len());
        let s = apply_move(&beat(1), &drums(), DiceMove::Sparser, 0.8, seed).unwrap();
        assert!(s.notes.len() < beat(1).notes.len());
        assert!(
            s.notes.iter().any(|x| x.key == 36 && x.start == 0),
            "kick on 1 stays"
        );
        let mb = apply_move(&line(), &minor(), DiceMove::Busier, 0.5, seed).unwrap();
        assert!(mb.notes.len() > line().notes.len());
        let ms = apply_move(&line(), &minor(), DiceMove::Sparser, 0.5, seed).unwrap();
        assert!(ms.notes.len() < line().notes.len());
    }
}

#[test]
fn halftime_puts_the_snare_on_three_and_back() {
    let o = apply_move(&beat(2), &drums(), DiceMove::Halftime, 0.5, 3).unwrap();
    let snares: Vec<u64> = o
        .notes
        .iter()
        .filter(|x| x.key == 38)
        .map(|x| x.start % BAR)
        .collect();
    assert!(
        !snares.is_empty() && snares.iter().all(|&s| s == 2 * BEAT),
        "{snares:?}"
    );
    let back = apply_move(
        &pattern(o.notes, 2 * BAR),
        &drums(),
        DiceMove::Halftime,
        0.5,
        3,
    )
    .unwrap();
    let snares: BTreeSet<u64> = back
        .notes
        .iter()
        .filter(|x| x.key == 38)
        .map(|x| x.start % BAR)
        .collect();
    assert_eq!(snares, BTreeSet::from([BEAT, 3 * BEAT]));
}

#[test]
fn groove_adds_swing() {
    let o = apply_move(&beat(1), &drums(), DiceMove::Groove, 0.5, 9).unwrap();
    assert!(o.swing >= 0.25);
}

#[test]
fn octave_only_moves_by_octaves() {
    for s in [0.2, 0.8] {
        let o = apply_move(&line(), &minor(), DiceMove::Octave, s, 1).unwrap();
        let before: BTreeSet<(u64, u8)> =
            line().notes.iter().map(|x| (x.start, x.key % 12)).collect();
        let after: BTreeSet<(u64, u8)> = o.notes.iter().map(|x| (x.start, x.key % 12)).collect();
        assert_eq!(before, after, "same pitch classes at the same times");
        assert!(o
            .notes
            .iter()
            .zip(line().notes.iter())
            .all(|(a, b)| a.key.abs_diff(b.key) % 12 == 0));
    }
}

#[test]
fn rhythm_keeps_the_notes_and_changes_the_timing() {
    for seed in 0..30 {
        let o = apply_move(&line(), &minor(), DiceMove::Rhythm, 0.5, seed).unwrap();
        let keys: BTreeSet<u8> = o.notes.iter().map(|x| x.key).collect();
        let orig: BTreeSet<u8> = line().notes.iter().map(|x| x.key).collect();
        assert!(keys.is_subset(&orig), "only the line's own notes");
        let starts: Vec<u64> = o.notes.iter().map(|x| x.start).collect();
        let old: Vec<u64> = line().notes.iter().map(|x| x.start).collect();
        assert_ne!(starts, old);
    }
}

#[test]
fn answer_keeps_the_call_and_resolves_to_the_root() {
    for seed in 0..30 {
        let o = apply_move(&line(), &minor(), DiceMove::Answer, 0.5, seed).unwrap();
        let call = |v: &[Note]| -> Vec<(u8, u64)> {
            v.iter()
                .filter(|x| x.start < BAR / 2)
                .map(|x| (x.key, x.start))
                .collect()
        };
        assert_eq!(call(&line().notes), call(&o.notes));
        let last = o.notes.iter().max_by_key(|x| x.start).unwrap();
        assert_eq!(last.key % 12, 0, "lands on C");
    }
}

#[test]
fn arp_spreads_chords_out() {
    let o = apply_move(&chords(), &minor(), DiceMove::Arp, 0.5, 2).unwrap();
    let mut starts = HashSet::new();
    assert!(
        o.notes.iter().all(|x| starts.insert(x.start)),
        "one note at a time"
    );
    assert!(o.notes.len() >= 12);
}

// ---- through the command ----

fn user() -> Origin {
    Origin::User("t".to_string())
}

fn call(core: &mut Core, cmd: Command) -> Result<Value, String> {
    core.dispatch(cmd, user())
        .map(|ok| ok.value)
        .map_err(|e| e.to_string())
}

fn kit_slot(core: &mut Core) -> (String, String) {
    let t = call(
        core,
        Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: None,
            name: None,
            index: None,
        },
    )
    .unwrap()["track_id"]
        .as_str()
        .unwrap()
        .to_string();
    let r = call(
        core,
        Command::CreatePattern {
            track: t,
            name: Some("Beat".to_string()),
            length_ticks: None,
        },
    )
    .unwrap();
    let pid = r["pattern_id"].as_str().unwrap().to_string();
    let notes: Vec<NewNote> = beat(1)
        .notes
        .iter()
        .map(|x| NewNote {
            key: u64::from(x.key),
            start: x.start,
            len: x.len,
            vel: Some(x.vel),
            detune: None,
        })
        .collect();
    call(
        core,
        Command::AddNotes {
            pattern: pid.clone(),
            notes,
        },
    )
    .unwrap();
    (pid, r["slot_id"].as_str().unwrap().to_string())
}

fn dice(slot: &str, mv: Option<&str>) -> Command {
    Command::Dice {
        slot: slot.to_string(),
        clip: None,
        strength: 0.5,
        seed: Some(7),
        focus: None,
        use_taste: None,
        variation: mv.map(str::to_string),
    }
}

#[test]
fn dice_move_names_the_alternative_and_reports_the_move() {
    let mut core = Core::new();
    let (_, slot) = kit_slot(&mut core);
    let r = call(&mut core, dice(&slot, Some("fill"))).unwrap();
    assert_eq!(r["move"], "fill");
    assert!(r["changed_notes"].as_u64().unwrap() >= 2);
    let pid = r["pattern_id"].as_str().unwrap();
    let p = core
        .query(rdaw_core::Query::GetPattern {
            pattern: pid.to_string(),
        })
        .unwrap();
    assert_eq!(p["pattern"]["name"], "Beat · Fill");
    // A second roll from the Fill keeps one suffix, not two.
    let r2 = call(&mut core, dice(&slot, Some("busier"))).unwrap();
    let p2 = core
        .query(rdaw_core::Query::GetPattern {
            pattern: r2["pattern_id"].as_str().unwrap().to_string(),
        })
        .unwrap();
    assert_eq!(p2["pattern"]["name"], "Beat · Busier");
    let s = call(&mut core, dice(&slot, Some("surprise"))).unwrap();
    assert!(DiceMove::DRUMS.iter().any(|m| m.as_str() == s["move"]));
    let classic = call(&mut core, dice(&slot, None)).unwrap();
    assert!(classic["move"].is_null());
}

#[test]
fn dice_move_errors_list_the_valid_moves() {
    let mut core = Core::new();
    let (_, slot) = kit_slot(&mut core);
    let e = call(&mut core, dice(&slot, Some("arp"))).unwrap_err();
    assert!(
        e.contains("\"fill\"") && e.contains("\"halftime\"") && e.contains("surprise"),
        "{e}"
    );
}
