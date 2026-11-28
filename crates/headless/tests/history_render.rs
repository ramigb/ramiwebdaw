//! C-128 M6-4 acceptance: "render of a previewed moment = render
//! taken at that time" (docs/milestones.md M6). The render lives here
//! rather than in `crates/core/tests/history.rs` because `rdaw-engine`
//! depends on `rdaw-core` — a dev-dependency the other way would be a
//! cycle; `rdaw-headless` already depends on both.

use rdaw_core::{Command, Core, NewNote, Origin};
use rdaw_engine::{compile, render_offline};
use serde_json::Value;

const SR: u32 = 48_000;
/// Three seconds cover the full bar at both test tempos.
const FRAMES: usize = 3 * SR as usize;
const BLOCK: usize = 512;

fn dispatch(core: &mut Core, cmd: Command) -> Value {
    core.dispatch(cmd, Origin::User("test-user".to_string()))
        .expect("command")
        .value
}

fn newest_moment_id(core: &mut Core) -> String {
    dispatch(core, Command::ListHistory { limit: None })["entries"][0]["id"]
        .as_str()
        .expect("id")
        .to_string()
}

fn note(key: u64, start: u64) -> NewNote {
    NewNote {
        key,
        start,
        len: 240,
        vel: None,
        detune: None,
    }
}

fn max_abs_diff(a: &[f32], b: &[f32]) -> f32 {
    a.iter()
        .zip(b)
        .map(|(x, y)| (x - y).abs())
        .fold(0.0, f32::max)
}

#[test]
fn preview_moment_renders_like_then() {
    let mut core = Core::new_empty();

    // A beat: kit track + pattern with hits + a clip on the timeline.
    let track = dispatch(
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
    let r = dispatch(
        &mut core,
        Command::CreatePattern {
            track: track.clone(),
            name: None,
            length_ticks: None,
        },
    );
    let pattern = r["pattern_id"].as_str().expect("pattern_id").to_string();
    let slot = r["slot_id"].as_str().expect("slot_id").to_string();
    dispatch(
        &mut core,
        Command::AddNotes {
            pattern: pattern.clone(),
            notes: vec![note(36, 0), note(38, 960), note(36, 1920), note(42, 2880)],
        },
    );
    let placed = dispatch(
        &mut core,
        Command::AddPatternClip {
            track,
            slot: Some(slot.clone()),
            pattern: None,
            start: 0,
            len: None,
        },
    );

    // Moment A and its render.
    let a = newest_moment_id(&mut core);
    let render_a = render_offline(&compile(&core.project(), SR), SR, FRAMES, BLOCK);
    assert!(
        render_a.iter().any(|s| s.abs() > 1e-4),
        "the beat produces audio"
    );

    // Three later edits move the live project — and its render — on.
    dispatch(&mut core, Command::SetTempo { bpm: 150.0 });
    dispatch(
        &mut core,
        Command::AddNotes {
            pattern: pattern.clone(),
            notes: vec![note(50, 480)],
        },
    );
    let before_dice = render_offline(&compile(&core.project(), SR), SR, FRAMES, BLOCK);
    dispatch(
        &mut core,
        Command::Dice {
            slot,
            clip: Some(placed["clip_id"].as_str().unwrap().to_owned()),
            strength: 0.5,
            seed: Some(7),
            focus: None,
            use_taste: None,
            variation: None,
        },
    );
    let live = core.project();
    let render_live = render_offline(&compile(&live, SR), SR, FRAMES, BLOCK);
    assert!(
        max_abs_diff(&before_dice, &render_live) > 1e-3,
        "the Dice fill changes the render"
    );
    assert!(
        max_abs_diff(&render_a, &render_live) > 1e-3,
        "sanity: the live project renders differently after the edits"
    );

    // Previewing A: the snapshot the engine would play renders
    // sample-identical to the render taken at that time.
    dispatch(
        &mut core,
        Command::PreviewMoment {
            moment: Some(a.clone()),
        },
    );
    let previewed = core.preview_project().expect("preview is active").clone();
    assert_eq!(previewed, render_a_source(&core, &a));
    let render_preview = render_offline(&compile(&previewed, SR), SR, FRAMES, BLOCK);
    assert_eq!(render_preview.len(), render_a.len());
    let diff = max_abs_diff(&render_a, &render_preview);
    assert!(
        diff < 1e-6,
        "preview render differs from the render taken at {a}: max abs {diff}"
    );

    // … without touching the live doc.
    assert_eq!(
        core.project(),
        live,
        "preview must not move the live project"
    );
}

/// The moment's project, materialized independently of the preview
/// field — the reference `preview_project()` must equal.
fn render_a_source(core: &Core, id: &str) -> rdaw_core::Project {
    let moment = core.doc().moment(id).expect("moment resolves");
    core.doc()
        .fork_at(&moment.frontiers)
        .expect("fork")
        .materialize()
        .project
}
