//! C-199 M10-3 tests: `set_energy_points` — the project energy curve
//! stored in the Loro doc (`energy` root map, decimal-tick → f64), its
//! command validation/undo/no-op behaviour, `get_context` exposure,
//! the `energy_at`/`mean_energy` helpers `fill_from_curve` will read,
//! and the materialize trust boundary for raw doc writes.

use loro::LoroMap;
use rdaw_core::{
    energy_at, mean_energy, Command, Core, CoreError, DispatchOk, EnergyPoint, Origin, ProjectDoc,
    Query, ENERGY_POINTS_MAX,
};
use serde_json::json;

fn user() -> Origin {
    Origin::User("test".to_string())
}

fn dispatch(core: &mut Core, cmd: Command) -> Result<DispatchOk, CoreError> {
    core.dispatch(cmd, user())
}

fn pt(tick: u64, value: f32) -> EnergyPoint {
    EnergyPoint { tick, value }
}

fn set_energy(core: &mut Core, points: Vec<EnergyPoint>) -> DispatchOk {
    dispatch(core, Command::SetEnergyPoints { points }).expect("set_energy_points")
}

fn err(core: &mut Core, points: Vec<EnergyPoint>) -> CoreError {
    dispatch(core, Command::SetEnergyPoints { points }).expect_err("command must fail")
}

fn energy_ticks(core: &Core) -> Vec<u64> {
    core.project().energy.iter().map(|p| p.tick).collect()
}

fn dir_str(dir: &std::path::Path) -> String {
    dir.to_string_lossy().into_owned()
}

#[test]
fn set_energy_points_roundtrips_sorted() {
    let mut core = Core::new_empty();
    assert!(core.project().energy.is_empty());

    // Unsorted in → sorted out, in the model and in get_context.
    let r = set_energy(&mut core, vec![pt(7680, 0.9), pt(0, 0.2), pt(3840, 0.5)]);
    assert!(r.changed);
    assert_eq!(r.value, json!({"points": 3}));
    assert_eq!(energy_ticks(&core), [0, 3840, 7680]);

    let ctx = core
        .query(Query::GetContext { full: Some(true) })
        .expect("get_context");
    let got: Vec<(u64, f64)> = ctx["project"]["energy"]
        .as_array()
        .expect("energy array")
        .iter()
        .map(|p| {
            (
                p["tick"].as_u64().expect("tick"),
                p["value"].as_f64().expect("value"),
            )
        })
        .collect();
    assert_eq!(
        got,
        [(0, 0.2f32 as f64), (3840, 0.5), (7680, 0.9f32 as f64)]
    );

    // Rewriting the same curve is a no-op: changed:false, no undo step.
    let r = set_energy(&mut core, vec![pt(0, 0.2), pt(3840, 0.5), pt(7680, 0.9)]);
    assert!(!r.changed);

    // A second curve, then ONE undo restores the first …
    set_energy(&mut core, vec![pt(0, 1.0), pt(15360, 0.0)]);
    assert_eq!(energy_ticks(&core), [0, 15360]);
    core.dispatch(Command::Undo {}, user()).expect("undo");
    assert_eq!(energy_ticks(&core), [0, 3840, 7680]);

    // … and redo brings the second back.
    core.dispatch(Command::Redo {}, user()).expect("redo");
    assert_eq!(energy_ticks(&core), [0, 15360]);

    // An empty list clears the curve; undo restores it.
    set_energy(&mut core, vec![]);
    assert!(core.project().energy.is_empty());
    core.dispatch(Command::Undo {}, user()).expect("undo");
    assert_eq!(core.project().energy.len(), 2);
}

#[test]
fn set_energy_points_rejects_bad_values() {
    let mut core = Core::new_empty();

    // Out-of-range values name the index (caller order) and the value.
    let e = err(&mut core, vec![pt(0, 0.5), pt(3840, 1.5)]);
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("index 1"), "{e}");
    assert!(e.message.contains("1.5"), "{e}");

    let e = err(&mut core, vec![pt(0, -0.1)]);
    assert!(e.message.contains("index 0"), "{e}");
    assert!(e.message.contains("-0.1"), "{e}");

    // Non-finite values reject too (NaN can't ride JSON, but the
    // command type can still carry it).
    let e = err(&mut core, vec![pt(0, f32::NAN)]);
    assert!(e.message.contains("index 0"), "{e}");
    let e = err(&mut core, vec![pt(0, f32::INFINITY)]);
    assert!(e.message.contains("index 0"), "{e}");

    // Duplicate ticks name the tick (unsorted input is still caught).
    let e = err(&mut core, vec![pt(960, 0.1), pt(3840, 0.5), pt(960, 0.9)]);
    assert!(e.message.contains("960"), "{e}");
    assert!(e.message.contains("once"), "{e}");

    // Above the cap the error names it.
    let many: Vec<EnergyPoint> = (0..=ENERGY_POINTS_MAX as u64)
        .map(|t| pt(t * 240, 0.5))
        .collect();
    let e = err(&mut core, many);
    assert!(e.message.contains(&ENERGY_POINTS_MAX.to_string()), "{e}");

    // Failed commands wrote nothing.
    assert!(core.project().energy.is_empty());
}

/// A remote/raw write of invalid energy data into the Loro doc must
/// not panic materialize: non-numeric keys and non-finite/non-numeric
/// values drop with a warning, out-of-range values clamp, points come
/// out sorted and capped at ENERGY_POINTS_MAX.
#[test]
fn energy_materialize_drops_garbage() {
    let doc = ProjectDoc::new();
    let root = doc.raw_doc().get_map("project");
    let em = root.ensure_mergeable_map("energy").unwrap();

    em.insert("junk-key", 0.5).unwrap(); // non-numeric key: dropped
    em.insert("-5", 0.5).unwrap(); // negative-ish key: dropped
    em.insert("1.5", 0.5).unwrap(); // fractional key: dropped
    em.insert("100", "loud").unwrap(); // non-numeric value: dropped
    em.insert("200", f64::NAN).unwrap(); // non-finite: dropped
    em.insert("300", f64::INFINITY).unwrap(); // non-finite: dropped
    let nested = em.insert_container("400", LoroMap::new()).unwrap(); // container: dropped
    nested.insert("x", 1).unwrap();
    em.insert("0", -0.4).unwrap(); // clamps to 0.0
    em.insert("3840", 0.5).unwrap(); // valid
    em.insert("7680", 1.7).unwrap(); // clamps to 1.0
                                     // Past the cap: the lowest ticks survive.
    for t in 0..ENERGY_POINTS_MAX as u64 + 20 {
        em.insert(&(100_000 + t * 10).to_string(), 0.7).unwrap();
    }
    doc.raw_doc().commit();

    let m = doc.materialize();
    let pts = &m.project.energy;
    assert_eq!(pts.len(), ENERGY_POINTS_MAX);
    assert!(pts.windows(2).all(|w| w[0].tick < w[1].tick));
    assert_eq!((pts[0].tick, pts[0].value), (0, 0.0));
    assert_eq!((pts[1].tick, pts[1].value), (3840, 0.5));
    assert_eq!((pts[2].tick, pts[2].value), (7680, 1.0));

    for bad in ["junk-key", "-5", "1.5", "100", "200", "300", "400"] {
        assert!(
            m.warnings.iter().any(|w| w.contains(bad)),
            "expected a warning naming {bad}: {:?}",
            m.warnings
        );
    }
    assert!(
        m.warnings.iter().any(|w| w.contains("truncated")),
        "expected a cap warning: {:?}",
        m.warnings
    );

    // The "energy" key itself holding a non-map warns, never panics.
    let doc2 = ProjectDoc::new();
    doc2.raw_doc()
        .get_map("project")
        .insert("energy", "junk")
        .unwrap();
    doc2.raw_doc().commit();
    let m2 = doc2.materialize();
    assert!(m2.project.energy.is_empty());
    assert!(
        m2.warnings.iter().any(|w| w.contains("energy")),
        "{:?}",
        m2.warnings
    );

    // … and the command recovers from that foreign value (deletes it,
    // installs the mergeable map, writes the curve).
    let mut core = Core::new_empty();
    core.doc()
        .raw_doc()
        .get_map("project")
        .insert("energy", "junk")
        .unwrap();
    core.doc().raw_doc().commit();
    set_energy(&mut core, vec![pt(0, 0.5)]);
    assert_eq!(energy_ticks(&core), [0]);
}

/// C-218: doc ticks are i64 — a remote op could plant an energy key
/// above i64::MAX (commands bound ticks there). Materialize must drop
/// it with one warning naming the i64 range, never panic, and keep
/// the valid points.
#[test]
fn energy_materialize_drops_ticks_above_i64_max() {
    let doc = ProjectDoc::new();
    let root = doc.raw_doc().get_map("project");
    let em = root.ensure_mergeable_map("energy").unwrap();
    em.insert("3840", 0.5).unwrap();
    let over = (i64::MAX as u64 + 1).to_string();
    em.insert(&over, 0.9).unwrap();
    doc.raw_doc().commit();

    let m = doc.materialize();
    assert_eq!(m.project.energy.len(), 1, "{:?}", m.project.energy);
    assert_eq!(m.project.energy[0].tick, 3840);
    assert_eq!(
        m.warnings.len(),
        1,
        "exactly one drop warning: {:?}",
        m.warnings
    );
    assert!(
        m.warnings[0].contains(&over),
        "names the bad key: {}",
        m.warnings[0]
    );
    assert!(
        m.warnings[0].contains(&i64::MAX.to_string()),
        "names the i64 range: {}",
        m.warnings[0]
    );
}

#[test]
fn mean_energy_is_exact() {
    // A linear ramp 0 → 1 over one bar.
    let ramp = vec![pt(0, 0.0), pt(3840, 1.0)];

    // Exact trapezoid means — no sampling error.
    assert_eq!(mean_energy(&ramp, 0, 3840), 0.5);
    assert_eq!(mean_energy(&ramp, 1920, 3840), 0.75);
    assert_eq!(mean_energy(&ramp, 0, 1920), 0.25);
    // A sub-range inside one segment stays exact.
    assert!((mean_energy(&ramp, 960, 1920) - 0.375).abs() < 1e-6);

    // After the last point the curve holds flat at its value.
    assert_eq!(mean_energy(&ramp, 3840, 7680), 1.0);
    // A range straddling the hold mixes ramp-end and flat tail:
    // (0.75+1)/2 over 2880–3840 + 1.0 over 3840–5760 = 2760/2880.
    assert!((mean_energy(&ramp, 2880, 5760) - (2760.0 / 2880.0) as f32).abs() < 1e-6);

    // A two-segment triangle averages to its geometric mean.
    let tri = vec![pt(0, 0.0), pt(3840, 1.0), pt(7680, 0.0)];
    assert!((mean_energy(&tri, 0, 7680) - 0.5).abs() < 1e-6);
    assert!((mean_energy(&tri, 1920, 5760) - 0.75).abs() < 1e-6);

    // energy_at: linear inside, ends held, empty → 0.
    assert_eq!(energy_at(&ramp, 1920), 0.5);
    assert_eq!(energy_at(&ramp, 3840), 1.0);
    assert_eq!(energy_at(&ramp, 999_999), 1.0);
    assert_eq!(energy_at(&[pt(480, 0.4)], 0), 0.4);
    assert_eq!(energy_at(&[], 0), 0.0);
    assert_eq!(mean_energy(&[], 0, 3840), 0.0);

    // Degenerate ranges read the point value at `start`.
    assert_eq!(mean_energy(&ramp, 1920, 1920), 0.5);
    assert_eq!(mean_energy(&ramp, 2000, 1000), energy_at(&ramp, 2000));
}

#[test]
fn energy_survives_save_and_open() {
    let mut core = Core::new_empty();
    let curve = vec![pt(0, 0.1), pt(7680, 0.8), pt(15360, 0.3)];
    set_energy(&mut core, curve.clone());

    let tmp = tempfile::TempDir::new().unwrap();
    dispatch(
        &mut core,
        Command::SaveProject {
            path: Some(dir_str(tmp.path())),
        },
    )
    .unwrap();

    let mut loaded = Core::new();
    dispatch(
        &mut loaded,
        Command::OpenProject {
            path: dir_str(tmp.path()),
        },
    )
    .unwrap();
    assert_eq!(loaded.project().energy, curve);
}
