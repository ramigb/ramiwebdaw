//! C-200 M10-4 acceptance tests: `fill_from_curve` — the section×
//! energy arrangement always lands in a NEW branch (live doc
//! untouched), high-energy sections activate more roles than low
//! ones, errors name the command that fixes them, and a seed makes
//! the plan deterministic (docs/milestones.md M10 done-when,
//! docs/architecture.md §3.5).

use rdaw_core::{
    Clip, Command, Core, CoreError, DispatchOk, EnergyPoint, Origin, Project, Query, Section,
    BAR_TICKS,
};
use serde_json::{json, Value};

fn user() -> Origin {
    Origin::User("test".to_string())
}

fn dispatch(core: &mut Core, cmd: Command) -> Result<DispatchOk, CoreError> {
    core.dispatch(cmd, user())
}

fn ok(core: &mut Core, cmd: Command) -> Value {
    dispatch(core, cmd).expect("command").value
}

fn err(core: &mut Core, cmd: Command) -> String {
    dispatch(core, cmd).expect_err("must fail").to_string()
}

fn context(core: &Core) -> Value {
    core.query(Query::GetContext { full: Some(true) })
        .expect("get_context")
}

fn branches(core: &mut Core) -> Value {
    ok(core, Command::ListBranches {})
}

/// One track with `role`, a 1-bar pattern and a clip at bar 1 — the
/// fixture unit every fill test builds on.
fn add_track_with_role(core: &mut Core, role: &str) -> String {
    let track = ok(
        core,
        Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: None,
            name: Some(role.to_string()),
            index: None,
        },
    )["track_id"]
        .as_str()
        .expect("track_id")
        .to_string();
    ok(
        core,
        Command::SetTrackRole {
            track: track.clone(),
            role: role.to_string(),
        },
    );
    let pat = ok(
        core,
        Command::CreatePattern {
            track: track.clone(),
            name: None,
            length_ticks: None,
        },
    );
    ok(
        core,
        Command::AddPatternClip {
            track: track.clone(),
            slot: Some(pat["slot_id"].as_str().expect("slot_id").to_string()),
            pattern: None,
            start: 0,
            len: Some(BAR_TICKS),
        },
    );
    track
}

/// One track per ladder rung (drums → fx), each with a bar-1 clip.
/// Returns track ids in ladder order (which is also arrange order).
fn five_role_tracks(core: &mut Core) -> Vec<String> {
    ["drums", "bass", "chords", "lead", "fx"]
        .iter()
        .map(|r| add_track_with_role(core, r))
        .collect()
}

/// The classic shape: quiet Intro/Outro around a loud Hook —
/// sections over bars 1–4 / 5–8 / 9–12 and an energy curve whose
/// per-section means are ≈0.1 / ≈0.95 / ≈0.1 (the curve is linear
/// between breakpoints, so the steps sit one tick inside each edge).
fn shape(core: &mut Core) {
    for (name, start, end) in [
        ("Intro", 0u64, 4 * BAR_TICKS),
        ("Hook", 4 * BAR_TICKS, 8 * BAR_TICKS),
        ("Outro", 8 * BAR_TICKS, 12 * BAR_TICKS),
    ] {
        ok(
            core,
            Command::AddSection {
                name: name.to_string(),
                start,
                end,
            },
        );
    }
    ok(
        core,
        Command::SetEnergyPoints {
            points: vec![
                EnergyPoint {
                    tick: 0,
                    value: 0.1,
                },
                EnergyPoint {
                    tick: 4 * BAR_TICKS - 1,
                    value: 0.1,
                },
                EnergyPoint {
                    tick: 4 * BAR_TICKS,
                    value: 0.95,
                },
                EnergyPoint {
                    tick: 8 * BAR_TICKS - 1,
                    value: 0.95,
                },
                EnergyPoint {
                    tick: 8 * BAR_TICKS,
                    value: 0.1,
                },
            ],
        },
    );
}

fn section<'p>(project: &'p Project, name: &str) -> &'p Section {
    project
        .sections
        .iter()
        .find(|s| s.name == name)
        .expect("section exists")
}

fn clip_id(c: &Clip) -> &str {
    match c {
        Clip::PatternClip { id, .. } | Clip::AudioClip { id, .. } => id,
    }
}

fn clip_pos_muted(c: &Clip) -> (u64, u64, bool) {
    match c {
        Clip::PatternClip {
            start, len, muted, ..
        }
        | Clip::AudioClip {
            start, len, muted, ..
        } => (*start, *len, *muted),
    }
}

/// Track ids with ≥1 unmuted clip OVERLAPPING `start..end`
/// (`clip_start < end && clip_end > start`) — the "sounding" set a
/// listener hears over that range.
fn sounding(project: &Project, start: u64, end: u64) -> Vec<String> {
    project
        .tracks
        .iter()
        .filter(|t| {
            t.clips.iter().any(|c| {
                let (cs, cl, muted) = clip_pos_muted(c);
                cs < end && cs.saturating_add(cl) > start && !muted
            })
        })
        .map(|t| t.id.clone())
        .collect()
}

/// M10 done-when: "high-energy sections have more active roles than
/// low ones". The loud Hook activates all five ladder rungs while the
/// quiet Intro/Outro keep only drums — verified both in the returned
/// plan and in the branch's materialized clips.
#[test]
fn fill_high_energy_sections_have_more_active_roles() {
    let mut core = Core::new_empty();
    let tracks = five_role_tracks(&mut core);
    let drums = tracks[0].clone();
    let bass = tracks[1].clone();
    shape(&mut core);

    let r = ok(
        &mut core,
        Command::FillFromCurve {
            seed: None,
            name: None,
        },
    );
    let branch = r["branch_id"].as_str().expect("branch_id").to_string();
    assert_eq!(r["name"], json!("fill-1"));
    let sections = r["sections"].as_array().expect("sections");
    assert_eq!(sections.len(), 3);
    let report = |name: &str| {
        sections
            .iter()
            .find(|s| s["name"] == json!(name))
            .unwrap_or_else(|| panic!("report has {name}"))
    };
    assert_eq!(
        report("Hook")["active_roles"],
        json!(["drums", "bass", "chords", "lead", "fx"])
    );
    assert_eq!(report("Intro")["active_roles"], json!(["drums"]));
    assert_eq!(report("Outro")["active_roles"], json!(["drums"]));

    // Nothing changed yet — the arrangement lives in the new branch.
    ok(&mut core, Command::SwitchBranch { branch });
    let project = core.project();
    let count = |name: &str| {
        let s = section(&project, name);
        sounding(&project, s.start, s.end).len()
    };
    let (intro, hook, outro) = (count("Intro"), count("Hook"), count("Outro"));
    assert!(hook > intro, "hook {hook} should out-active intro {intro}");
    assert!(hook > outro, "hook {hook} should out-active outro {outro}");

    // The ladder's first rung is the last one standing in quiet
    // sections — and it alone.
    for name in ["Intro", "Outro"] {
        let s = section(&project, name);
        assert_eq!(
            sounding(&project, s.start, s.end),
            vec![drums.clone()],
            "{name} should have only drums sounding"
        );
    }

    // The quiet sections' thinness is a mute, not a delete: bass's
    // bar-1 clip is still there, muted.
    let bass_track = project.tracks.iter().find(|t| t.id == bass).unwrap();
    assert!(
        bass_track
            .clips
            .iter()
            .any(|c| clip_pos_muted(c) == (0, BAR_TICKS, true)),
        "bass clip should be muted, not removed: {:?}",
        bass_track.clips
    );

    // The hook's extra parts are real clips tiled across the section:
    // 4 one-bar copies, first starting exactly at the section start.
    let hook = section(&project, "Hook");
    for t in &project.tracks {
        let starts: Vec<u64> = t
            .clips
            .iter()
            .filter_map(|c| {
                let (st, _, m) = clip_pos_muted(c);
                (hook.start <= st && st < hook.end && !m).then_some(st)
            })
            .collect();
        assert_eq!(
            starts.len(),
            4,
            "track {} should tile 4 one-bar clips across the 4-bar hook: {:?}",
            t.id,
            t.clips
        );
        assert_eq!(starts.iter().min(), Some(&hook.start));
    }
}

/// M10 done-when: "it always goes in a new branch". The live doc's
/// version and `get_context` are byte-identical after the call, the
/// branch list grew by exactly one, and repeat calls keep minting
/// fresh branches with auto names.
#[test]
fn fill_always_creates_a_new_branch() {
    let mut core = Core::new_empty();
    five_role_tracks(&mut core);
    shape(&mut core);

    let version_before = core.doc().version();
    let context_before = context(&core);
    let count_before = branches(&mut core)["branches"]
        .as_array()
        .expect("branches")
        .len();

    let d1 = dispatch(
        &mut core,
        Command::FillFromCurve {
            seed: None,
            name: None,
        },
    )
    .expect("first fill");
    assert!(!d1.changed, "fill writes no ops on the live doc");
    assert_eq!(core.doc().version(), version_before, "live doc untouched");
    assert_eq!(context(&core), context_before, "get_context unchanged");
    assert_eq!(context(&core)["branch"]["id"], json!("main"));
    assert_eq!(
        branches(&mut core)["branches"]
            .as_array()
            .expect("branches")
            .len(),
        count_before + 1
    );

    // A second fill makes a SECOND branch — never reuses or switches.
    let d2 = dispatch(
        &mut core,
        Command::FillFromCurve {
            seed: None,
            name: None,
        },
    )
    .expect("second fill");
    let b1 = d1.value["branch_id"].as_str().expect("branch_id");
    let b2 = d2.value["branch_id"].as_str().expect("branch_id");
    assert_ne!(b1, b2);
    assert_eq!(d1.value["name"], json!("fill-1"));
    assert_eq!(d2.value["name"], json!("fill-2"));
    assert_eq!(context(&core)["branch"]["id"], json!("main"));
    assert_eq!(core.doc().version(), version_before);
}

/// Errors an LLM can fix: each missing prerequisite names the command
/// that provides it, and a taken branch name lists the existing names.
#[test]
fn fill_errors_are_llm_fixable() {
    let mut core = Core::new_empty();

    let e = err(
        &mut core,
        Command::FillFromCurve {
            seed: None,
            name: None,
        },
    );
    assert!(e.contains("add_section"), "no sections: {e}");

    ok(
        &mut core,
        Command::AddSection {
            name: "Intro".to_string(),
            start: 0,
            end: 4 * BAR_TICKS,
        },
    );
    let e = err(
        &mut core,
        Command::FillFromCurve {
            seed: None,
            name: None,
        },
    );
    assert!(e.contains("set_energy_points"), "no energy: {e}");

    ok(
        &mut core,
        Command::SetEnergyPoints {
            points: vec![EnergyPoint {
                tick: 0,
                value: 0.5,
            }],
        },
    );
    let e = err(
        &mut core,
        Command::FillFromCurve {
            seed: None,
            name: None,
        },
    );
    assert!(e.contains("add_pattern_clip"), "no clips: {e}");

    // A track without clips changes nothing — the fill needs clips.
    ok(
        &mut core,
        Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: None,
            name: None,
            index: None,
        },
    );
    let e = err(
        &mut core,
        Command::FillFromCurve {
            seed: None,
            name: None,
        },
    );
    assert!(e.contains("add_pattern_clip"), "track without clips: {e}");

    // With material in place a fill succeeds; reusing its name errors
    // and lists the existing branch names.
    five_role_tracks(&mut core);
    let named = dispatch(
        &mut core,
        Command::FillFromCurve {
            seed: None,
            name: Some("hooked".to_string()),
        },
    )
    .expect("named fill");
    assert_eq!(named.value["name"], json!("hooked"));
    let e = err(
        &mut core,
        Command::FillFromCurve {
            seed: None,
            name: Some("hooked".to_string()),
        },
    );
    assert!(e.contains("already exists"), "{e}");
    assert!(e.contains("hooked"), "lists existing names: {e}");
    assert!(e.contains("main"), "lists existing names: {e}");
}

/// Same seed + same project → the same plan, reported in
/// `sections[].active_tracks`. A second drums track makes same-role
/// rotation real — the seed decides which of the two leads.
#[test]
fn fill_is_deterministic_for_a_seed() {
    let mut core = Core::new_empty();
    let mut drum_ids = five_role_tracks(&mut core);
    drum_ids.truncate(1);
    drum_ids.push(add_track_with_role(&mut core, "drums"));
    shape(&mut core);

    let r1 = ok(
        &mut core,
        Command::FillFromCurve {
            seed: Some(42),
            name: None,
        },
    );
    let r2 = ok(
        &mut core,
        Command::FillFromCurve {
            seed: Some(42),
            name: None,
        },
    );
    assert_ne!(r1["branch_id"], r2["branch_id"]);
    assert_eq!(
        r1["sections"], r2["sections"],
        "same seed → same active_tracks per section"
    );

    // Rotation stays inside the role group: whichever drums track
    // leads, the per-section roles are identical and Intro's one
    // active track is always a drums one.
    let sections = r1["sections"].as_array().expect("sections");
    assert_eq!(sections[0]["active_roles"], json!(["drums"]));
    assert_eq!(
        sections[1]["active_roles"],
        json!(["drums", "drums", "bass", "chords", "lead", "fx"])
    );
    let lead = sections[0]["active_tracks"][0].as_str().expect("track id");
    assert!(
        drum_ids.iter().any(|id| id == lead),
        "the intro leader must be one of the drums tracks: {lead}"
    );
}

/// C-215 (critic M10 high): a gigantic section must fail BEFORE the
/// branch fork — `invalid_args` naming the section, its bar length and
/// the 4096-tile cap, suggesting `update_section` — and must leave no
/// branch behind (the old code forked first, then looped one `Clip`
/// per tile until OOM). The section spans [0, i64::MAX), so the
/// track's only clip starts AT i64::MAX — `add_pattern_clip`'s own
/// upper bound — i.e. NOT inside the section, forcing a tile plan.
#[test]
fn fill_rejects_huge_section_without_oom() {
    let mut core = Core::new_empty();
    let track = ok(
        &mut core,
        Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: None,
            name: None,
            index: None,
        },
    )["track_id"]
        .as_str()
        .expect("track_id")
        .to_string();
    let pat = ok(
        &mut core,
        Command::CreatePattern {
            track: track.clone(),
            name: None,
            length_ticks: None,
        },
    );
    ok(
        &mut core,
        Command::AddPatternClip {
            track: track.clone(),
            slot: Some(pat["slot_id"].as_str().expect("slot_id").to_string()),
            pattern: None,
            start: i64::MAX as u64,
            len: Some(BAR_TICKS),
        },
    );
    let section_id = ok(
        &mut core,
        Command::AddSection {
            name: "Huge".to_string(),
            start: 0,
            end: i64::MAX as u64,
        },
    )["section_id"]
        .as_str()
        .expect("section_id")
        .to_string();
    ok(
        &mut core,
        Command::SetEnergyPoints {
            points: vec![EnergyPoint {
                tick: 0,
                value: 1.0,
            }],
        },
    );

    let branches_before = branches(&mut core)["branches"]
        .as_array()
        .expect("branches")
        .len();
    let e = err(
        &mut core,
        Command::FillFromCurve {
            seed: None,
            name: None,
        },
    );
    assert!(e.contains("update_section"), "names the fix: {e}");
    assert!(e.contains(&section_id), "names the section id: {e}");
    assert!(e.contains("Huge"), "names the section: {e}");
    assert!(e.contains("4096"), "names the tile limit: {e}");
    assert_eq!(
        branches(&mut core)["branches"]
            .as_array()
            .expect("branches")
            .len(),
        branches_before,
        "a rejected fill must not create a branch"
    );
}

/// C-215 boundary: a section needing EXACTLY the 4096-tile cap still
/// fills (the check is `>`, not `>=`) — one track, a clip at bar 1,
/// and a 4096-bar section starting at bar 2 so the clip tiles it.
#[test]
fn fill_at_cap_boundary_ok() {
    let mut core = Core::new_empty();
    let track = add_track_with_role(&mut core, "drums");
    ok(
        &mut core,
        Command::AddSection {
            name: "Cap".to_string(),
            start: BAR_TICKS,
            end: BAR_TICKS + 4096 * BAR_TICKS,
        },
    );
    ok(
        &mut core,
        Command::SetEnergyPoints {
            points: vec![EnergyPoint {
                tick: 0,
                value: 1.0,
            }],
        },
    );

    let r = ok(
        &mut core,
        Command::FillFromCurve {
            seed: None,
            name: None,
        },
    );
    assert_eq!(r["sections"][0]["active_tracks"], json!([track.clone()]));
    let branch = r["branch_id"].as_str().expect("branch_id").to_string();
    ok(&mut core, Command::SwitchBranch { branch });
    let project = core.project();
    let s = section(&project, "Cap");
    let t = project
        .tracks
        .iter()
        .find(|t| t.id == track)
        .expect("track");
    let tiles = t
        .clips
        .iter()
        .filter(|c| {
            let (st, _, m) = clip_pos_muted(c);
            s.start <= st && st < s.end && !m
        })
        .count();
    assert_eq!(tiles, 4096, "the section should be fully tiled");
}

/// C-221 (critic M10): the 4096-tile cap is on the RUNNING total —
/// two sections that each fit under it can cross it together. The
/// error must count per section AND cumulatively (each section's
/// share named), and any suggested `end` must lie inside the
/// section — never the section's own end or beyond (an impossible
/// fix). A rejected fill creates no branch.
#[test]
fn fill_cap_error_is_cumulative_and_truthful() {
    let mut core = Core::new_empty();
    let track = ok(
        &mut core,
        Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: None,
            name: None,
            index: None,
        },
    )["track_id"]
        .as_str()
        .expect("track_id")
        .to_string();
    let pat = ok(
        &mut core,
        Command::CreatePattern {
            track: track.clone(),
            name: None,
            length_ticks: None,
        },
    );
    // The clip starts AFTER both sections so each one has to be
    // tiled: 2100 + 2100 = 4200 tiles > the 4096 cap.
    ok(
        &mut core,
        Command::AddPatternClip {
            track: track.clone(),
            slot: Some(pat["slot_id"].as_str().expect("slot_id").to_string()),
            pattern: None,
            start: 4200 * BAR_TICKS,
            len: Some(BAR_TICKS),
        },
    );
    ok(
        &mut core,
        Command::AddSection {
            name: "First".to_string(),
            start: 0,
            end: 2100 * BAR_TICKS,
        },
    );
    ok(
        &mut core,
        Command::AddSection {
            name: "Second".to_string(),
            start: 2100 * BAR_TICKS,
            end: 4200 * BAR_TICKS,
        },
    );
    ok(
        &mut core,
        Command::SetEnergyPoints {
            points: vec![EnergyPoint {
                tick: 0,
                value: 1.0,
            }],
        },
    );

    let branches_before = branches(&mut core)["branches"]
        .as_array()
        .expect("branches")
        .len();
    let e = dispatch(
        &mut core,
        Command::FillFromCurve {
            seed: None,
            name: None,
        },
    )
    .expect_err("4200 tiles must fail");
    assert_eq!(e.code, "invalid_args", "{e}");
    let e = e.message;
    // The cumulative total and each section's share are named.
    assert!(e.contains("4200"), "names the cumulative total: {e}");
    assert!(e.contains("4096"), "names the limit: {e}");
    assert!(
        e.contains("\"First\" 2100") && e.contains("\"Second\" 2100"),
        "names the per-section running total: {e}"
    );
    // The suggested end (2100 bars + 16 bars) is inside "Second" — a
    // real fix. The message must not propose the section's own end
    // or anything beyond it.
    let short_end = 2100 * BAR_TICKS + 16 * BAR_TICKS;
    assert!(short_end < 4200 * BAR_TICKS);
    assert!(
        e.contains(&format!("\"end\":{short_end}")),
        "suggests a real, inside-the-section end: {e}"
    );
    assert!(
        !e.contains(&(4200 * BAR_TICKS).to_string()),
        "no impossible end: {e}"
    );
    assert_eq!(
        branches(&mut core)["branches"]
            .as_array()
            .expect("branches")
            .len(),
        branches_before,
        "a rejected fill must not create a branch"
    );
}

/// C-216 (critic M10): a clip spanning a section edge used to be
/// judged only by where it STARTS — it could sound through a muted
/// section, or get a tile copy laid over it in the next one. The fill
/// now splits it at every edge inside the new branch: an 8-bar fx
/// clip over Intro+Hook (fx is low on the ladder — inactive in the
/// quiet Intro, active in the loud Hook) becomes a muted Intro piece
/// plus an unmuted Hook piece, nothing tiles over it, and the pieces
/// cover the original span exactly. The live doc keeps the one
/// unsplit clip.
#[test]
fn fill_splits_a_clip_spanning_intro_and_hook() {
    let mut core = Core::new_empty();
    let drums = add_track_with_role(&mut core, "drums");
    // A 3-bar pattern makes the split visible in the tail's offset:
    // 4 bars in = 4·3840 mod (3·3840) = 3840.
    let fx = ok(
        &mut core,
        Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: None,
            name: Some("fx".to_string()),
            index: None,
        },
    )["track_id"]
        .as_str()
        .expect("track_id")
        .to_string();
    ok(
        &mut core,
        Command::SetTrackRole {
            track: fx.clone(),
            role: "fx".to_string(),
        },
    );
    let pat = ok(
        &mut core,
        Command::CreatePattern {
            track: fx.clone(),
            name: None,
            length_ticks: Some(3 * BAR_TICKS),
        },
    );
    let fx_clip = ok(
        &mut core,
        Command::AddPatternClip {
            track: fx.clone(),
            slot: Some(pat["slot_id"].as_str().expect("slot_id").to_string()),
            pattern: None,
            start: 0,
            len: Some(8 * BAR_TICKS),
        },
    )["clip_id"]
        .as_str()
        .expect("clip_id")
        .to_string();
    shape(&mut core);

    let r = ok(
        &mut core,
        Command::FillFromCurve {
            seed: None,
            name: None,
        },
    );
    let branch = r["branch_id"].as_str().expect("branch_id").to_string();

    // The original branch is untouched: one unsplit 8-bar clip.
    let live = core.project();
    let live_fx = &live.tracks.iter().find(|t| t.id == fx).unwrap().clips;
    assert_eq!(live_fx.len(), 1, "live doc keeps the unsplit clip");
    assert_eq!(
        clip_pos_muted(&live_fx[0]),
        (0, 8 * BAR_TICKS, false),
        "live clip unchanged"
    );

    ok(&mut core, Command::SwitchBranch { branch });
    let project = core.project();
    let (intro, hook) = (section(&project, "Intro"), section(&project, "Hook"));
    let fx_track = project.tracks.iter().find(|t| t.id == fx).unwrap();
    let mut pieces: Vec<(u64, u64, bool)> = fx_track.clips.iter().map(clip_pos_muted).collect();
    pieces.sort();

    // Exactly two pieces, covering the original 8-bar span with no
    // gap or overlap: [0,4 bars) muted in the Intro, [4,8 bars)
    // unmuted in the Hook.
    assert_eq!(
        pieces,
        vec![
            (0, 4 * BAR_TICKS, true),
            (4 * BAR_TICKS, 4 * BAR_TICKS, false)
        ],
        "fx clip should split at the Intro/Hook edge into muted+live pieces"
    );
    assert_eq!(
        pieces.iter().map(|(_, l, _)| l).sum::<u64>(),
        8 * BAR_TICKS,
        "pieces cover the original span exactly"
    );

    // No double-play: the Hook piece is the ONLY unmuted fx clip
    // overlapping the Hook — a tile copy stacked on top would sound
    // twice.
    let sounding_fx = fx_track
        .clips
        .iter()
        .filter(|c| {
            let (cs, cl, m) = clip_pos_muted(c);
            cs < hook.end && cs.saturating_add(cl) > hook.start && !m
        })
        .count();
    assert_eq!(sounding_fx, 1, "no tile copy may overlap the Hook piece");

    // The tail's pattern offset kept the notes at their absolute
    // position: 4 bars into a 3-bar loop wraps to offset = 1 bar.
    let tail = fx_track
        .clips
        .iter()
        .find(|c| {
            let (cs, _, _) = clip_pos_muted(c);
            cs == hook.start
        })
        .expect("hook piece");
    match tail {
        Clip::PatternClip { offset, .. } => assert_eq!(*offset, BAR_TICKS),
        Clip::AudioClip { .. } => panic!("fx clip is a pattern clip"),
    }

    // What a listener hears: only drums in the Intro (the fx piece is
    // muted), drums tiles + the fx piece in the Hook.
    assert_eq!(
        sounding(&project, intro.start, intro.end),
        vec![drums.clone()]
    );
    assert_eq!(
        sounding(&project, hook.start, hook.end).len(),
        2,
        "hook should sound drums + fx"
    );
    assert!(sounding(&project, hook.start, hook.end).contains(&fx));

    // The head kept the original clip id — the Intro piece IS the old
    // clip, shortened and muted.
    let head = fx_track
        .clips
        .iter()
        .find(|c| {
            let (cs, _, _) = clip_pos_muted(c);
            cs == 0
        })
        .expect("intro piece");
    assert_eq!(clip_id(head), fx_clip, "head keeps the clip's id");
}
