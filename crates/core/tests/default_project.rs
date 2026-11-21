//! C-53 acceptance tests: the default new project — "Untitled" at
//! 90 BPM, one "Drums" instrument track with the starter kit's 8 core
//! pads (8 step-sequencer rows), one empty 16-step (1-bar) pattern and
//! a pattern clip at bar 1 — is what `Core::new` (app/headless launch)
//! and the `new_project` command produce, and it is the document's
//! first, non-undoable state (docs/milestones.md M2).

use rdaw_core::{
    Clip, Command, Core, EffectKind, Instrument, Origin, Query, SamplerMode, Strip, TrackKind,
    TrackRole, BAR_TICKS, DEFAULT_NAME, DEFAULT_TEMPO, MASTER_LIMITER_CEILING_DB, STEP_TICKS,
};
use serde_json::json;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

/// Asserts `core` holds exactly the product default described in
/// docs/product.md: "a new project already has a drum track with the
/// starter kit loaded, 90 BPM, and an empty 1-bar pattern open".
fn assert_default_project(core: &Core) {
    let p = core.project();
    assert_eq!(p.name, DEFAULT_NAME);
    assert_eq!(p.tempo_bpm, DEFAULT_TEMPO);

    // One "Drums" instrument track, unmuted, with the 8 core kit pads.
    assert_eq!(p.tracks.len(), 1, "tracks: {:?}", p.tracks);
    let track = &p.tracks[0];
    assert_eq!(track.name, "Drums");
    assert_eq!(track.role, TrackRole::Drums);
    assert!(!track.mute && !track.solo);
    let TrackKind::Instrument { instrument } = &track.kind else {
        panic!("expected an instrument track")
    };
    let Instrument::Sampler {
        mode: SamplerMode::Kit { pads },
    } = instrument
    else {
        panic!("the default track must be a kit sampler")
    };
    let want: &[(u8, &str)] = &[
        (36, "kit:kick"),
        (38, "kit:snare"),
        (39, "kit:clap"),
        (42, "kit:hat_closed"),
        (46, "kit:hat_open"),
        (37, "kit:rim"),
        (45, "kit:tom"),
        (70, "kit:shaker"),
    ];
    assert_eq!(pads.len(), 8, "default kit rows: {pads:?}");
    for (pad, (key, sample)) in pads.iter().zip(want.iter()) {
        assert_eq!(pad.key, *key, "pad {} key", pad.id);
        assert_eq!(pad.sample, *sample, "pad {} sample", pad.id);
    }

    // One empty 16-step (1-bar) pattern, reached through its slot.
    assert_eq!(p.patterns.len(), 1, "patterns: {:?}", p.patterns);
    let pat = p.patterns.values().next().expect("one pattern");
    assert_eq!(pat.length_ticks, BAR_TICKS, "one bar = 16 steps of 240");
    assert_eq!(pat.length_ticks / STEP_TICKS, 16);
    assert!(pat.notes.is_empty(), "the default pattern is empty");
    assert_eq!(p.slots.len(), 1, "slots: {:?}", p.slots);
    let slot = p.slots.values().next().expect("one slot");
    assert_eq!(slot.track, track.id);
    assert_eq!(slot.variants, vec![pat.id.clone()]);
    assert_eq!(slot.active, 0);

    // One unmuted clip at bar 1 (tick 0) referencing the pattern's slot.
    assert_eq!(track.clips.len(), 1, "clips: {:?}", track.clips);
    let Clip::PatternClip {
        slot: clip_slot,
        start,
        len,
        muted,
        ..
    } = &track.clips[0]
    else {
        panic!("expected pattern clip")
    };
    assert_eq!(*start, 0, "the clip starts at tick 0 (bar 1)");
    assert_eq!(*len, BAR_TICKS, "the clip plays the whole pattern");
    assert_eq!(clip_slot, &slot.id);
    assert!(!muted);

    // The track carries a default mixer strip; its mute/solo mirror
    // the track fields.
    assert_eq!(
        track.strip,
        Strip {
            mute: track.mute,
            solo: track.solo,
            ..Strip::default()
        },
        "default strip"
    );

    // The stock mixer ships inside the same non-undoable initial
    // state: "Reverb" and "Delay" returns, each loaded and fully wet,
    // and a master strip with the −0.3 dBFS limiter.
    assert_eq!(p.returns.len(), 2, "returns: {:?}", p.returns);
    let reverb = &p.returns[0];
    assert_eq!(reverb.name, "Reverb");
    assert_eq!(reverb.strip.fx.len(), 1);
    assert_eq!(reverb.strip.fx[0].kind, EffectKind::Reverb);
    assert_eq!(reverb.strip.fx[0].params["mix"], 1.0);
    let delay = &p.returns[1];
    assert_eq!(delay.name, "Delay");
    assert_eq!(delay.strip.fx.len(), 1);
    assert_eq!(delay.strip.fx[0].kind, EffectKind::Delay);
    assert_eq!(delay.strip.fx[0].params["sync"], 1.0);
    assert_eq!(delay.strip.fx[0].params["mix"], 1.0);
    assert_ne!(reverb.id, delay.id, "return ids are unique");

    assert_eq!(p.master.fx.len(), 1, "master fx: {:?}", p.master.fx);
    assert_eq!(p.master.fx[0].kind, EffectKind::Limiter);
    assert_eq!(
        p.master.fx[0].params["ceiling_db"], MASTER_LIMITER_CEILING_DB,
        "the stock master limiter sits at −0.3 dBFS"
    );
}

#[test]
fn new_project_defaults() {
    // App/headless launch (`Core::new`).
    assert_default_project(&Core::new());

    // The `new_project` command returns to the same defaults — even
    // after the project was edited.
    let mut core = Core::new();
    core.dispatch(Command::SetTempo { bpm: 150.0 }, user())
        .expect("set_tempo");
    core.dispatch(
        Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: Some("starter_kit".to_string()),
            name: Some("Extra".to_string()),
            index: None,
        },
        user(),
    )
    .expect("add_track");
    core.dispatch(Command::NewProject {}, user())
        .expect("new_project");
    assert_default_project(&core);
}

#[test]
fn undo_after_launch_keeps_default_track() {
    let mut core = Core::new();
    let before = core.project();

    // Ctrl+Z right after launch: nothing on the undo stack.
    let ctx = core
        .query(Query::GetContext { full: None })
        .expect("get_context");
    assert_eq!(ctx["can_undo"], json!(false));
    let r = core.dispatch(Command::Undo {}, user()).expect("undo");
    assert_eq!(r.value["undone"], json!(false));
    assert_eq!(core.project(), before, "an empty undo changed nothing");

    // The defaults stay out of the stack: undoing the first real edit
    // returns to the default project, and the stack is drained there —
    // the Drums track is never deleted.
    core.dispatch(Command::SetTempo { bpm: 120.0 }, user())
        .expect("set_tempo");
    let r = core.dispatch(Command::Undo {}, user()).expect("undo");
    assert_eq!(r.value["undone"], json!(true));
    assert_eq!(core.project(), before, "undo stopped at the defaults");
    assert_eq!(core.project().tracks.len(), 1);
    let r = core.dispatch(Command::Undo {}, user()).expect("undo");
    assert_eq!(r.value["undone"], json!(false));
    assert_eq!(core.project().tracks.len(), 1);

    // Same after the `new_project` command.
    let mut core = Core::new();
    core.dispatch(Command::NewProject {}, user())
        .expect("new_project");
    let r = core.dispatch(Command::Undo {}, user()).expect("undo");
    assert_eq!(r.value["undone"], json!(false));
    assert_eq!(core.project().tracks.len(), 1);
}
