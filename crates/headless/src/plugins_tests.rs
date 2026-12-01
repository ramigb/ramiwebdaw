//! The rack and its tools, over a fake backend.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use rdaw_core::{Core, Origin};
use rdaw_engine::PluginClock;
use serde_json::json;

use super::*;
use crate::dispatch::{Dispatcher, OriginKind};

const FX: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const SYNTH: &str = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";

#[derive(Debug, Default)]
struct Fake {
    value: Mutex<f64>,
    edited: AtomicBool,
}

impl PluginProcessor for Fake {
    fn process(&self, buf: &mut [f32], notes: &[PluginNote], _: bool, _: PluginClock) {
        let v = *self.value.lock().unwrap() as f32;
        for s in buf.iter_mut() {
            *s *= v;
        }
        for n in notes {
            buf[n.offset as usize * 2] = 0.5;
        }
    }
}

impl HostedPlugin for Fake {
    /// "Gain" (id 7, live) then 99 "Band N" params (ids 100–198), so
    /// get_plugin pages past its 64-param cap.
    fn params(
        &self,
        filter: &str,
        ids: &[u32],
        offset: usize,
        max: usize,
    ) -> (Vec<HostParam>, usize) {
        let value = *self.value.lock().unwrap();
        let all = std::iter::once((7, "Gain".to_string(), value, 1.0))
            .chain((0..99).map(|n| (100 + n, format!("Band {n}"), 0.5, 0.5)));
        let hits: Vec<_> = all
            .filter(|(id, name, ..)| {
                (ids.is_empty() || ids.contains(id))
                    && name.to_lowercase().contains(&filter.to_lowercase())
            })
            .collect();
        let total = hits.len();
        let list = hits
            .into_iter()
            .skip(offset)
            .take(max)
            .map(|(id, name, value, default)| HostParam {
                id: id.to_string(),
                name,
                value,
                display: format!("{value:.2}"),
                default,
            })
            .collect();
        (list, total)
    }
    fn has_param(&self, id: u32) -> bool {
        id == 7 || (100..199).contains(&id)
    }
    fn set_params(&self, values: &[(u32, f64)]) {
        for (id, v) in values {
            if *id == 7 {
                *self.value.lock().unwrap() = *v;
            }
        }
    }
    fn save_state(&self) -> Result<Vec<u8>, String> {
        Ok(self.value.lock().unwrap().to_le_bytes().to_vec())
    }
    fn load_state(&self, state: &[u8]) -> Result<(), String> {
        let b = state.try_into().map_err(|_| "bad state")?;
        *self.value.lock().unwrap() = f64::from_le_bytes(b);
        Ok(())
    }
    fn take_edited(&self) -> bool {
        self.edited.swap(false, Ordering::SeqCst)
    }
    fn has_window(&self) -> bool {
        false
    }
    fn open_window(&self) -> Result<(), String> {
        Err("no window".into())
    }
    fn audition(&self, _: PluginNote<'static>) {}
}

#[derive(Default)]
struct FakeBackend {
    loads: AtomicUsize,
    last: Mutex<Option<Arc<Fake>>>,
}

impl PluginBackend for FakeBackend {
    fn load(
        &self,
        path: &Path,
        _: &str,
        _: u32,
        offline: bool,
    ) -> Result<Arc<dyn HostedPlugin>, String> {
        assert_eq!(path, Path::new("/scanned/ok.vst3"), "only scanned paths");
        let f = Arc::new(Fake::default());
        *f.value.lock().unwrap() = 1.0;
        if !offline {
            self.loads.fetch_add(1, Ordering::SeqCst);
            *self.last.lock().unwrap() = Some(f.clone());
        }
        Ok(f)
    }
    fn files(&self) -> Vec<PathBuf> {
        vec!["/scanned/ok.vst3".into(), "/scanned/bad.vst3".into()]
    }
    fn probe(&self, path: &Path) -> Result<Vec<PluginInfo>, String> {
        if path.ends_with("bad.vst3") {
            return Err("crashed".into());
        }
        let info = |uid: &str, name: &str, instrument| PluginInfo {
            uid: uid.into(),
            name: name.into(),
            vendor: "Test".into(),
            instrument,
        };
        Ok(vec![info(FX, "Squash", false), info(SYNTH, "Keys", true)])
    }
}

fn setup() -> (Dispatcher, Arc<FakeBackend>, String) {
    let backend = Arc::new(FakeBackend::default());
    let mut d = Dispatcher::new(Core::new(), None, OriginKind::User);
    d.set_plugin_backend(backend.clone());
    d.call("scan_plugins", json!({})).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let v = d.call("list_plugins", json!({})).unwrap().value;
        if v["scanning"] == json!(false) && v["scanned"] == json!(2) {
            assert_eq!(v["failed"], json!(["bad"]));
            assert_eq!(v["plugins"].as_array().unwrap().len(), 2);
            assert!(!v.to_string().contains("/scanned"), "paths stay local");
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    let track = d.project_for_engine().tracks[0].id.clone();
    (d, backend, track)
}

fn last(b: &FakeBackend) -> Arc<Fake> {
    b.last.lock().unwrap().clone().unwrap()
}

fn add_fx(d: &mut Dispatcher, track: &str) -> String {
    let v = d
        .call(
            "add_plugin_effect",
            json!({"track":track,"plugin":FX.to_lowercase()}),
        )
        .unwrap()
        .value;
    v["effect_id"].as_str().unwrap().to_string()
}

#[test]
fn params_apply_in_place_and_undo_restores_defaults() {
    let (mut d, b, track) = setup();
    let id = add_fx(&mut d, &track);
    let v = d.call("get_plugin", json!({"id":id})).unwrap().value;
    assert_eq!(
        (&v["status"], &v["name"]),
        (&json!("ready"), &json!("Squash"))
    );

    d.call(
        "set_plugin_param",
        json!({"id":id,"param":"7","value":0.25}),
    )
    .unwrap();
    d.call("get_plugin", json!({"id":id})).unwrap();
    assert_eq!(*last(&b).value.lock().unwrap(), 0.25);
    assert_eq!(b.loads.load(Ordering::SeqCst), 1, "no reload for a param");

    d.call("undo", json!({})).unwrap();
    let v = d.call("get_plugin", json!({"id":id})).unwrap().value;
    assert_eq!(v["params"][0]["value"], json!(1.0));

    let e = d
        .call("set_plugin_param", json!({"id":id,"param":"8","value":0.5}))
        .unwrap_err();
    assert!(e.message.contains("7 (Gain)"), "{}", e.message);
    let e = d
        .call("set_plugin_param", json!({"id":id,"param":"7","value":2}))
        .unwrap_err();
    assert!(e.message.contains("between 0 and 1"));
    let e = d
        .call("add_plugin_effect", json!({"track":track,"plugin":SYNTH}))
        .unwrap_err();
    assert!(e.message.contains(FX), "lists effects: {}", e.message);
    // The built-in param tool points at the right one, never panics.
    let e = d
        .call(
            "set_effect_param",
            json!({"track":track,"effect":id,"param":"x","value":0}),
        )
        .unwrap_err();
    assert!(e.message.contains("set_plugin_param"));
}

#[test]
fn window_edits_become_one_undo_step_and_survive_save_and_reopen() {
    let (mut d, b, track) = setup();
    let id = add_fx(&mut d, &track);
    d.call("get_plugin", json!({"id":id})).unwrap();
    *last(&b).value.lock().unwrap() = 0.4;
    last(&b).edited.store(true, Ordering::SeqCst);

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p");
    d.call("save_project", json!({"path":path})).unwrap();
    // The blob is in the project but never in a tool reply.
    let project = d.project_for_engine();
    let state = project.plugins()[0].plugin.state.clone().unwrap();
    let ctx = d.call("get_track", json!({"track":track})).unwrap().value;
    assert!(ctx.to_string().contains(FX) && !ctx.to_string().contains(&state));

    d.call("new_project", json!({})).unwrap();
    d.call("open_project", json!({"path":path})).unwrap();
    let v = d.call("get_plugin", json!({"id":id})).unwrap().value;
    assert_eq!(v["params"][0]["value"], json!(0.4));
}

#[test]
fn undo_right_after_a_window_edit_undoes_that_edit() {
    let (mut d, b, track) = setup();
    let id = add_fx(&mut d, &track);
    d.call("get_plugin", json!({"id":id})).unwrap();
    *last(&b).value.lock().unwrap() = 0.4;
    last(&b).edited.store(true, Ordering::SeqCst);
    d.call("undo", json!({})).unwrap();
    let v = d.call("get_plugin", json!({"id":id})).unwrap().value;
    assert_eq!(v["params"][0]["value"], json!(1.0));
}

#[test]
fn a_missing_plugin_keeps_its_slot_and_says_so() {
    let (mut d, _, track) = setup();
    let id = add_fx(&mut d, &track);
    d.set_plugin_backend(Arc::new(FakeBackend::default()));
    let v = d.call("get_plugin", json!({"id":id})).unwrap().value;
    assert_eq!(v["status"], json!("missing"));
    assert_eq!(
        v["message"],
        json!("Squash is not installed on this computer.")
    );
    // Its stored params still edit and survive.
    d.call("set_plugin_param", json!({"id":id,"param":"7","value":0.1}))
        .unwrap();
    let e = d.call("open_plugin", json!({"id":id})).unwrap_err();
    assert!(e.message.contains("not installed"));
}

#[test]
fn a_peers_plugin_stays_unloaded_until_allowed() {
    let (mut d, b, track) = setup();
    // As if the slot and its state had just arrived from a peer.
    let id = add_fx(&mut d, &track);
    let project = d.project_for_engine();
    d.rack_for_test().block_foreign(&project);
    let v = d.call("get_plugin", json!({"id":id})).unwrap().value;
    assert_eq!(v["status"], json!("blocked"));
    let e = d.call("open_plugin", json!({"id":id})).unwrap_err();
    assert_eq!(e.code, "plugin_blocked");
    assert!(d.rack_for_test().offline(&project, 48_000).is_empty());
    assert_eq!(b.loads.load(Ordering::SeqCst), 0, "no native code ran");

    d.call("allow_plugin", json!({"id":id})).unwrap();
    let v = d.call("get_plugin", json!({"id":id})).unwrap().value;
    assert_eq!(v["status"], json!("ready"));
    // Loaded and unchanged: a later remote burst leaves it alone.
    let project = d.project_for_engine();
    d.rack_for_test().block_foreign(&project);
    let v = d.call("get_plugin", json!({"id":id})).unwrap().value;
    assert_eq!(v["status"], json!("ready"));
}

#[test]
fn offline_render_plays_a_plugin_instrument() {
    let (mut d, _, track) = setup();
    d.call(
        "set_plugin_instrument",
        json!({"track":track,"plugin":SYNTH}),
    )
    .unwrap();
    let p = d
        .call("create_pattern", json!({"track":track}))
        .unwrap()
        .value;
    let pattern = p["pattern_id"].as_str().unwrap().to_string();
    d.call(
        "add_notes",
        json!({"pattern":pattern,"notes":[{"key":60,"start":0,"len":240}]}),
    )
    .unwrap();
    d.call(
        "add_pattern_clip",
        json!({"track":track,"pattern":pattern,"start":0}),
    )
    .unwrap();
    let v = d
        .call("render_and_analyze", json!({"features":["peak_db"]}))
        .unwrap()
        .value;
    assert!(v["peak_db"].as_f64().unwrap() > -20.0, "{v}");
}

#[test]
fn garbage_plugin_docs_never_panic_or_load() {
    // A path where a class id belongs is dropped at materialize.
    let mut core = Core::new();
    let track = core.project().tracks[0].id.clone();
    core.set_plugins(vec![PluginInfo {
        uid: "C:/evil.vst3".into(),
        name: "x".into(),
        vendor: "x".into(),
        instrument: false,
    }]);
    let cmd = serde_json::from_value(
        json!({"cmd":"add_plugin_effect","args":{"track":track,"plugin":"C:/evil.vst3"}}),
    )
    .unwrap();
    let _ = core.dispatch(cmd, Origin::User("t".into()));
    assert!(core.project().plugins().is_empty());
}

#[test]
fn get_plugin_pages_past_64_and_looks_up_exact_ids() {
    let (mut d, _b, track) = setup();
    let id = add_fx(&mut d, &track);
    let v = d.call("get_plugin", json!({"id":id})).unwrap().value;
    assert_eq!(v["total_params"], json!(100));
    assert_eq!(v["params"].as_array().unwrap().len(), 64);
    assert_eq!(v["next_offset"], json!(64));

    let v = d
        .call("get_plugin", json!({"id":id,"offset":64}))
        .unwrap()
        .value;
    assert_eq!(v["params"].as_array().unwrap().len(), 36);
    assert_eq!(v["params"][35]["name"], json!("Band 98"));
    assert_eq!(v["next_offset"], json!(null));

    let v = d
        .call("get_plugin", json!({"id":id,"ids":["150","7"]}))
        .unwrap()
        .value;
    let names: Vec<&str> = v["params"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Gain", "Band 50"]);

    let e = d
        .call("get_plugin", json!({"id":id,"ids":["7","9999","x"]}))
        .unwrap_err();
    assert!(
        e.message.contains("9999, x") && e.message.contains("filter"),
        "{}",
        e.message
    );
    let e = d
        .call("get_plugin", json!({"id":id,"offset":100}))
        .unwrap_err();
    assert!(e.message.contains("0–99"), "{}", e.message);
}
