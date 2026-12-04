//! M3 agent discovery + view-state + context-cap tests (C-72):
//! `list_instruments_and_presets`, `list_param_descriptors`, the
//! `show`/`select` runtime view commands, and the capped `get_context`
//! (no chat, `full` flag, note truncation).

use rdaw_core::{Command, Core, CoreError, DispatchOk, Origin, Query};
use serde_json::{json, Value};
use tempfile::TempDir;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

fn dispatch(core: &mut Core, cmd: Command) -> Result<DispatchOk, CoreError> {
    core.dispatch(cmd, user())
}

fn dir_str(dir: &std::path::Path) -> String {
    dir.to_string_lossy().into_owned()
}

fn track_id(core: &Core) -> String {
    core.project().tracks[0].id.clone()
}

fn pattern_id(core: &Core) -> String {
    core.project().patterns.keys().next().unwrap().clone()
}

fn context(core: &Core, full: Option<bool>) -> Value {
    core.query(Query::GetContext { full }).unwrap()
}

#[test]
fn list_instruments_and_presets_lists_every_kind() {
    let core = Core::new();
    let v = core.query(Query::ListInstrumentsAndPresets {}).unwrap();
    let instruments = v["instruments"].as_array().unwrap();
    let kinds: Vec<&str> = instruments
        .iter()
        .map(|i| i["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        [
            "kit",
            "synth",
            "sampler_melodic",
            "slicer",
            "gm",
            "gm_percussion"
        ]
    );

    let presets = instruments[0]["presets"].as_array().unwrap();
    assert_eq!(presets.len(), 1);
    assert_eq!(presets[0]["id"], json!("starter_kit"));
    assert!(!presets[0]["name"].as_str().unwrap().is_empty());
    assert_eq!(presets[0]["pads"], json!(12));

    let presets = instruments[1]["presets"].as_array().unwrap();
    let ids: Vec<&str> = presets.iter().map(|p| p["id"].as_str().unwrap()).collect();
    assert_eq!(
        ids,
        ["synth_basic", "808", "osmium", "osmium_bass", "osmium_pad"]
    );
    for p in presets {
        assert!(!p["name"].as_str().unwrap().is_empty());
        assert!(p.get("pads").is_none(), "synth presets report no pads");
    }

    let presets = instruments[2]["presets"].as_array().unwrap();
    assert_eq!(presets.len(), 1);
    assert_eq!(presets[0]["id"], json!("sampler_melodic"));
    assert!(presets[0].get("pads").is_none());

    let presets = instruments[3]["presets"].as_array().unwrap();
    assert_eq!(presets.len(), 1);
    assert_eq!(presets[0]["id"], json!("slicer"));
    assert!(presets[0].get("pads").is_none());
}

#[test]
fn list_param_descriptors_describes_update_pad_fields() {
    let core = Core::new();
    let tid = track_id(&core);
    let v = core
        .query(Query::ListParamDescriptors {
            track: tid.clone(),
            pad: None,
        })
        .unwrap();
    let params = v["params"].as_array().unwrap();
    let names: Vec<&str> = params.iter().map(|p| p["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            "key",
            "sample",
            "gain_db",
            "pan",
            "pitch",
            "start",
            "end",
            "attack_ms",
            "decay_ms",
            "sustain",
            "release_ms",
            "choke",
            "mode",
            "mute",
            "solo",
        ]
    );
    let by = |n: &str| params.iter().find(|p| p["name"] == n).unwrap();
    assert_eq!(by("gain_db")["min"], json!(-60.0));
    assert_eq!(by("gain_db")["max"], json!(12.0));
    assert_eq!(by("gain_db")["default"], json!(0.0));
    assert_eq!(by("gain_db")["unit"], json!("dB"));
    assert_eq!(by("pitch")["min"], json!(-24.0));
    assert_eq!(by("pitch")["max"], json!(24.0));
    assert_eq!(by("choke")["kind"], json!("int"));
    assert_eq!(by("choke")["max"], json!(16));
    assert_eq!(by("mode")["kind"], json!("enum"));
    assert_eq!(by("mode")["values"], json!(["one_shot", "gated"]));
    assert_eq!(by("mode")["default"], json!("one_shot"));
    assert_eq!(by("release_ms")["default"], json!(5.0));
    assert!(by("sample")["values"]
        .as_array()
        .unwrap()
        .contains(&json!("kit:kick")));

    // A known pad validates; an unknown one lists the kit's pads.
    let pads = match &core.project().tracks[0].kind {
        rdaw_core::TrackKind::Instrument {
            instrument:
                rdaw_core::Instrument::Sampler {
                    mode: rdaw_core::SamplerMode::Kit { pads },
                },
        } => pads.clone(),
        _ => panic!("the default track must be a kit sampler"),
    };
    let pad_id = pads[0].id.clone();
    let v = core
        .query(Query::ListParamDescriptors {
            track: tid.clone(),
            pad: Some(pad_id),
        })
        .unwrap();
    assert_eq!(v["params"].as_array().unwrap().len(), 15);

    let e = core
        .query(Query::ListParamDescriptors {
            track: tid.clone(),
            pad: Some("bogus-pad".to_string()),
        })
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(&pads[0].id), "{}", e.message);
}

#[test]
fn list_param_descriptors_unknown_track_lists_ids() {
    let core = Core::new();
    let tid = track_id(&core);
    let e = core
        .query(Query::ListParamDescriptors {
            track: "bogus-track".to_string(),
            pad: None,
        })
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(&tid), "{}", e.message);

    // No tracks at all: the error explains how to create one.
    let empty = Core::new_empty();
    let e = empty
        .query(Query::ListParamDescriptors {
            track: "t".to_string(),
            pad: None,
        })
        .unwrap_err();
    assert!(e.message.contains("add_track"), "{}", e.message);
}

#[test]
fn show_select_drive_view_state() {
    let mut core = Core::new();
    let tid = track_id(&core);
    let pid = pattern_id(&core);

    // Fresh state: playlist home, nothing targeted or selected.
    let ctx = context(&core, None);
    assert_eq!(ctx["view"]["view"], json!("playlist"));
    assert!(ctx["view"]["target"].is_null());
    assert_eq!(ctx["view"]["selection"], json!([]));

    // show sets the view, a pattern target, and a range.
    let ok = dispatch(
        &mut core,
        Command::Show {
            view: "steps".to_string(),
            target: Some(Some(pid.clone())),
            range: Some(Some(rdaw_core::TickRange {
                start: 0,
                end: 3840,
            })),
        },
    )
    .unwrap();
    assert!(ok.changed);
    assert_eq!(ok.value["view"]["view"], json!("steps"));
    assert_eq!(ok.value["view"]["target"], json!(pid));
    assert_eq!(
        ok.value["view"]["range"],
        json!({ "start": 0, "end": 3840 })
    );

    // select accepts track + pattern ids; the context reports them.
    dispatch(
        &mut core,
        Command::Select {
            entities: vec![tid.clone(), pid.clone()],
        },
    )
    .unwrap();
    let ctx = context(&core, None);
    assert_eq!(ctx["view"]["selection"], json!([tid, pid]));

    // Omitted target/range are kept when the view changes.
    dispatch(
        &mut core,
        Command::Show {
            view: "piano".to_string(),
            target: None,
            range: None,
        },
    )
    .unwrap();
    assert_eq!(core.view().target.as_deref(), Some(pid.as_str()));
    assert!(core.view().range.is_some());

    // Explicit null clears them.
    dispatch(
        &mut core,
        Command::Show {
            view: "mixer".to_string(),
            target: Some(None),
            range: Some(None),
        },
    )
    .unwrap();
    assert!(core.view().target.is_none());
    assert!(core.view().range.is_none());

    // An empty selection clears.
    dispatch(&mut core, Command::Select { entities: vec![] }).unwrap();
    assert!(core.view().selection.is_empty());
}

#[test]
fn show_select_errors_teach_the_fix() {
    let mut core = Core::new();
    let tid = track_id(&core);
    let pid = pattern_id(&core);

    let e = dispatch(
        &mut core,
        Command::Show {
            view: "nope".to_string(),
            target: None,
            range: None,
        },
    )
    .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    for v in ["playlist", "steps", "piano", "mixer"] {
        assert!(e.message.contains(v), "{}", e.message);
    }

    let e = dispatch(
        &mut core,
        Command::Show {
            view: "steps".to_string(),
            target: Some(Some("bogus".to_string())),
            range: None,
        },
    )
    .unwrap_err();
    assert!(e.message.contains(&pid), "{}", e.message);
    assert!(e.message.contains(&tid), "{}", e.message);

    let e = dispatch(
        &mut core,
        Command::Show {
            view: "steps".to_string(),
            target: None,
            range: Some(Some(rdaw_core::TickRange {
                start: 240,
                end: 240,
            })),
        },
    )
    .unwrap_err();
    assert!(e.message.contains("> range.start"), "{}", e.message);

    let e = dispatch(
        &mut core,
        Command::Select {
            entities: vec!["nope".to_string(), "alsono".to_string()],
        },
    )
    .unwrap_err();
    assert!(e.message.contains("nope"), "{}", e.message);
    assert!(e.message.contains("alsono"), "{}", e.message);
    assert!(e.message.contains("project.tracks"), "{}", e.message);

    // Failed calls left the view untouched.
    assert_eq!(core.view().view, "playlist");
    assert!(core.view().selection.is_empty());
}

#[test]
fn view_commands_never_join_undo_or_history() {
    let mut core = Core::new();
    let pid = pattern_id(&core);
    let baseline = dispatch(&mut core, Command::ListHistory { limit: None })
        .unwrap()
        .value["entries"]
        .as_array()
        .unwrap()
        .len();

    // show/select inside an open tx are fine — they are not doc ops.
    dispatch(
        &mut core,
        Command::BeginTx {
            label: "Agent: view test".to_string(),
        },
    )
    .unwrap();
    dispatch(
        &mut core,
        Command::Show {
            view: "steps".to_string(),
            target: Some(Some(pid.clone())),
            range: None,
        },
    )
    .unwrap();
    dispatch(
        &mut core,
        Command::Select {
            entities: vec![pid.clone()],
        },
    )
    .unwrap();
    dispatch(
        &mut core,
        Command::ToggleStep {
            pattern: pid.clone(),
            key: 36,
            step: 0,
            vel: None,
            detune: None,
        },
    )
    .unwrap();
    dispatch(&mut core, Command::EndTx {}).unwrap();

    // History gained exactly one entry (the tx's document change) — no
    // view entries.
    let entries = dispatch(&mut core, Command::ListHistory { limit: None })
        .unwrap()
        .value["entries"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(entries.len(), baseline + 1, "{entries:?}");
    assert!(
        entries
            .iter()
            .all(|e| e["message"].as_str().is_some_and(|m| {
                !m.contains("show") && !m.contains("select") && !m.contains("view")
            })),
        "{entries:?}"
    );

    // Undo reverts only the tx content; the view state is untouched.
    dispatch(&mut core, Command::Undo {}).unwrap();
    assert!(core.project().patterns[&pid].notes.is_empty());
    assert_eq!(core.view().view, "steps");
    assert_eq!(core.view().target.as_deref(), Some(pid.as_str()));
    assert_eq!(core.view().selection, vec![pid.clone()]);
    let ctx = context(&core, None);
    assert_eq!(ctx["can_undo"], json!(false));
    assert_eq!(ctx["view"]["view"], json!("steps"));
}

#[test]
fn new_and_open_project_reset_view_state() {
    let mut core = Core::new();
    let pid = pattern_id(&core);
    dispatch(
        &mut core,
        Command::Show {
            view: "steps".to_string(),
            target: Some(Some(pid.clone())),
            range: Some(Some(rdaw_core::TickRange {
                start: 0,
                end: 3840,
            })),
        },
    )
    .unwrap();
    dispatch(
        &mut core,
        Command::Select {
            entities: vec![pid.clone()],
        },
    )
    .unwrap();

    dispatch(&mut core, Command::NewProject {}).unwrap();
    assert_eq!(core.view().view, "playlist");
    assert!(core.view().target.is_none());
    assert!(core.view().range.is_none());
    assert!(core.view().selection.is_empty());

    // Same after open_project.
    let dir = TempDir::new().unwrap();
    dispatch(
        &mut core,
        Command::SaveProject {
            path: Some(dir_str(dir.path())),
        },
    )
    .unwrap();
    let pid2 = pattern_id(&core);
    dispatch(
        &mut core,
        Command::Show {
            view: "piano".to_string(),
            target: Some(Some(pid2)),
            range: None,
        },
    )
    .unwrap();
    dispatch(
        &mut core,
        Command::OpenProject {
            path: dir_str(dir.path()),
        },
    )
    .unwrap();
    assert_eq!(core.view().view, "playlist");
    assert!(core.view().selection.is_empty());
}

#[test]
fn get_context_drops_chat_and_stays_capped() {
    let mut core = Core::new();
    let big = "x".repeat(5000);
    for _ in 0..200 {
        dispatch(
            &mut core,
            Command::AddChatMessage {
                role: "assistant".to_string(),
                text: big.clone(),
                chips: None,
            },
        )
        .unwrap();
    }
    assert_eq!(core.project().chat.len(), 200);

    for full in [None, Some(false), Some(true)] {
        let ctx = context(&core, full);
        assert!(
            !ctx["project"].as_object().unwrap().contains_key("chat"),
            "full={full:?}"
        );
        assert_eq!(ctx["view"]["view"], json!("playlist"));
        let len = serde_json::to_string(&ctx).unwrap().len();
        assert!(len < 10_000, "full={full:?} len={len}");
    }

    // get_chat still serves the messages.
    let chat = core.query(Query::GetChat { limit: Some(3) }).unwrap();
    assert_eq!(chat["messages"].as_array().unwrap().len(), 3);
}

#[test]
fn get_context_truncates_notes_by_default() {
    let mut core = Core::new();
    let tid = track_id(&core);
    // 16 patterns × 64 notes each.
    let notes: Vec<rdaw_core::NewNote> = (0..64)
        .map(|i| rdaw_core::NewNote {
            key: 36,
            start: i * 60,
            len: 60,
            vel: None,
            detune: None,
        })
        .collect();
    let mut pids = Vec::new();
    for _ in 0..16 {
        let pid = dispatch(
            &mut core,
            Command::CreatePattern {
                track: tid.clone(),
                name: None,
                length_ticks: None,
            },
        )
        .unwrap()
        .value["pattern_id"]
            .as_str()
            .unwrap()
            .to_string();
        dispatch(
            &mut core,
            Command::AddNotes {
                pattern: pid.clone(),
                notes: notes.clone(),
            },
        )
        .unwrap();
        pids.push(pid);
    }

    // Default: truncated — note_count replaces notes, hint points at
    // get_pattern.
    let ctx = context(&core, None);
    assert_eq!(ctx["truncated"], json!(true));
    assert_eq!(
        ctx["hint"],
        json!("pattern notes and performance gestures omitted; read one with get_pattern")
    );
    let patterns = ctx["project"]["patterns"].as_object().unwrap();
    for pid in &pids {
        let p = &patterns[pid];
        assert!(!p.as_object().unwrap().contains_key("notes"), "{pid}");
        assert_eq!(p["note_count"], json!(64), "{pid}");
        assert_eq!(
            p["performance"],
            json!({ "on": true, "performed": 0 }),
            "{pid}"
        );
    }
    let len = serde_json::to_string(&ctx).unwrap().len();
    assert!(len < 8000, "truncated context still too big: {len}");

    // full:true — every note, still no chat, no truncated flag.
    let full = context(&core, Some(true));
    assert!(full.as_object().unwrap().get("truncated").is_none());
    assert!(!full["project"].as_object().unwrap().contains_key("chat"));
    let total: usize = full["project"]["patterns"]
        .as_object()
        .unwrap()
        .values()
        .map(|p| p["notes"].as_array().map_or(0, Vec::len))
        .sum();
    assert_eq!(total, 16 * 64);
}

#[test]
fn get_context_drops_performance_before_notes() {
    let mut core = Core::new();
    let tid = track_id(&core);
    let pid = dispatch(
        &mut core,
        Command::CreatePattern {
            track: tid,
            name: None,
            length_ticks: None,
        },
    )
    .unwrap()
    .value["pattern_id"]
        .as_str()
        .unwrap()
        .to_string();
    let ids: Vec<String> = serde_json::from_value(
        dispatch(
            &mut core,
            Command::AddNotes {
                pattern: pid.clone(),
                notes: (0..32)
                    .map(|i| rdaw_core::NewNote {
                        key: 60,
                        start: i * 120,
                        len: 120,
                        vel: None,
                        detune: None,
                    })
                    .collect(),
            },
        )
        .unwrap()
        .value["note_ids"]
            .clone(),
    )
    .unwrap();
    let gestures = json!({
        "shift_ms": 12.5, "gate": 0.8,
        "bend": [[0, -80], [40, -30], [90, 0], [400, 0], [600, -200]],
        "expr": [[0, 0.3], [150, 0.9], [500, 0.6]],
        "vibrato": { "delay_ms": 200, "rate_hz": 5.5, "depth_cents": 20 },
    });
    dispatch(
        &mut core,
        Command::SetPerformance {
            pattern: pid.clone(),
            notes: ids
                .iter()
                .map(|id| {
                    serde_json::from_value(json!({ "id": id, "gestures": gestures })).unwrap()
                })
                .collect(),
            on: None,
            phrase: None,
        },
    )
    .unwrap();
    assert!(
        serde_json::to_string(&context(&core, Some(true)))
            .unwrap()
            .len()
            > 8000
    );

    let ctx = context(&core, None);
    assert_eq!(
        ctx["hint"],
        json!("performance gestures omitted; read a pattern with get_pattern")
    );
    let p = &ctx["project"]["patterns"][&pid];
    assert_eq!(p["notes"].as_array().map(Vec::len), Some(32), "notes kept");
    assert_eq!(p["performance"], json!({ "on": true, "performed": 32 }));
}
