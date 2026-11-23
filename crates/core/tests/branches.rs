//! C-129 M6-5 acceptance tests: branches — `create_branch` (incl.
//! from a history moment), `switch_branch`, `list_branches`,
//! `merge_branch` with Loro's automatic merge, and their persistence
//! in `branches/<id>.loro` + `branches.json`
//! (docs/milestones.md M6, docs/architecture.md:87-91,112).

use rdaw_core::{Command, Core, NewNote, NoteUpdate, Origin, Query};
use serde_json::{json, Value};
use tempfile::TempDir;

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

fn dir_str(dir: &std::path::Path) -> String {
    dir.to_string_lossy().into_owned()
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
/// fixture every branch test builds on.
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

fn create_branch(core: &mut Core, name: &str) -> String {
    dispatch(
        core,
        Command::CreateBranch {
            name: name.to_string(),
            from_moment: None,
        },
    )["branch_id"]
        .as_str()
        .expect("branch_id")
        .to_string()
}

fn branches(core: &mut Core) -> Value {
    dispatch(core, Command::ListBranches {})
}

/// M6 done-when: "fork → edit both → merge → expected union."
#[test]
fn fork_edit_both_merge_is_union() {
    let mut core = Core::new_empty();
    let (track, pattern, _slot) = beat(&mut core);
    let b = create_branch(&mut core, "b");

    // Edits on main after the fork: tempo + one note.
    dispatch(&mut core, Command::SetTempo { bpm: 100.0 });
    dispatch(
        &mut core,
        Command::AddNotes {
            pattern: pattern.clone(),
            notes: vec![note(60, 120)],
        },
    );

    // Edits on b after the fork: rename + a different note + a track.
    dispatch(&mut core, Command::SwitchBranch { branch: b.clone() });
    assert_eq!(context(&core)["branch"]["id"], json!(b));
    dispatch(
        &mut core,
        Command::RenameProject {
            name: "Branch B".to_string(),
        },
    );
    dispatch(
        &mut core,
        Command::AddNotes {
            pattern: pattern.clone(),
            notes: vec![note(50, 480)],
        },
    );
    let track2 = add_track(&mut core);

    // Merge b into main (explicit `into`; current branch is b).
    let v = dispatch(
        &mut core,
        Command::MergeBranch {
            from: b.clone(),
            into: Some("main".to_string()),
        },
    );
    assert_eq!(v["merged"], json!(true));
    assert_eq!(v["into"], json!("main"));
    let changed = v["changed_entities"].as_u64().expect("changed_entities");
    assert!(changed > 0, "merge changed nothing: {v}");
    // Disjoint edits merge clean — no conflicts reported, in the
    // reply and in get_context.
    assert_eq!(v["conflicts"], json!([]), "union merge conflicts: {v}");
    assert_eq!(context(&core)["conflicts"], json!([]));

    // Main holds the union: its tempo and note, b's name, note and track.
    dispatch(
        &mut core,
        Command::SwitchBranch {
            branch: "main".to_string(),
        },
    );
    let project = core.project();
    assert_eq!(project.tempo_bpm, 100.0, "main's tempo edit");
    assert_eq!(project.name, "Branch B", "b's rename");
    let notes = &project.patterns[&pattern].notes;
    assert!(notes.iter().any(|n| n.key == 60), "main's note: {notes:?}");
    assert!(notes.iter().any(|n| n.key == 50), "b's note: {notes:?}");
    assert!(project.tracks.iter().any(|t| t.id == track), "shared track");
    assert!(project.tracks.iter().any(|t| t.id == track2), "b's track");
    // The merged project is valid — materialize warns on anything else.
    let m = core.doc().materialize();
    assert!(m.warnings.is_empty(), "warnings: {:?}", m.warnings);

    // ONE history entry labeled "Merge <from> into <into>" on main.
    let newest = &history_entries(&mut core)[0];
    assert_eq!(newest["message"], json!("Merge b into main"));
}

/// `create_branch` from a `list_history` id forks that version —
/// switching to it shows exactly the moment's project.
#[test]
fn branch_from_moment() {
    let mut core = Core::new_empty();
    let (_track, pattern, _slot) = beat(&mut core);
    let project_at_a = core.project();
    let a = newest_moment_id(&mut core);

    // Later edits move the live project away from the moment.
    dispatch(&mut core, Command::SetTempo { bpm: 160.0 });
    dispatch(
        &mut core,
        Command::AddNotes {
            pattern: pattern.clone(),
            notes: vec![note(49, 720)],
        },
    );
    assert_ne!(core.project(), project_at_a);

    let v = dispatch(
        &mut core,
        Command::CreateBranch {
            name: "old".to_string(),
            from_moment: Some(a.clone()),
        },
    );
    let b = v["branch_id"].as_str().expect("branch_id").to_string();
    // Creating does not switch: live is still main with the edits.
    assert_eq!(context(&core)["branch"]["id"], json!("main"));

    // Switching to the branch shows exactly the moment's project.
    dispatch(&mut core, Command::SwitchBranch { branch: b });
    assert_eq!(core.project(), project_at_a);
}

/// Edits stay on their branch; switching resets undo/redo (the
/// documented behaviour — each switch binds a fresh undo stack).
#[test]
fn switch_branch_round_trip_and_undo() {
    let mut core = Core::new_empty();
    let (_track, _pattern, _slot) = beat(&mut core);
    let b = create_branch(&mut core, "b");

    // An undoable edit on main.
    dispatch(&mut core, Command::SetTempo { bpm: 120.0 });
    assert!(core.undo_count() > 0);

    // Switch to b: the fork predates the tempo edit; undo is reset.
    dispatch(&mut core, Command::SwitchBranch { branch: b.clone() });
    assert_eq!(core.project().tempo_bpm, 90.0);
    assert_eq!(
        core.undo_count(),
        0,
        "switch binds a fresh undo stack (reset semantics)"
    );

    // An edit on b is undoable there.
    dispatch(&mut core, Command::SetTempo { bpm: 77.0 });
    assert!(core.undo_count() > 0);
    dispatch(&mut core, Command::Undo {});
    assert_eq!(core.project().tempo_bpm, 90.0, "undo reverts b's edit");
    dispatch(&mut core, Command::SetTempo { bpm: 77.0 });

    // Back on main: its edit is still there — and its undo stack was
    // reset by both switches (never reaches into b's edits).
    dispatch(
        &mut core,
        Command::SwitchBranch {
            branch: "main".to_string(),
        },
    );
    assert_eq!(core.project().tempo_bpm, 120.0);
    assert_eq!(core.undo_count(), 0);

    // And back on b, its tempo edit stayed too.
    dispatch(&mut core, Command::SwitchBranch { branch: b });
    assert_eq!(core.project().tempo_bpm, 77.0);
}

/// `save_project` writes `branches/<id>.loro` + `branches.json`;
/// `open_project` in a fresh Core restores the same branch set and
/// each branch's project.
#[test]
fn branches_persist_save_open() {
    let mut core = Core::new_empty();
    let (_track, _pattern, _slot) = beat(&mut core);
    let b = create_branch(&mut core, "b");

    // Diverge: stay on b for the save so `current` is "b".
    dispatch(&mut core, Command::SwitchBranch { branch: b.clone() });
    dispatch(&mut core, Command::SetTempo { bpm: 140.0 });
    dispatch(
        &mut core,
        Command::RenameProject {
            name: "Bee".to_string(),
        },
    );
    let before = branches(&mut core);

    let dir = TempDir::new().unwrap();
    let path = dir_str(dir.path());
    dispatch(
        &mut core,
        Command::SaveProject {
            path: Some(path.clone()),
        },
    );
    assert!(dir.path().join("branches.json").is_file());
    assert!(dir.path().join("branches").join("main.loro").is_file());
    assert!(dir
        .path()
        .join("branches")
        .join(format!("{b}.loro"))
        .is_file());

    let mut reopened = Core::new_empty();
    dispatch(&mut reopened, Command::OpenProject { path: path.clone() });
    let after = branches(&mut reopened);
    assert_eq!(after, before, "branch set survived save/open");
    // `current` was "b" at save: the reopened live project is b's.
    assert_eq!(reopened.project(), core.project());
    assert_eq!(context(&reopened)["branch"]["id"], json!(b));

    // The stored branch's project round-trips too.
    dispatch(
        &mut core,
        Command::SwitchBranch {
            branch: "main".to_string(),
        },
    );
    dispatch(
        &mut reopened,
        Command::SwitchBranch {
            branch: "main".to_string(),
        },
    );
    assert_eq!(reopened.project(), core.project());
}

/// A corrupt `branches/<id>.loro` is skipped with a `get_context`
/// warning — untrusted files never fail the open.
#[test]
fn corrupt_branch_file_warns_not_fails() {
    let mut core = Core::new_empty();
    let (_track, _pattern, _slot) = beat(&mut core);
    let b = create_branch(&mut core, "b");
    let dir = TempDir::new().unwrap();
    let path = dir_str(dir.path());
    dispatch(
        &mut core,
        Command::SaveProject {
            path: Some(path.clone()),
        },
    );
    std::fs::write(
        dir.path().join("branches").join(format!("{b}.loro")),
        b"not a loro snapshot",
    )
    .unwrap();

    let mut reopened = Core::new_empty();
    dispatch(&mut reopened, Command::OpenProject { path });
    // The project opened; the bad branch was skipped with a warning.
    let ctx = context(&reopened);
    assert_eq!(ctx["branch"]["id"], json!("main"));
    let warnings = ctx["warnings"].as_array().expect("warnings");
    assert!(
        warnings
            .iter()
            .any(|w| w.as_str().unwrap_or("").contains(&b)),
        "expected a warning naming {b}: {warnings:?}"
    );
    let listed = branches(&mut reopened);
    let ids: Vec<&str> = listed["branches"]
        .as_array()
        .expect("branches")
        .iter()
        .map(|br| br["id"].as_str().expect("id"))
        .collect();
    assert_eq!(ids, ["main"], "corrupt branch skipped: {listed}");
}

/// M6 "branches survive untrusted files": a crafted `branches.json`
/// id names the `branches/<id>.loro` file, so anything outside the
/// `[A-Za-z0-9_-]` alphabet must be skipped on load — ':' in
/// particular resolves to a drive/ADS path on Windows. Saving must
/// then write only the surviving ids.
#[test]
fn hostile_branch_ids_are_skipped_on_load_and_save() {
    let mut core = Core::new_empty();
    let (_track, _pattern, _slot) = beat(&mut core);
    let dir = TempDir::new().unwrap();
    let path = dir_str(dir.path());
    dispatch(
        &mut core,
        Command::SaveProject {
            path: Some(path.clone()),
        },
    );

    // Replace branches.json with one listing hostile ids plus main.
    std::fs::write(
        dir.path().join("branches.json"),
        serde_json::to_string_pretty(&json!({
            "current": "main",
            "branches": [
                {"id": "C:evil", "name": "evil", "base": []},
                {"id": "a:b", "name": "ab", "base": []},
                {"id": "main", "name": "main", "base": []},
            ],
        }))
        .unwrap(),
    )
    .unwrap();

    let mut reopened = Core::new_empty();
    dispatch(&mut reopened, Command::OpenProject { path: path.clone() });
    let warnings = context(&reopened)["warnings"]
        .as_array()
        .expect("warnings")
        .clone();
    for bad in ["C:evil", "a:b"] {
        assert!(
            warnings
                .iter()
                .any(|w| w.as_str().unwrap_or("").contains(bad)),
            "expected a skip warning naming {bad}: {warnings:?}"
        );
    }
    let listed = branches(&mut reopened);
    let ids: Vec<&str> = listed["branches"]
        .as_array()
        .expect("branches")
        .iter()
        .map(|br| br["id"].as_str().expect("id"))
        .collect();
    assert_eq!(ids, ["main"], "hostile ids skipped: {ids:?}");

    // Saving writes only the surviving ids — no hostile file inside
    // or outside `branches/`.
    dispatch(
        &mut reopened,
        Command::SaveProject {
            path: Some(path.clone()),
        },
    );
    let mut files: Vec<String> = std::fs::read_dir(dir.path().join("branches"))
        .expect("branches dir")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    files.sort();
    assert_eq!(files, ["main.loro"], "branches dir contents");
    let saved: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.path().join("branches.json")).expect("branches.json"),
    )
    .expect("branches.json parses");
    let ids: Vec<&str> = saved["branches"]
        .as_array()
        .expect("branches")
        .iter()
        .map(|br| br["id"].as_str().expect("id"))
        .collect();
    assert_eq!(ids, ["main"], "saved branch ids: {saved}");
    for name in ["C:evil.loro", "a:b.loro", "C", "evil"] {
        assert!(
            !dir.path().join(name).exists(),
            "unexpected file at project root: {name}"
        );
    }
}

/// Branch errors are written for an LLM: unknown branches list the
/// valid ids + names, a duplicate name lists the existing names, and
/// switching mid-transaction says `end_tx` first.
#[test]
fn branch_errors_are_fixable() {
    let mut core = Core::new_empty();
    let (_track, _pattern, _slot) = beat(&mut core);
    let b = create_branch(&mut core, "b");
    let moment = newest_moment_id(&mut core);

    // Unknown branch — switch and both merge args list valid branches.
    for cmd in [
        Command::SwitchBranch {
            branch: "nope".to_string(),
        },
        Command::MergeBranch {
            from: "nope".to_string(),
            into: None,
        },
        Command::MergeBranch {
            from: b.clone(),
            into: Some("nope".to_string()),
        },
    ] {
        let name = cmd.name().to_string();
        let e = err(&mut core, cmd);
        assert!(e.contains("list_branches"), "{name}: {e}");
        assert!(e.contains("main"), "{name} lists valid ids: {e}");
        assert!(e.contains(&b), "{name} lists valid ids: {e}");
        assert!(e.contains("\"b\""), "{name} lists valid names: {e}");
    }

    // Merging a branch into itself is refused.
    let e = err(
        &mut core,
        Command::MergeBranch {
            from: b.clone(),
            into: Some(b.clone()),
        },
    );
    assert!(e.contains("itself"), "{e}");

    // Duplicate name — the error lists the existing names.
    let e = err(
        &mut core,
        Command::CreateBranch {
            name: "b".to_string(),
            from_moment: None,
        },
    );
    assert!(e.contains("already exists"), "{e}");
    assert!(e.contains("\"b\""), "{e}");

    // Path-shaped and over-long names are rejected up front.
    for bad in ["a/b", "..", &"x".repeat(65)] {
        let e = err(
            &mut core,
            Command::CreateBranch {
                name: bad.to_string(),
                from_moment: None,
            },
        );
        assert!(!e.is_empty(), "name {bad:?} rejected");
    }

    // Unknown moment — like preview_moment, the error lists valid ids.
    let e = err(
        &mut core,
        Command::CreateBranch {
            name: "c".to_string(),
            from_moment: Some("99999@1".to_string()),
        },
    );
    assert!(e.contains("list_history"), "{e}");
    assert!(e.contains(&moment), "{e} lists a valid id");

    // Switching while a transaction is open is refused — end_tx first.
    // Same for merge (it writes ops).
    dispatch(
        &mut core,
        Command::BeginTx {
            label: "agent turn".to_string(),
        },
    );
    for cmd in [
        Command::SwitchBranch { branch: b.clone() },
        Command::MergeBranch {
            from: b.clone(),
            into: None,
        },
    ] {
        let name = cmd.name().to_string();
        let e = err(&mut core, cmd);
        assert!(e.contains("end_tx"), "{name}: {e}");
    }
    dispatch(&mut core, Command::EndTx {});
}

/// A `switch_branch` to the current branch is a no-op, and
/// `list_branches` reports fork base + live heads.
#[test]
fn list_branches_reports_base_heads_current() {
    let mut core = Core::new_empty();
    let (_track, _pattern, _slot) = beat(&mut core);
    let b = create_branch(&mut core, "b");

    let listed = branches(&mut core);
    assert_eq!(listed["current"], json!("main"));
    let entries = listed["branches"].as_array().expect("branches");
    let by_id = |id: &str| {
        entries
            .iter()
            .find(|e| e["id"] == json!(id))
            .unwrap_or_else(|| panic!("branch {id} listed"))
    };
    let main = by_id("main");
    assert_eq!(main["name"], json!("main"));
    let bb = by_id(&b);
    assert_eq!(bb["name"], json!("b"));
    // b forked at main's frontier: base == the heads main had then,
    // non-empty "<counter>@<peer>" ids.
    let base = bb["base"].as_array().expect("base");
    assert!(!base.is_empty());
    assert!(base.iter().all(|i| i.as_str().unwrap_or("").contains('@')));
    for id in [&main["heads"], &bb["heads"]] {
        let heads = id.as_array().expect("heads");
        assert!(!heads.is_empty());
    }

    // Switching to the current branch is a no-op.
    let v = dispatch(
        &mut core,
        Command::SwitchBranch {
            branch: "main".to_string(),
        },
    );
    assert_eq!(v["already_current"], json!(true));
}

/// The first note's (key 36) stable id in `pattern`.
fn first_note_id(core: &Core, pattern: &str) -> String {
    core.project().patterns[pattern]
        .notes
        .iter()
        .find(|n| n.key == 36)
        .expect("note")
        .id
        .clone()
}

fn set_note_start(core: &mut Core, pattern: &str, note_id: &str, start: u64) {
    dispatch(
        core,
        Command::UpdateNotes {
            pattern: pattern.to_string(),
            updates: vec![NoteUpdate {
                id: note_id.to_string(),
                key: None,
                start: Some(start),
                len: None,
                vel: None,
                detune: None,
            }],
        },
    );
}

fn note_start(core: &Core, pattern: &str, note_id: &str) -> Option<u64> {
    core.project().patterns[pattern]
        .notes
        .iter()
        .find(|n| n.id == note_id)
        .map(|n| n.start)
}

/// M6 done-when: "A conflicting same-note move → 1 conflict reported
/// → resolve → valid." Note N moved to 960 on main and to 1920 on b →
/// merge reports exactly one `"note"` conflict → `resolve_conflict`
/// pick `"theirs"` writes 1920 as one undoable history entry.
#[test]
fn same_note_moved_on_both_branches_one_conflict() {
    let mut core = Core::new_empty();
    let (_track, pattern, _slot) = beat(&mut core);
    let n = first_note_id(&core, &pattern);
    let b = create_branch(&mut core, "b");

    // On main: move N to 960 + an unrelated non-conflicting edit.
    set_note_start(&mut core, &pattern, &n, 960);
    dispatch(&mut core, Command::SetTempo { bpm: 100.0 });

    // On b: move N to 1920 + an unrelated non-conflicting edit.
    dispatch(&mut core, Command::SwitchBranch { branch: b.clone() });
    set_note_start(&mut core, &pattern, &n, 1920);
    dispatch(
        &mut core,
        Command::RenameProject {
            name: "B side".to_string(),
        },
    );

    // Merge b into main — the conflict lives on the live doc.
    dispatch(
        &mut core,
        Command::SwitchBranch {
            branch: "main".to_string(),
        },
    );
    let v = dispatch(
        &mut core,
        Command::MergeBranch {
            from: b.clone(),
            into: None,
        },
    );
    let conflicts = v["conflicts"].as_array().expect("conflicts");
    assert_eq!(conflicts.len(), 1, "exactly one conflict: {conflicts:?}");
    let c = &conflicts[0];
    assert_eq!(c["entity"], json!("note"));
    assert_eq!(c["entity_id"], json!(n));
    assert_eq!(c["kind"], json!("edit"));
    assert_eq!(c["ours"]["start"], json!(960), "ours = main's value");
    assert_eq!(c["theirs"]["start"], json!(1920), "theirs = b's value");
    assert_eq!(c["fields"], json!(["start"]));
    // get_context lists the same open conflict.
    assert_eq!(context(&core)["conflicts"], json!(conflicts.clone()));

    // Loro already picked a winner — remember it for the undo check.
    let merged_start = note_start(&core, &pattern, &n).expect("merged note");

    // Pick theirs: N.start becomes 1920, the conflict is consumed.
    let r = dispatch(
        &mut core,
        Command::ResolveConflict {
            conflict_id: c["id"].as_str().expect("id").to_string(),
            pick: "theirs".to_string(),
        },
    );
    assert_eq!(r["resolved"], c["id"]);
    assert_eq!(note_start(&core, &pattern, &n), Some(1920));
    assert_eq!(context(&core)["conflicts"], json!([]));
    // ONE history entry, labeled for the entity.
    let newest = &history_entries(&mut core)[0];
    assert_eq!(
        newest["message"],
        json!(format!("Resolve conflict: note {n}"))
    );
    // The merged project is valid — materialize warns on anything else.
    let m = core.doc().materialize();
    assert!(m.warnings.is_empty(), "warnings: {:?}", m.warnings);

    // Undo restores Loro's merged value — the resolve was one step.
    dispatch(&mut core, Command::Undo {});
    assert_eq!(note_start(&core, &pattern, &n), Some(merged_start));
}

/// Both sides making the SAME change is not a conflict — only a
/// divergence is.
#[test]
fn same_change_both_sides_is_not_a_conflict() {
    let mut core = Core::new_empty();
    let (_track, pattern, _slot) = beat(&mut core);
    let n = first_note_id(&core, &pattern);
    let b = create_branch(&mut core, "b");

    // Both sides independently move N to 960 and set tempo to 100.
    set_note_start(&mut core, &pattern, &n, 960);
    dispatch(&mut core, Command::SetTempo { bpm: 100.0 });
    dispatch(&mut core, Command::SwitchBranch { branch: b.clone() });
    set_note_start(&mut core, &pattern, &n, 960);
    dispatch(&mut core, Command::SetTempo { bpm: 100.0 });

    dispatch(
        &mut core,
        Command::SwitchBranch {
            branch: "main".to_string(),
        },
    );
    let v = dispatch(
        &mut core,
        Command::MergeBranch {
            from: b.clone(),
            into: None,
        },
    );
    assert_eq!(v["conflicts"], json!([]), "same change is no conflict");
    assert_eq!(context(&core)["conflicts"], json!([]));
    assert_eq!(note_start(&core, &pattern, &n), Some(960));
    assert_eq!(core.project().tempo_bpm, 100.0);
}

/// Deleting an entity on one side while the other edits it is a
/// `delete_vs_edit` conflict; picking the editing side restores the
/// entity with its edits.
#[test]
fn delete_vs_edit_is_a_conflict() {
    let mut core = Core::new_empty();
    let (track, _pattern, _slot) = beat(&mut core);
    let b = create_branch(&mut core, "b");

    // On main: delete the track (its clip, slot and pattern go too).
    dispatch(
        &mut core,
        Command::RemoveTrack {
            track: track.clone(),
        },
    );

    // On b: rename the same track.
    dispatch(&mut core, Command::SwitchBranch { branch: b.clone() });
    dispatch(
        &mut core,
        Command::RenameTrack {
            track: track.clone(),
            name: "Live kit".to_string(),
        },
    );

    dispatch(
        &mut core,
        Command::SwitchBranch {
            branch: "main".to_string(),
        },
    );
    let v = dispatch(
        &mut core,
        Command::MergeBranch {
            from: b.clone(),
            into: None,
        },
    );
    let conflicts = v["conflicts"].as_array().expect("conflicts");
    assert_eq!(conflicts.len(), 1, "one conflict: {conflicts:?}");
    let c = &conflicts[0];
    assert_eq!(c["entity"], json!("track"));
    assert_eq!(c["entity_id"], json!(track));
    assert_eq!(c["kind"], json!("delete_vs_edit"));
    assert_eq!(c["ours"], json!(null), "ours deleted it");
    assert_eq!(c["theirs"]["name"], json!("Live kit"));
    assert_eq!(c["fields"], json!(["name"]));

    // Pick theirs: the track comes back with b's name.
    dispatch(
        &mut core,
        Command::ResolveConflict {
            conflict_id: c["id"].as_str().expect("id").to_string(),
            pick: "theirs".to_string(),
        },
    );
    let project = core.project();
    let t = project
        .tracks
        .iter()
        .find(|t| t.id == track)
        .expect("track restored");
    assert_eq!(t.name, "Live kit");
    assert_eq!(t.clips.len(), 1, "its clip restored too");
    assert_eq!(context(&core)["conflicts"], json!([]));
    let m = core.doc().materialize();
    assert!(m.warnings.is_empty(), "warnings: {:?}", m.warnings);
}

/// `resolve_conflict` errors are written for an LLM: a bad pick names
/// the two valid picks, an unknown id lists the open conflicts, and
/// resolving twice says there are none open.
#[test]
fn resolve_conflict_errors_are_fixable() {
    let mut core = Core::new_empty();
    let (_track, pattern, _slot) = beat(&mut core);
    let n = first_note_id(&core, &pattern);

    // No open conflicts yet — the error says so.
    let e = err(
        &mut core,
        Command::ResolveConflict {
            conflict_id: "cf1".to_string(),
            pick: "ours".to_string(),
        },
    );
    assert!(e.contains("no open conflicts"), "{e}");

    // Build a real conflict (same note moved differently).
    let b = create_branch(&mut core, "b");
    set_note_start(&mut core, &pattern, &n, 960);
    dispatch(&mut core, Command::SwitchBranch { branch: b.clone() });
    set_note_start(&mut core, &pattern, &n, 1920);
    dispatch(
        &mut core,
        Command::SwitchBranch {
            branch: "main".to_string(),
        },
    );
    let v = dispatch(
        &mut core,
        Command::MergeBranch {
            from: b.clone(),
            into: None,
        },
    );
    let id = v["conflicts"][0]["id"].as_str().expect("id").to_string();

    // Bad pick — the error names the two valid picks.
    let e = err(
        &mut core,
        Command::ResolveConflict {
            conflict_id: id.clone(),
            pick: "maybe".to_string(),
        },
    );
    assert!(e.contains("\"ours\""), "{e}");
    assert!(e.contains("\"theirs\""), "{e}");

    // Unknown id — the error lists the open conflict ids.
    let e = err(
        &mut core,
        Command::ResolveConflict {
            conflict_id: "cf99".to_string(),
            pick: "ours".to_string(),
        },
    );
    assert!(e.contains("unknown conflict"), "{e}");
    assert!(e.contains(&id), "{e} lists the open id");

    // Both errors were fixable — the conflict is still open and a
    // correct call resolves it.
    let r = dispatch(
        &mut core,
        Command::ResolveConflict {
            conflict_id: id.clone(),
            pick: "ours".to_string(),
        },
    );
    assert_eq!(r["resolved"], json!(id));
    assert_eq!(r["open_conflicts"], json!(0));

    // Resolving the consumed id now reports no open conflicts.
    let e = err(
        &mut core,
        Command::ResolveConflict {
            conflict_id: id,
            pick: "ours".to_string(),
        },
    );
    assert!(e.contains("no open conflicts"), "{e}");
}
