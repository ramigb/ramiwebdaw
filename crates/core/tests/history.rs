//! C-128 M6-4 acceptance tests: history moments — `preview_moment`
//! (read-only snapshot for the UI/engine), `restore_moment` (the
//! moment's state written back as new ops), and never-empty history
//! labels (docs/milestones.md M6, docs/architecture.md:87-91,112,137).

use rdaw_core::{Command, Core, NewNote, Origin, Query};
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

fn context(core: &Core) -> Value {
    core.query(Query::GetContext { full: None })
        .expect("get_context")
}

fn history_entries(core: &mut Core) -> Vec<Value> {
    dispatch(core, Command::ListHistory { limit: None })["entries"]
        .as_array()
        .expect("entries")
        .clone()
}

/// The newest history entry's id — `list_history` is newest-first.
fn newest_moment_id(core: &mut Core) -> String {
    history_entries(core)[0]["id"]
        .as_str()
        .expect("id")
        .to_string()
}

fn add_track(core: &mut Core) -> String {
    dispatch(
        core,
        Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: None,
            name: None,
            index: None,
        },
    )["track_id"]
        .as_str()
        .expect("track_id")
        .to_string()
}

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

fn note(key: u64, start: u64) -> NewNote {
    NewNote {
        key,
        start,
        len: 240,
        vel: None,
        detune: None,
    }
}

/// A minimal beat: kit track + pattern with notes + a clip — the
/// fixture every moment test builds on.
fn beat(core: &mut Core) -> (String, String, String) {
    let track = add_track(core);
    let (pattern, slot) = create_pattern(core, &track);
    dispatch(
        core,
        Command::AddNotes {
            pattern: pattern.clone(),
            notes: vec![note(36, 0), note(38, 960)],
        },
    );
    dispatch(
        core,
        Command::AddPatternClip {
            track: track.clone(),
            slot: Some(slot.clone()),
            pattern: None,
            start: 0,
            len: None,
        },
    );
    (track, pattern, slot)
}

#[test]
fn preview_moment_shows_moment_and_keeps_live() {
    let mut core = Core::new_empty();
    let (_track, pattern, _slot) = beat(&mut core);
    let project_at_a = core.project();
    let a = newest_moment_id(&mut core);

    // Three later edits move the live project away from A.
    dispatch(&mut core, Command::SetTempo { bpm: 140.0 });
    dispatch(
        &mut core,
        Command::AddNotes {
            pattern: pattern.clone(),
            notes: vec![note(50, 480)],
        },
    );
    dispatch(
        &mut core,
        Command::SetSwing {
            pattern,
            amount: 0.4,
        },
    );
    let live = core.project();
    assert_ne!(live, project_at_a);

    // The preview reports the moment's label and exposes its project
    // — the live project is untouched.
    let v = dispatch(
        &mut core,
        Command::PreviewMoment {
            moment: Some(a.clone()),
        },
    );
    assert_eq!(v["previewing"], json!(a));
    assert!(!v["message"].as_str().expect("label").is_empty());
    assert_eq!(core.preview_project(), Some(&project_at_a));
    assert_eq!(core.project(), live, "preview never touches the live doc");
    assert_eq!(context(&core)["previewing"], json!(a));

    // Previewing is a view command: no history entry, no undo step.
    let undo_before = core.undo_count();
    let entries_before = history_entries(&mut core).len();
    let another = newest_moment_id(&mut core);
    dispatch(
        &mut core,
        Command::PreviewMoment {
            moment: Some(another),
        },
    );
    assert_eq!(core.undo_count(), undo_before);
    assert_eq!(history_entries(&mut core).len(), entries_before);

    // `null` exits the preview.
    let v = dispatch(&mut core, Command::PreviewMoment { moment: None });
    assert_eq!(v["previewing"], json!(null));
    assert!(core.preview_project().is_none());
    assert_eq!(context(&core)["previewing"], json!(null));
}

#[test]
fn restore_moment_equals_moment_and_history_grows() {
    let mut core = Core::new_empty();
    let (_track, pattern, _slot) = beat(&mut core);
    let project_at_a = core.project();
    let a = newest_moment_id(&mut core);

    dispatch(&mut core, Command::SetTempo { bpm: 160.0 });
    dispatch(
        &mut core,
        Command::AddNotes {
            pattern: pattern.clone(),
            notes: vec![note(49, 720)],
        },
    );
    dispatch(
        &mut core,
        Command::SetKey {
            root: "F#".to_string(),
            scale: "minor".to_string(),
        },
    );
    let pre_restore = core.project();
    let entries_before = history_entries(&mut core);
    let ids_before: Vec<String> = entries_before
        .iter()
        .map(|e| e["id"].as_str().expect("id").to_string())
        .collect();

    let v = dispatch(&mut core, Command::RestoreMoment { moment: a.clone() });
    assert_eq!(v["restored"], json!(a));

    // The project is exactly the moment's; history only grew.
    assert_eq!(core.project(), project_at_a);
    let entries_after = history_entries(&mut core);
    assert_eq!(entries_after.len(), ids_before.len() + 1);
    let ids_after: Vec<&str> = entries_after
        .iter()
        .map(|e| e["id"].as_str().expect("id"))
        .collect();
    for id in &ids_before {
        assert!(ids_after.contains(&id.as_str()), "lost entry {id}");
    }
    // The newest entry is the restore, labeled with the moment's label.
    let moment_label = entries_before
        .iter()
        .find(|e| e["id"] == json!(a))
        .and_then(|e| e["message"].as_str())
        .expect("moment A's label");
    assert_eq!(
        entries_after[0]["message"],
        json!(format!("Restore: {moment_label}"))
    );

    // Undo brings the pre-restore project back — restore is one undo step.
    dispatch(&mut core, Command::Undo {});
    assert_eq!(core.project(), pre_restore);
}

#[test]
fn restore_moment_keeps_later_chat() {
    let mut core = Core::new_empty();
    let (_track, _pattern, _slot) = beat(&mut core);
    let a = newest_moment_id(&mut core);

    dispatch(&mut core, Command::SetTempo { bpm: 150.0 });
    dispatch(
        &mut core,
        Command::AddChatMessage {
            role: "assistant".to_string(),
            text: "Made the beat busier".to_string(),
            chips: None,
        },
    );

    dispatch(&mut core, Command::RestoreMoment { moment: a.clone() });
    // Chat lives outside the restored roots: the later message survives.
    let chat = core
        .query(Query::GetChat { limit: None })
        .expect("get_chat");
    let texts: Vec<&str> = chat["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .map(|m| m["text"].as_str().expect("text"))
        .collect();
    assert_eq!(texts, ["Made the beat busier"]);
    // …while the project itself reverted.
    assert_eq!(core.project().tempo_bpm, 90.0);

    // Undo the restore, then a new track: its generated id collides
    // with no existing entity id.
    dispatch(&mut core, Command::Undo {});
    let new_track = add_track(&mut core);
    let project = core.project();
    assert!(!project.patterns.contains_key(&new_track));
    assert!(!project.slots.contains_key(&new_track));
    assert_eq!(
        project.tracks.iter().filter(|t| t.id == new_track).count(),
        1
    );
}

#[test]
fn preview_moment_errors_are_fixable() {
    let mut core = Core::new_empty();
    let (_track, _pattern, _slot) = beat(&mut core);
    let a = newest_moment_id(&mut core);
    dispatch(
        &mut core,
        Command::AddChatMessage {
            role: "user".to_string(),
            text: "hi".to_string(),
            chips: None,
        },
    );

    // Unknown id: the error lists valid ids and says list_history.
    for cmd in [
        Command::PreviewMoment {
            moment: Some("99999@1".to_string()),
        },
        Command::PreviewMoment {
            moment: Some("bogus".to_string()),
        },
        Command::RestoreMoment {
            moment: "99999@1".to_string(),
        },
    ] {
        let name = cmd.name().to_string();
        let e = err(&mut core, cmd);
        assert!(e.contains("list_history"), "{name}: {e}");
        assert!(e.contains(&a), "{name} lists a valid id: {e}");
    }

    // A hidden (chat) commit id is "not a project moment" — the error
    // still lists valid ids.
    let chat_id = core
        .doc()
        .history()
        .iter()
        .find(|e| e.hidden)
        .expect("a chat commit")
        .id
        .clone();
    for cmd in [
        Command::PreviewMoment {
            moment: Some(chat_id.clone()),
        },
        Command::RestoreMoment {
            moment: chat_id.clone(),
        },
    ] {
        let name = cmd.name().to_string();
        let e = err(&mut core, cmd);
        assert!(e.contains("not a project moment"), "{name}: {e}");
        assert!(e.contains(&a), "{name} lists a valid id: {e}");
    }

    // An edit while previewing clears the preview.
    dispatch(
        &mut core,
        Command::PreviewMoment {
            moment: Some(a.clone()),
        },
    );
    assert_eq!(context(&core)["previewing"], json!(a));
    dispatch(&mut core, Command::SetTempo { bpm: 130.0 });
    assert_eq!(context(&core)["previewing"], json!(null));
    assert!(core.preview_project().is_none());
}

#[test]
fn get_context_while_previewing_returns_moment() {
    let mut core = Core::new_empty();
    dispatch(&mut core, Command::SetTempo { bpm: 100.0 });
    let a = newest_moment_id(&mut core);
    dispatch(&mut core, Command::SetTempo { bpm: 140.0 });

    // While previewing A, get_context (and get_context full) shows
    // the moment's project — tempo 100, not the live 140.
    dispatch(
        &mut core,
        Command::PreviewMoment {
            moment: Some(a.clone()),
        },
    );
    for full in [None, Some(true)] {
        let ctx = core.query(Query::GetContext { full }).expect("get_context");
        assert_eq!(ctx["previewing"], json!(a));
        assert_eq!(ctx["project"]["tempo_bpm"], json!(100.0));
    }

    // Exiting the preview returns get_context to the live project.
    dispatch(&mut core, Command::PreviewMoment { moment: None });
    let ctx = context(&core);
    assert_eq!(ctx["previewing"], json!(null));
    assert_eq!(ctx["project"]["tempo_bpm"], json!(140.0));
}

#[test]
fn doc_change_clears_preview_context() {
    let mut core = Core::new_empty();
    dispatch(&mut core, Command::SetTempo { bpm: 100.0 });
    let a = newest_moment_id(&mut core);
    dispatch(&mut core, Command::SetTempo { bpm: 140.0 });
    dispatch(&mut core, Command::PreviewMoment { moment: Some(a) });
    assert_eq!(context(&core)["project"]["tempo_bpm"], json!(100.0));

    // A doc-changing command drops the preview: get_context shows
    // the live project again, `previewing` is null.
    dispatch(&mut core, Command::SetTempo { bpm: 160.0 });
    let ctx = context(&core);
    assert_eq!(ctx["previewing"], json!(null));
    assert_eq!(ctx["project"]["tempo_bpm"], json!(160.0));
}

#[test]
fn entity_queries_read_the_previewed_moment() {
    let mut core = Core::new_empty();
    let (track, pattern, slot) = beat(&mut core);
    dispatch(
        &mut core,
        Command::SetLoop {
            start: Some(0),
            end: Some(7680),
            clear: None,
        },
    );
    dispatch(&mut core, Command::SetMetronome { enabled: true });
    let a = newest_moment_id(&mut core);

    // Later edits remove every trace of the moment's state: the track
    // (with its clips, slot and pattern), the loop, the metronome.
    dispatch(
        &mut core,
        Command::SetLoop {
            start: None,
            end: None,
            clear: Some(true),
        },
    );
    dispatch(&mut core, Command::SetMetronome { enabled: false });
    dispatch(
        &mut core,
        Command::RemoveTrack {
            track: track.clone(),
        },
    );

    // While previewing A, the per-entity reads answer from the moment.
    dispatch(
        &mut core,
        Command::PreviewMoment {
            moment: Some(a.clone()),
        },
    );
    let p = core
        .query(Query::GetPattern {
            pattern: pattern.clone(),
        })
        .expect("get_pattern reads the moment");
    assert_eq!(p["pattern"]["id"], json!(pattern));
    let t = core
        .query(Query::GetTrack {
            track: track.clone(),
        })
        .expect("get_track reads the moment");
    assert_eq!(t["track"]["id"], json!(track));
    assert_eq!(t["slots"][0]["id"], json!(slot));
    let s = core
        .query(Query::GetSlot {
            slot: Some(slot.clone()),
            clip: None,
        })
        .expect("get_slot reads the moment");
    assert_eq!(s["slot_id"], json!(slot));
    let tr = core
        .query(Query::GetTransport {})
        .expect("get_transport reads the moment");
    assert_eq!(tr["loop_region"], json!({ "start": 0, "end": 7680 }));
    assert_eq!(tr["metronome"]["enabled"], json!(true));

    // An unknown id errors against the MOMENT's entities: the fix hint
    // lists the previewed pattern, not the live (empty) set.
    let e = core
        .query(Query::GetPattern {
            pattern: "nope".to_string(),
        })
        .expect_err("unknown pattern in the moment")
        .to_string();
    assert!(e.contains("unknown pattern"), "{e}");
    assert!(e.contains(&pattern), "{e} lists the moment's ids");

    // Exiting the preview returns the reads to the live doc — the
    // pattern is gone and the error is the fixable unknown-id one.
    dispatch(&mut core, Command::PreviewMoment { moment: None });
    let e = core
        .query(Query::GetPattern {
            pattern: pattern.clone(),
        })
        .expect_err("the pattern is gone from the live doc")
        .to_string();
    assert!(e.contains("unknown pattern"), "{e}");
    assert!(e.contains("create_pattern"), "{e}");
    let tr = core.query(Query::GetTransport {}).expect("get_transport");
    assert_eq!(tr["loop_region"], json!(null));
    assert_eq!(tr["metronome"]["enabled"], json!(false));
}

#[test]
fn history_labels_never_empty() {
    let mut core = Core::new_empty();
    let (track, pattern, slot) = beat(&mut core);
    // A mixed sequence: edits, transport commits, chat, undo — six+
    // commands, several commit paths.
    dispatch(&mut core, Command::SetTempo { bpm: 120.0 });
    dispatch(
        &mut core,
        Command::SetLoop {
            start: Some(0),
            end: Some(7680),
            clear: None,
        },
    );
    dispatch(&mut core, Command::SetMetronome { enabled: true });
    dispatch(
        &mut core,
        Command::AddChatMessage {
            role: "user".to_string(),
            text: "dice it".to_string(),
            chips: None,
        },
    );
    dispatch(
        &mut core,
        Command::Dice {
            slot: slot.clone(),
            clip: None,
            strength: 0.5,
            seed: Some(7),
            focus: None,
            use_taste: None,
            variation: None,
        },
    );
    dispatch(&mut core, Command::Undo {});
    dispatch(
        &mut core,
        Command::RenameTrack {
            track,
            name: "Kit".to_string(),
        },
    );
    dispatch(
        &mut core,
        Command::SetSwing {
            pattern,
            amount: 0.2,
        },
    );

    for e in history_entries(&mut core) {
        let msg = e["message"].as_str().expect("message");
        assert!(!msg.is_empty(), "empty label on {}", e["id"]);
    }
    // Hidden commits are labeled too — check the raw doc history.
    for e in core.doc().history() {
        assert!(!e.message.is_empty(), "empty label on {}", e.id);
    }
}
