//! C-127 M6-3 acceptance tests: `dice` — the seeded mutator pipeline as
//! a command (docs/product.md:175, docs/architecture.md:107,126).
//!
//! Done-when: same seed → identical output; 1,000 seeds → all in key /
//! on kit pads, all inside the pattern, none empty; strength 0.1
//! changes fewer notes than 0.9 on average.

use std::collections::{BTreeMap, HashSet};

use rdaw_core::dice::{self, DiceKind, DrumKind, DrumPad, Focus};
use rdaw_core::{Command, Core, NewNote, Note, Origin, Pattern, PatternOrigin, Query};
use serde_json::{json, Value};

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

fn dispatch(core: &mut Core, cmd: Command) -> Value {
    core.dispatch(cmd, user()).expect("command").value
}

fn err(core: &mut Core, cmd: Command) -> String {
    core.dispatch(cmd, user())
        .expect_err("must fail")
        .to_string()
}

fn get_slot(core: &Core, slot: &str) -> Value {
    core.query(Query::GetSlot {
        slot: Some(slot.to_string()),
        clip: None,
    })
    .expect("get_slot")
}

fn add_track(core: &mut Core, preset: Option<&str>) -> String {
    dispatch(
        core,
        Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: preset.map(str::to_string),
            name: None,
            index: None,
        },
    )["track_id"]
        .as_str()
        .expect("track_id")
        .to_string()
}

/// `create_pattern` with defaults; returns `(pattern_id, slot_id)`.
fn create_pattern(core: &mut Core, track: &str) -> (String, String) {
    let r = dispatch(
        core,
        Command::CreatePattern {
            track: track.to_string(),
            name: None,
            length_ticks: None,
        },
    );
    (
        r["pattern_id"].as_str().expect("pattern_id").to_string(),
        r["slot_id"].as_str().expect("slot_id").to_string(),
    )
}

/// A track (`preset` = the starter kit when None) + one-bar pattern +
/// slot, `notes` added. Returns `(track, pattern, slot)`.
fn make_slot(core: &mut Core, preset: Option<&str>, notes: &[NewNote]) -> (String, String, String) {
    let track = add_track(core, preset);
    let (pattern, slot) = create_pattern(core, &track);
    if !notes.is_empty() {
        dispatch(
            core,
            Command::AddNotes {
                pattern: pattern.clone(),
                notes: notes.to_vec(),
            },
        );
    }
    (track, pattern, slot)
}

fn new_note(key: u64, start: u64) -> NewNote {
    NewNote {
        key,
        start,
        len: 240,
        vel: None,
        detune: None,
    }
}

/// Kick/snare/hat hits on starter-kit keys, one bar of 16 steps.
fn drum_new_notes() -> Vec<NewNote> {
    let mut notes = Vec::new();
    for step in [0, 4, 8, 12] {
        notes.push(new_note(36, step * 240)); // kick
    }
    for step in [4, 12] {
        notes.push(new_note(38, step * 240)); // snare
    }
    for step in [0, 2, 4, 6, 8, 10, 12, 14] {
        notes.push(new_note(42, step * 240)); // closed hat
    }
    notes
}

/// In-key hits for a synth/melodic track (default key C minor).
fn melodic_new_notes() -> Vec<NewNote> {
    [60_u64, 63, 65, 67, 70, 72, 63, 67, 60, 65, 70, 74]
        .iter()
        .enumerate()
        .map(|(i, &k)| new_note(k, i as u64 * 240))
        .collect()
}

fn model_note(id: &str, key: u8, start: u64) -> Note {
    Note {
        id: id.to_string(),
        key,
        start,
        len: 240,
        vel: 0.8,
        detune: 0.0,
    }
}

/// The same notes [`drum_new_notes`] writes, as a `Pattern` for the
/// pure `mutate` calls.
fn drum_pattern() -> Pattern {
    let notes: Vec<Note> = drum_new_notes()
        .iter()
        .enumerate()
        .map(|(i, n)| model_note(&format!("n{i}"), n.key as u8, n.start))
        .collect();
    Pattern {
        id: "p".to_string(),
        name: "Drums".to_string(),
        length_ticks: 3840,
        swing: 0.0,
        row_lengths: BTreeMap::new(),
        notes,
        origin: PatternOrigin::Manual,
        performance: Default::default(),
    }
}

/// The same notes [`melodic_new_notes`] writes, as a `Pattern`.
fn melodic_pattern() -> Pattern {
    let notes: Vec<Note> = melodic_new_notes()
        .iter()
        .enumerate()
        .map(|(i, n)| model_note(&format!("n{i}"), n.key as u8, n.start))
        .collect();
    Pattern {
        id: "p".to_string(),
        name: "Lead".to_string(),
        length_ticks: 3840,
        swing: 0.0,
        row_lengths: BTreeMap::new(),
        notes,
        origin: PatternOrigin::Manual,
        performance: Default::default(),
    }
}

/// The starter kit's pads, classified the way `dice_drum_pads` does.
fn starter_pads() -> Vec<DrumPad> {
    vec![
        DrumPad {
            key: 36,
            kind: DrumKind::Kick,
        },
        DrumPad {
            key: 35,
            kind: DrumKind::Kick,
        },
        DrumPad {
            key: 38,
            kind: DrumKind::Snare,
        },
        DrumPad {
            key: 39,
            kind: DrumKind::Clap,
        },
        DrumPad {
            key: 37,
            kind: DrumKind::Perc,
        },
        DrumPad {
            key: 42,
            kind: DrumKind::HatClosed,
        },
        DrumPad {
            key: 46,
            kind: DrumKind::HatOpen,
        },
        DrumPad {
            key: 70,
            kind: DrumKind::Perc,
        },
        DrumPad {
            key: 45,
            kind: DrumKind::Tom,
        },
        DrumPad {
            key: 60,
            kind: DrumKind::Perc,
        },
        DrumPad {
            key: 61,
            kind: DrumKind::Perc,
        },
        DrumPad {
            key: 49,
            kind: DrumKind::Cymbal,
        },
    ]
}

fn drum_kind() -> DiceKind {
    DiceKind::Drums {
        pads: starter_pads(),
    }
}

/// C minor — the default project key.
fn melodic_kind() -> DiceKind {
    DiceKind::Melodic {
        root_pc: 0,
        scale: vec![0, 2, 3, 5, 7, 8, 10],
    }
}

/// `(key, start, len, vel·1000)` — the "identical notes" comparison.
fn sig(notes: &[Note]) -> Vec<(u8, u64, u64, i64)> {
    notes.iter().map(dice::fingerprint).collect()
}

/// Runs `dice` through the command and returns the new pattern's note
/// signatures.
fn command_dice_sig(
    core: &mut Core,
    slot: &str,
    strength: f64,
    seed: Option<u64>,
) -> Vec<(u8, u64, u64, i64)> {
    let v = dispatch(
        core,
        Command::Dice {
            slot: slot.to_string(),
            clip: None,
            strength,
            seed,
            focus: None,
            use_taste: None,
            variation: None,
        },
    );
    let pid = v["pattern_id"].as_str().expect("pattern_id").to_string();
    sig(&core.project().patterns[&pid].notes)
}

/// The M6 done-when invariants: non-empty, every note inside the
/// pattern, `vel` 0–1, no (key, start) duplicates, unique ids.
fn assert_invariants(out: &[Note], len: u64, ctx: &str) {
    assert!(!out.is_empty(), "{ctx}: empty output");
    let mut spots = HashSet::new();
    let mut ids = HashSet::new();
    for n in out {
        assert!(n.start < len, "{ctx}: start {} ≥ len {len}", n.start);
        assert!(
            n.len >= 1 && n.start + n.len <= len,
            "{ctx}: note {}..{} past len {len}",
            n.start,
            n.start + n.len
        );
        assert!((0.0..=1.0).contains(&n.vel), "{ctx}: vel {}", n.vel);
        assert!(
            spots.insert((n.key, n.start)),
            "{ctx}: duplicate key {} @ {}",
            n.key,
            n.start
        );
        assert!(ids.insert(n.id.clone()), "{ctx}: duplicate id {}", n.id);
    }
}

#[test]
fn dice_same_seed_identical() {
    // Pure mutate: drums and melodic, every focus, called twice.
    let focuses = [Focus::All, Focus::Rhythm, Focus::Pitch, Focus::Velocity];
    for focus in focuses {
        let pat = drum_pattern();
        let kind = drum_kind();
        let a = sig(&dice::mutate(&pat, &kind, 0.6, 7, focus));
        let b = sig(&dice::mutate(&pat, &kind, 0.6, 7, focus));
        assert_eq!(a, b, "drums focus {focus:?}");
        let pat = melodic_pattern();
        let kind = melodic_kind();
        let a = sig(&dice::mutate(&pat, &kind, 0.6, 7, focus));
        let b = sig(&dice::mutate(&pat, &kind, 0.6, 7, focus));
        assert_eq!(a, b, "melodic focus {focus:?}");
    }

    // Two dice calls with the same seed on equal sources, through the
    // command — kit (drums) and synth (melodic) paths.
    for preset in [None, Some("synth_basic")] {
        let mut a = Core::new_empty();
        let mut b = Core::new_empty();
        let notes = if preset.is_some() {
            melodic_new_notes()
        } else {
            drum_new_notes()
        };
        let (_t, _p, sa) = make_slot(&mut a, preset, &notes);
        let (_t, _p, sb) = make_slot(&mut b, preset, &notes);
        let na = command_dice_sig(&mut a, &sa, 0.6, Some(7));
        let nb = command_dice_sig(&mut b, &sb, 0.6, Some(7));
        assert_eq!(na, nb, "preset {preset:?}");
    }
}

#[test]
fn dice_1000_seeds_in_key_inside_pattern_non_empty() {
    let focuses = [Focus::All, Focus::Rhythm, Focus::Pitch, Focus::Velocity];
    // Melodic: every note's pitch class stays in the project key.
    let pat = melodic_pattern();
    let kind = melodic_kind();
    let scale = [0_u8, 2, 3, 5, 7, 8, 10];
    for seed in 0..1000_u64 {
        let strength = (seed % 11) as f64 / 10.0;
        let focus = focuses[(seed % 4) as usize];
        let out = dice::mutate(&pat, &kind, strength, seed, focus);
        let ctx = format!("seed {seed} strength {strength} focus {focus:?}");
        assert_invariants(&out, pat.length_ticks, &ctx);
        for n in &out {
            assert!(
                scale.contains(&(n.key % 12)),
                "{ctx}: key {} out of C minor",
                n.key
            );
        }
    }

    // Drums: every key stays a pad key.
    let pat = drum_pattern();
    let kind = drum_kind();
    let pad_keys: HashSet<u8> = starter_pads().iter().map(|p| p.key).collect();
    for seed in 0..1000_u64 {
        let strength = (seed % 11) as f64 / 10.0;
        let focus = focuses[(seed % 4) as usize];
        let out = dice::mutate(&pat, &kind, strength, seed, focus);
        let ctx = format!("seed {seed} strength {strength} focus {focus:?}");
        assert_invariants(&out, pat.length_ticks, &ctx);
        for n in &out {
            assert!(pad_keys.contains(&n.key), "{ctx}: key {} not a pad", n.key);
        }
    }

    // A handful through the command — the invariants hold on the real
    // dispatch path too (drum kit + synth).
    let mut core = Core::new_empty();
    let (_t, _p, slot) = make_slot(&mut core, None, &drum_new_notes());
    let (_t2, _p2, mslot) = make_slot(&mut core, Some("synth_basic"), &melodic_new_notes());
    for (slot_id, seed) in [
        (slot.as_str(), 3_u64),
        (mslot.as_str(), 42),
        (slot.as_str(), 777),
    ] {
        let v = dispatch(
            &mut core,
            Command::Dice {
                slot: slot_id.to_string(),
                clip: None,
                strength: 0.9,
                seed: Some(seed),
                focus: None,
                use_taste: None,
                variation: None,
            },
        );
        let pid = v["pattern_id"].as_str().expect("pattern_id").to_string();
        let pat = core.project().patterns[&pid].clone();
        assert_invariants(
            &pat.notes,
            pat.length_ticks,
            &format!("command seed {seed}"),
        );
    }
}

#[test]
fn dice_strength_low_changes_fewer_notes_on_average() {
    // The strength monotonicity holds for melodic sources and for
    // kit pads alike — average over both pattern kinds.
    for (pat, kind, tag) in [
        (melodic_pattern(), melodic_kind(), "melodic"),
        (drum_pattern(), drum_kind(), "drums"),
    ] {
        let mean_changed = |strength: f64| -> f64 {
            (0..200_u64)
                .map(|seed| {
                    dice::changed_notes(
                        &pat.notes,
                        &dice::mutate(&pat, &kind, strength, seed, Focus::All),
                    ) as f64
                })
                .sum::<f64>()
                / 200.0
        };
        let low = mean_changed(0.1);
        let high = mean_changed(0.9);
        assert!(
            low < high,
            "{tag}: strength 0.1 changed {low} notes on average, 0.9 changed {high}"
        );
    }
}

#[test]
fn dice_adds_active_alternative_with_dice_origin() {
    let mut core = Core::new_empty();
    let (_t, pid0, slot) = make_slot(&mut core, None, &drum_new_notes());
    let before = get_slot(&core, &slot);

    let v = dispatch(
        &mut core,
        Command::Dice {
            slot: slot.clone(),
            clip: None,
            strength: 0.7,
            seed: Some(99),
            focus: None,
            use_taste: None,
            variation: None,
        },
    );
    let pid = v["pattern_id"].as_str().expect("pattern_id").to_string();
    assert_eq!(v["index"], json!(1));
    assert_eq!(v["seed"], json!(99));
    assert!(
        v["changed_notes"].as_u64().expect("changed_notes") >= 1,
        "strength 0.7 changed nothing: {v}"
    );

    let s = get_slot(&core, &slot);
    assert_eq!(s["active"], json!(1));
    assert_eq!(s["variants"].as_array().expect("variants").len(), 2);
    let o = &s["variants"][1]["origin"];
    assert_eq!(o["type"], json!("dice"));
    assert_eq!(o["parent"], json!(pid0));
    assert_eq!(o["seed"], json!(99));
    assert_eq!(o["strength"], json!(0.7));
    assert_eq!(o["focus"], json!("all"));

    // The materialized pattern carries the same origin.
    match &core.project().patterns[&pid].origin {
        PatternOrigin::Dice {
            parent,
            seed,
            strength,
            focus,
        } => {
            assert_eq!(parent, &pid0);
            assert_eq!(*seed, 99);
            assert_eq!(*strength, 0.7);
            assert_eq!(focus, "all");
        }
        other => panic!("expected a dice origin, got {other:?}"),
    }

    // One undo step removes the whole alternative.
    dispatch(&mut core, Command::Undo {});
    assert_eq!(get_slot(&core, &slot), before, "dice undo");

    // An omitted seed derives one and returns it; focus is stored.
    let v = dispatch(
        &mut core,
        Command::Dice {
            slot: slot.clone(),
            clip: None,
            strength: 0.5,
            seed: None,
            focus: Some("rhythm".to_string()),
            use_taste: None,
            variation: None,
        },
    );
    let derived = v["seed"].as_u64().expect("derived seed");
    let pid2 = v["pattern_id"].as_str().expect("pattern_id").to_string();
    match &core.project().patterns[&pid2].origin {
        PatternOrigin::Dice { seed, focus, .. } => {
            assert_eq!(*seed, derived);
            assert_eq!(focus, "rhythm");
        }
        other => panic!("expected a dice origin, got {other:?}"),
    }
}

#[test]
fn dice_errors_are_fixable() {
    let mut core = Core::new_empty();
    let (_t, _p, slot) = make_slot(&mut core, None, &drum_new_notes());
    let dice = |slot: &str, strength: f64, focus: Option<&str>| Command::Dice {
        slot: slot.to_string(),
        clip: None,
        strength,
        seed: None,
        focus: focus.map(str::to_string),
        use_taste: None,
        variation: None,
    };

    // Bad strength states the valid range.
    for strength in [-0.5, 1.5] {
        let e = err(&mut core, dice(&slot, strength, None));
        assert!(e.contains("0 and 1"), "states the range: {e}");
    }

    // An active pattern with no notes tells the caller how to add some.
    let (_t2, _p2, empty_slot) = make_slot(&mut core, None, &[]);
    let e = err(&mut core, dice(&empty_slot, 0.5, None));
    assert!(e.contains("add notes first"), "points at the fix: {e}");

    // Bad focus lists the four values.
    let e = err(&mut core, dice(&slot, 0.5, Some("wild")));
    for f in ["rhythm", "pitch", "velocity", "all"] {
        assert!(e.contains(f), "lists focus {f}: {e}");
    }

    // Unknown slot lists the valid slot ids.
    let e = err(&mut core, dice("ghost", 0.5, None));
    assert!(e.contains(&slot), "lists the valid slot: {e}");
}

// ── M14-4: the swing mutator ────────────────────────────────────────

#[test]
fn dice_rhythm_focus_varies_swing() {
    let pat = drum_pattern(); // swing 0.0
    let kind = drum_kind();
    let no_pull = dice::TastePull::default();
    let mut rhythm_changed = false;
    let mut all_changed = false;
    for seed in 0..64_u64 {
        for (focus, flag) in [
            (Focus::Rhythm, &mut rhythm_changed),
            (Focus::All, &mut all_changed),
        ] {
            let out = dice::mutate_full(&pat, &kind, 0.7, seed, focus, no_pull);
            assert!(
                out.swing.is_finite() && (0.0..=0.75).contains(&out.swing),
                "seed {seed} focus {focus:?}: swing {}",
                out.swing
            );
            // The swing draw comes last off the same stream — the notes
            // are identical to a plain `mutate` on the same inputs.
            assert_eq!(
                sig(&dice::mutate(&pat, &kind, 0.7, seed, focus)),
                sig(&out.notes),
                "seed {seed} focus {focus:?}: notes differ from mutate"
            );
            if (out.swing - pat.swing).abs() > 1e-9 {
                *flag = true;
            }
        }
        // Pitch/velocity never touch swing.
        for focus in [Focus::Pitch, Focus::Velocity] {
            let out = dice::mutate_full(&pat, &kind, 0.7, seed, focus, no_pull);
            assert_eq!(
                out.swing, pat.swing,
                "seed {seed} focus {focus:?} changed swing"
            );
        }
        // Strength 0 never touches swing either.
        let out = dice::mutate_full(&pat, &kind, 0.0, seed, Focus::All, no_pull);
        assert_eq!(out.swing, pat.swing, "seed {seed} strength 0 changed swing");
    }
    assert!(rhythm_changed, "no seed varied swing under rhythm focus");
    assert!(all_changed, "no seed varied swing under all focus");

    // Through the command the new swing lands on the new pattern.
    let mut core = Core::new_empty();
    let (_t, pid0, slot) = make_slot(&mut core, None, &drum_new_notes());
    let mut wrote_swing = false;
    for seed in 0..64_u64 {
        let v = dispatch(
            &mut core,
            Command::Dice {
                slot: slot.clone(),
                clip: None,
                strength: 0.7,
                seed: Some(seed),
                focus: Some("rhythm".to_string()),
                use_taste: None,
                variation: None,
            },
        );
        let pid = v["pattern_id"].as_str().expect("pattern_id").to_string();
        let new_swing = core.project().patterns[&pid].swing;
        if (new_swing - core.project().patterns[&pid0].swing).abs() > 1e-9 {
            wrote_swing = true;
        }
        dispatch(&mut core, Command::Undo {});
        if wrote_swing {
            break;
        }
    }
    assert!(wrote_swing, "no command roll wrote a new swing");
}

fn place(core: &mut Core, track: &str, slot: &str, start: u64, len: u64) -> String {
    dispatch(
        core,
        Command::AddPatternClip {
            track: track.into(),
            slot: Some(slot.into()),
            pattern: None,
            start,
            len: Some(len),
        },
    )["clip_id"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn clip_roll(slot: &str, clip: &str, strength: f64, seed: u64) -> Command {
    Command::Dice {
        slot: slot.into(),
        clip: Some(clip.into()),
        strength,
        seed: Some(seed),
        focus: None,
        use_taste: None,
        variation: None,
    }
}

#[test]
fn clip_dice_answers_the_selected_linked_placement_and_undoes_once() {
    use rdaw_core::BAR_TICKS;

    let mut core = Core::new_empty();
    dispatch(
        &mut core,
        Command::SetKey {
            root: "C".into(),
            scale: "major".into(),
        },
    );
    let (lead, pattern, slot) = make_slot(
        &mut core,
        Some("synth_basic"),
        &[new_note(60, 0), new_note(62, 960), new_note(64, 1920)],
    );
    let first = place(&mut core, &lead, &slot, 0, BAR_TICKS);
    let second = place(&mut core, &lead, &slot, BAR_TICKS, BAR_TICKS);

    let (backing, _, backing_slot) = make_slot(
        &mut core,
        Some("synth_basic"),
        &[NewNote {
            len: BAR_TICKS / 2,
            ..new_note(55, 0)
        }],
    );
    // The first clip's answer hears G from the repeated half-bar pattern.
    let backing_pattern = core.project().slots[&backing_slot].variants[0].clone();
    dispatch(
        &mut core,
        Command::SetPatternLength {
            pattern: backing_pattern,
            length_ticks: BAR_TICKS / 2,
            resize_clips: None,
        },
    );
    place(&mut core, &backing, &backing_slot, 0, BAR_TICKS);

    let (backing, _, backing_slot) = make_slot(
        &mut core,
        Some("synth_basic"),
        &[NewNote {
            len: BAR_TICKS,
            ..new_note(53, 0)
        }],
    );
    place(&mut core, &backing, &backing_slot, BAR_TICKS, BAR_TICKS);
    let (muted, _, muted_slot) = make_slot(
        &mut core,
        Some("synth_basic"),
        &[NewNote {
            len: BAR_TICKS,
            ..new_note(55, 0)
        }],
    );
    place(&mut core, &muted, &muted_slot, BAR_TICKS, BAR_TICKS);
    dispatch(
        &mut core,
        Command::SetTrackMute {
            track: muted,
            mute: true,
        },
    );

    let before = core.project().clone();
    let source = sig(&before.patterns[&pattern].notes);
    let mut second_answer = None;
    for (clip, pc) in [(&first, 7), (&second, 5), (&second, 5)] {
        let result = dispatch(&mut core, clip_roll(&slot, clip, 0.5, 42));
        let pid = result["pattern_id"].as_str().unwrap();
        let after = core.project();
        let out = sig(&after.patterns[pid].notes);
        assert_eq!(&out[..source.len()], source.as_slice());
        assert_eq!(out.len(), source.len() + 1);
        let answer = *out.last().unwrap();
        assert_eq!(answer.0 % 12, pc);
        if clip == &second {
            assert_eq!(*second_answer.get_or_insert(answer), answer);
        }
        assert_eq!(after.slots[&slot].variants, [pattern.as_str(), pid]);
        assert_eq!(after.slots[&slot].active, 1);
        for clip in [&first, &second] {
            let stack = core
                .query(Query::GetSlot {
                    slot: None,
                    clip: Some(clip.clone()),
                })
                .unwrap();
            assert_eq!(stack["active"], json!(1));
        }
        dispatch(&mut core, Command::Undo {});
        assert_eq!(core.project().slots[&slot], before.slots[&slot]);
        assert!(!core.project().patterns.contains_key(pid));
    }
}

#[test]
fn clip_dice_drums_keep_the_original_hits_and_swing() {
    let mut core = Core::new_empty();
    let (track, pattern, slot) = make_slot(&mut core, None, &drum_new_notes());
    dispatch(
        &mut core,
        Command::SetSwing {
            pattern: pattern.clone(),
            amount: 0.4,
        },
    );
    let clip = place(&mut core, &track, &slot, 0, rdaw_core::BAR_TICKS);
    let source = core.project().patterns[&pattern].clone();
    for (strength, count) in [(0.1, 1), (0.9, 3), (0.9, 3)] {
        let result = dispatch(&mut core, clip_roll(&slot, &clip, strength, 19));
        let after = core.project();
        let out = &after.patterns[result["pattern_id"].as_str().unwrap()];
        assert_invariants(&out.notes, out.length_ticks, "clip dice drum fill");
        let before: HashSet<_> = sig(&source.notes).into_iter().collect();
        let actual: HashSet<_> = sig(&out.notes).into_iter().collect();
        assert!(before.is_subset(&actual));
        assert_eq!(actual.len() - before.len(), count);
        assert!(actual.difference(&before).all(|hit| hit.1 >= 2880));
        assert_eq!(out.swing, source.swing);
        dispatch(&mut core, Command::Undo {});
    }
}
