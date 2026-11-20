//! C-103 M5-3 tests: `add_section`, `update_section`, `remove_section` —
//! validation, no-op behaviour, undo, `get_context` ordering, and the
//! materialize trust boundary for raw doc writes.

use loro::LoroMap;
use rdaw_core::{Command, Core, CoreError, Origin, ProjectDoc, Query, NAME_MAX_CHARS};
use serde_json::json;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

fn add_section(core: &mut Core, name: &str, start: u64, end: u64) -> String {
    core.dispatch(
        Command::AddSection {
            name: name.to_string(),
            start,
            end,
        },
        user(),
    )
    .expect("add_section")
    .value["section_id"]
        .as_str()
        .expect("section_id")
        .to_string()
}

fn err(core: &mut Core, cmd: Command) -> CoreError {
    core.dispatch(cmd, user()).expect_err("command must fail")
}

fn section_names(core: &Core) -> Vec<String> {
    core.project()
        .sections
        .iter()
        .map(|s| s.name.clone())
        .collect()
}

// ---- add_section ----

#[test]
fn add_section_creates_and_sorts_by_start() {
    let mut core = Core::new_empty();

    let hook = add_section(&mut core, "Hook", 15360, 30720);
    let intro = add_section(&mut core, "Intro", 0, 7680);
    let verse = add_section(&mut core, "Verse", 7680, 15360);

    let p = core.project();
    assert_eq!(p.sections.len(), 3);
    // Sorted by start, not insertion order.
    assert_eq!(section_names(&core), ["Intro", "Verse", "Hook"]);
    assert_eq!(p.sections[0].id, intro);
    assert_eq!(p.sections[1].id, verse);
    assert_eq!(p.sections[2].id, hook);
    assert_eq!(
        (p.sections[1].start, p.sections[1].end),
        (7680, 15360),
        "start/end in ticks"
    );
}

#[test]
fn add_section_trims_name_and_allows_overlap() {
    let mut core = Core::new_empty();

    let s = add_section(&mut core, "  Bridge  ", 0, 3840);
    assert_eq!(core.project().sections[0].name, "Bridge");
    assert_eq!(core.project().sections[0].id, s);

    // Overlapping sections are legal — they are ruler labels.
    add_section(&mut core, "Intro-ish", 0, 1920);
    add_section(&mut core, "Same span", 0, 3840);
    assert_eq!(core.project().sections.len(), 3);
}

#[test]
fn add_section_errors() {
    let mut core = Core::new_empty();

    for (start, end, why) in [(100, 100, "equal"), (200, 100, "end before start")] {
        let e = err(
            &mut core,
            Command::AddSection {
                name: "X".to_string(),
                start,
                end,
            },
        );
        assert_eq!(e.code, "invalid_args", "{why}");
        assert!(e.message.contains("end must be > start"), "{why}: {e}");
    }

    for name in ["", "   "] {
        let e = err(
            &mut core,
            Command::AddSection {
                name: name.to_string(),
                start: 0,
                end: 3840,
            },
        );
        assert_eq!(e.code, "invalid_args");
        assert!(e.message.contains("must not be empty"), "{e}");
    }

    let e = err(
        &mut core,
        Command::AddSection {
            name: "x".repeat(NAME_MAX_CHARS + 1),
            start: 0,
            end: 3840,
        },
    );
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("100"), "must state the limit: {e}");

    // Failed commands write nothing.
    assert!(core.project().sections.is_empty());
}

#[test]
fn add_section_undo_removes_it() {
    let mut core = Core::new_empty();
    add_section(&mut core, "Verse", 7680, 15360);
    assert_eq!(core.project().sections.len(), 1);

    let r = core.dispatch(Command::Undo {}, user()).expect("undo");
    assert_eq!(r.value["undone"], json!(true));
    assert!(core.project().sections.is_empty());

    let r = core.dispatch(Command::Redo {}, user()).expect("redo");
    assert_eq!(r.value["redone"], json!(true));
    assert_eq!(core.project().sections.len(), 1);
    assert_eq!(core.project().sections[0].name, "Verse");
}

// ---- update_section ----

#[test]
fn update_section_changes_only_passed_fields() {
    let mut core = Core::new_empty();
    let id = add_section(&mut core, "Verse", 7680, 15360);

    // Rename only.
    let r = core
        .dispatch(
            Command::UpdateSection {
                section: id.clone(),
                name: Some("  Hook  ".to_string()),
                start: None,
                end: None,
            },
            user(),
        )
        .expect("rename");
    assert!(r.changed);
    assert_eq!(r.value, json!({ "section_id": id }));
    let s = &core.project().sections[0];
    assert_eq!((s.name.as_str(), s.start, s.end), ("Hook", 7680, 15360));

    // Move only.
    core.dispatch(
        Command::UpdateSection {
            section: id.clone(),
            name: None,
            start: Some(0),
            end: None,
        },
        user(),
    )
    .expect("move");
    let s = &core.project().sections[0];
    assert_eq!((s.name.as_str(), s.start, s.end), ("Hook", 0, 15360));

    // Resize only.
    core.dispatch(
        Command::UpdateSection {
            section: id.clone(),
            name: None,
            start: None,
            end: Some(3840),
        },
        user(),
    )
    .expect("resize");
    let s = &core.project().sections[0];
    assert_eq!((s.name.as_str(), s.start, s.end), ("Hook", 0, 3840));

    // All three at once.
    core.dispatch(
        Command::UpdateSection {
            section: id.clone(),
            name: Some("Intro".to_string()),
            start: Some(960),
            end: Some(1920),
        },
        user(),
    )
    .expect("all fields");
    let s = &core.project().sections[0];
    assert_eq!((s.name.as_str(), s.start, s.end), ("Intro", 960, 1920));
}

#[test]
fn update_section_effective_range_rule() {
    let mut core = Core::new_empty();
    let id = add_section(&mut core, "Verse", 7680, 15360);

    // Moving only start past the current end errors and names both.
    let e = err(
        &mut core,
        Command::UpdateSection {
            section: id.clone(),
            name: None,
            start: Some(20000),
            end: None,
        },
    );
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("20000"), "{e}");
    assert!(e.message.contains("15360"), "must name current end: {e}");

    // Shrinking only end below the current start errors too.
    let e = err(
        &mut core,
        Command::UpdateSection {
            section: id.clone(),
            name: None,
            start: None,
            end: Some(7680),
        },
    );
    assert_eq!(e.code, "invalid_args");
    // A failed call writes nothing.
    let s = &core.project().sections[0];
    assert_eq!((s.start, s.end), (7680, 15360));

    // ...but moving start + end together to a valid range works.
    core.dispatch(
        Command::UpdateSection {
            section: id,
            name: None,
            start: Some(20000),
            end: Some(27680),
        },
        user(),
    )
    .expect("valid range");
    assert_eq!(
        (
            core.project().sections[0].start,
            core.project().sections[0].end
        ),
        (20000, 27680)
    );
}

#[test]
fn update_section_errors() {
    let mut core = Core::new_empty();
    let id = add_section(&mut core, "Verse", 7680, 15360);

    // No fields at all.
    let e = err(
        &mut core,
        Command::UpdateSection {
            section: id.clone(),
            name: None,
            start: None,
            end: None,
        },
    );
    assert_eq!(e.code, "invalid_args");
    for field in ["name", "start", "end"] {
        assert!(e.message.contains(field), "must list field names: {e}");
    }

    // Unknown id: the error lists every valid id with its name.
    let e = err(
        &mut core,
        Command::UpdateSection {
            section: "bogus".to_string(),
            name: Some("X".to_string()),
            start: None,
            end: None,
        },
    );
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(&id), "must list valid ids: {e}");
    assert!(e.message.contains("Verse"), "must list names: {e}");

    // Empty-name rename.
    let e = err(
        &mut core,
        Command::UpdateSection {
            section: id.clone(),
            name: Some("  ".to_string()),
            start: None,
            end: None,
        },
    );
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("must not be empty"), "{e}");
}

#[test]
fn update_section_noop_and_undo() {
    let mut core = Core::new_empty();
    let id = add_section(&mut core, "Verse", 7680, 15360);

    // Writing the current values is a no-op: changed:false, no undo step.
    let depth = core.undo_count();
    let r = core
        .dispatch(
            Command::UpdateSection {
                section: id.clone(),
                name: Some("Verse".to_string()),
                start: Some(7680),
                end: Some(15360),
            },
            user(),
        )
        .expect("no-op update");
    assert!(!r.changed);
    assert_eq!(core.undo_count(), depth);

    // A real change is ONE undo step restoring all previous values.
    core.dispatch(
        Command::UpdateSection {
            section: id.clone(),
            name: Some("Hook".to_string()),
            start: Some(0),
            end: Some(3840),
        },
        user(),
    )
    .expect("update");
    core.dispatch(Command::Undo {}, user()).expect("undo");
    let s = &core.project().sections[0];
    assert_eq!(
        (s.id.as_str(), s.name.as_str(), s.start, s.end),
        (id.as_str(), "Verse", 7680, 15360)
    );
}

// ---- remove_section ----

#[test]
fn remove_section_removes_only_the_section() {
    let mut core = Core::new_empty();
    add_section(&mut core, "Intro", 0, 7680);
    let b = add_section(&mut core, "Verse", 7680, 15360);

    // A loop region and a project survive a section removal.
    core.dispatch(
        Command::SetLoop {
            start: Some(7680),
            end: Some(15360),
            clear: None,
        },
        user(),
    )
    .expect("set_loop");

    let r = core
        .dispatch(Command::RemoveSection { section: b.clone() }, user())
        .expect("remove_section");
    assert_eq!(r.value, json!({ "removed": true }));
    assert!(r.changed);

    let p = core.project();
    assert_eq!(section_names(&core), ["Intro"]);
    assert_eq!(
        p.loop_region.map(|l| (l.start, l.end)),
        Some((7680, 15360)),
        "loop region is untouched"
    );

    // Undo restores the removed section with its id and range.
    core.dispatch(Command::Undo {}, user()).expect("undo");
    let p = core.project();
    assert_eq!(p.sections.len(), 2);
    let restored = p.sections.iter().find(|s| s.id == b).expect("restored");
    assert_eq!(
        (restored.name.as_str(), restored.start, restored.end),
        ("Verse", 7680, 15360)
    );
}

#[test]
fn remove_section_unknown_id_lists_valid_ids() {
    let mut core = Core::new_empty();
    let id = add_section(&mut core, "Verse", 7680, 15360);

    let e = err(
        &mut core,
        Command::RemoveSection {
            section: "bogus".to_string(),
        },
    );
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(&id), "must list valid ids: {e}");
    assert!(e.message.contains("Verse"), "must list names: {e}");

    // With no sections at all the error says how to create one.
    let mut core = Core::new_empty();
    let e = err(
        &mut core,
        Command::RemoveSection {
            section: "bogus".to_string(),
        },
    );
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("add_section"), "must teach the fix: {e}");
}

// ---- get_context ----

#[test]
fn get_context_lists_sections_sorted_by_start() {
    let mut core = Core::new_empty();
    add_section(&mut core, "Hook", 15360, 30720);
    add_section(&mut core, "Intro", 0, 7680);

    let ctx = core
        .query(Query::GetContext { full: Some(true) })
        .expect("get_context");
    let sections = ctx["project"]["sections"]
        .as_array()
        .expect("sections array");
    assert_eq!(sections.len(), 2);
    assert_eq!(sections[0]["name"], json!("Intro"));
    assert_eq!(sections[0]["start"], json!(0));
    assert_eq!(sections[0]["end"], json!(7680));
    assert_eq!(sections[1]["name"], json!("Hook"));
    // Each carries its id.
    for s in sections {
        assert!(s["id"].as_str().is_some_and(|id| !id.is_empty()));
    }
}

// ---- materialize trust boundary ----

/// A remote/raw write of invalid section data into the Loro doc must
/// not panic materialize: invalid sections drop with a warning, an
/// over-long name clamps, and the valid ones still load sorted.
#[test]
fn materialize_drops_invalid_sections_without_panic() {
    let doc = ProjectDoc::new();
    let root = doc.raw_doc().get_map("project");
    let sections = root.ensure_mergeable_map("sections").unwrap();

    let put = |key: &str, name: &str, start: i64, end: i64| {
        let m = sections.insert_container(key, LoroMap::new()).unwrap();
        m.insert("id", key).unwrap();
        m.insert("name", name).unwrap();
        m.insert("start", start).unwrap();
        m.insert("end", end).unwrap();
    };
    put("s_ok", "Verse", 7680, 15360);
    put("s_early", "Intro", 0, 7680);
    put("s_bad_range", "Bad", 100, 50); // end <= start: dropped
    put("s_empty_name", "", 0, 100); // empty name: dropped
    put("s_neg", "Neg", -5, 100); // negative start: dropped
    let long = sections.insert_container("s_long", LoroMap::new()).unwrap();
    long.insert("id", "s_long").unwrap();
    long.insert("name", "x".repeat(NAME_MAX_CHARS + 40))
        .unwrap();
    long.insert("start", 20000_i64).unwrap();
    long.insert("end", 30000_i64).unwrap();
    // A missing field and a non-map element are both dropped.
    let partial = sections
        .insert_container("s_partial", LoroMap::new())
        .unwrap();
    partial.insert("id", "s_partial").unwrap();
    partial.insert("name", "No end").unwrap();
    partial.insert("start", 0_i64).unwrap();
    sections.insert("junk", "not a map").unwrap();
    doc.raw_doc().commit();

    let m = doc.materialize();
    let names: Vec<&str> = m.project.sections.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names.len(), 3, "valid + truncated survive: {names:?}");
    // Sorted by start; the over-long name clamped to 100 chars.
    assert_eq!(names[0], "Intro");
    assert_eq!(names[1], "Verse");
    assert_eq!(m.project.sections[2].name.chars().count(), NAME_MAX_CHARS);

    // Every invalid entry produced a warning naming it.
    for key in ["s_bad_range", "s_empty_name", "s_neg", "s_partial", "junk"] {
        assert!(
            m.warnings.iter().any(|w| w.contains(key)),
            "expected a warning naming {key}: {:?}",
            m.warnings
        );
    }
    // The "sections" key itself as a non-map warns instead of panicking.
    let doc = ProjectDoc::new();
    doc.raw_doc()
        .get_map("project")
        .insert("sections", "oops")
        .unwrap();
    doc.raw_doc().commit();
    let m = doc.materialize();
    assert!(m.project.sections.is_empty());
    assert!(m.warnings.iter().any(|w| w.contains("sections")));
}
