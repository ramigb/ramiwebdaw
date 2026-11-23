//! App-settings persistence (product.md §6.9): `<dir>/settings.json`
//! holds device selections, engine rate/buffer, latency offset, the
//! display name and library folders; a successful settings command
//! rewrites it, and a restarted dispatcher reloads it. The settings
//! dir is injected — tests never touch the process environment.

use rdaw_core::{AudioDeviceInfo, Core};
use rdaw_headless::dispatch::{Dispatcher, OriginKind};
use rdaw_headless::settings;
use serde_json::json;

fn dispatcher() -> Dispatcher {
    let mut d = Dispatcher::new(Core::new(), None, OriginKind::Agent);
    d.set_audio_devices(vec![
        AudioDeviceInfo {
            id: "out-a".to_string(),
            name: "Out A".to_string(),
            is_default: true,
        },
        AudioDeviceInfo {
            id: "out-b".to_string(),
            name: "Out B".to_string(),
            is_default: false,
        },
    ]);
    d.set_input_devices(vec![
        AudioDeviceInfo {
            id: "in-a".to_string(),
            name: "In A".to_string(),
            is_default: true,
        },
        AudioDeviceInfo {
            id: "in-b".to_string(),
            name: "In B".to_string(),
            is_default: false,
        },
    ]);
    d
}

/// A settings command writes `<dir>/settings.json`; a fresh dispatcher
/// pointed at the same dir reloads every field through the same core
/// setters and reports them in `list_audio_devices` /
/// `list_library_folders`.
#[test]
fn settings_persist_across_restart() {
    let dir = tempfile::TempDir::new().unwrap();
    let folder_dir = tempfile::TempDir::new().unwrap();
    let folder = folder_dir
        .path()
        .canonicalize()
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();

    let mut d = dispatcher();
    d.set_settings_dir(dir.path());
    let r = d.call("set_audio_device", json!({"id": "out-b"})).unwrap();
    assert_eq!(r.value["audio_device"], json!("out-b"));
    d.call("set_input_device", json!({"id": "in-b"})).unwrap();
    let r = d
        .call(
            "set_audio_config",
            json!({"sample_rate": 44100, "buffer_size": 512}),
        )
        .unwrap();
    assert_eq!(r.value["sample_rate"], json!(44100));
    assert_eq!(r.value["buffer_size"], json!(512));
    d.call("set_latency_offset", json!({"ms": 12.5})).unwrap();
    d.call("add_library_folder", json!({"path": folder}))
        .unwrap();

    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(settings::file_path(dir.path())).unwrap())
            .unwrap();
    assert_eq!(saved["output_device"], json!("out-b"));
    assert_eq!(saved["input_device"], json!("in-b"));
    assert_eq!(saved["sample_rate"], json!(44100));
    assert_eq!(saved["buffer_size"], json!(512));
    assert_eq!(saved["latency_offset_ms"], json!(12.5));

    // Restart: a new dispatcher over the same dir reports them all.
    let mut d2 = dispatcher();
    d2.set_settings_dir(dir.path());
    d2.load_settings();
    let v = d2.call("list_audio_devices", json!({})).unwrap();
    assert_eq!(v.value["current"], json!("out-b"), "{v:?}");
    assert_eq!(v.value["current_input"], json!("in-b"), "{v:?}");
    assert_eq!(v.value["sample_rate"], json!(44100), "{v:?}");
    assert_eq!(v.value["buffer_size"], json!(512), "{v:?}");
    assert_eq!(v.value["latency_offset_ms"], json!(12.5), "{v:?}");
    let f = d2.call("list_library_folders", json!({})).unwrap();
    assert!(
        f.value["folders"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p.as_str() == Some(folder.as_str())),
        "{f:?}"
    );
}

/// C-341: `set_display_name` writes settings.json like every other
/// settings command; a restarted dispatcher reloads it and reports it
/// on `list_peers` → `display_name` even with no session live.
#[test]
fn display_name_persists_across_restart() {
    let dir = tempfile::TempDir::new().unwrap();

    let mut d = dispatcher();
    d.set_settings_dir(dir.path());
    let r = d.call("set_display_name", json!({"name": "Sam"})).unwrap();
    assert_eq!(r.value["display_name"], json!("Sam"));

    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(settings::file_path(dir.path())).unwrap())
            .unwrap();
    assert_eq!(saved["display_name"], json!("Sam"));

    // Restart: the name is re-applied and reported back.
    let mut d2 = dispatcher();
    d2.set_settings_dir(dir.path());
    d2.load_settings();
    let v = d2.call("list_peers", json!({})).unwrap();
    assert_eq!(v.value["display_name"], json!("Sam"), "{v:?}");
}

/// C-341: a saved name `set_display_name` would reject (a newline —
/// a control character) is dropped on load while the file's other
/// fields still apply.
#[test]
fn bad_saved_display_name_is_dropped() {
    let dir = tempfile::TempDir::new().unwrap();
    std::fs::write(
        settings::file_path(dir.path()),
        r#"{"display_name":"two\nlines","latency_offset_ms":12.5}"#,
    )
    .unwrap();

    let mut d = dispatcher();
    d.set_settings_dir(dir.path());
    d.load_settings();
    let v = d.call("list_peers", json!({})).unwrap();
    assert_eq!(v.value["display_name"], json!(null), "{v:?}");
    let v = d.call("list_audio_devices", json!({})).unwrap();
    assert_eq!(v.value["latency_offset_ms"], json!(12.5), "{v:?}");
}

/// A corrupt settings.json yields defaults, no panic (untrusted file).
#[test]
fn settings_file_corrupt_is_ignored() {
    let dir = tempfile::TempDir::new().unwrap();
    std::fs::write(settings::file_path(dir.path()), "{not json!!!").unwrap();

    let mut d = dispatcher();
    d.set_settings_dir(dir.path());
    d.load_settings();
    let v = d.call("list_audio_devices", json!({})).unwrap();
    assert_eq!(v.value["current"], json!(null), "{v:?}");
    assert_eq!(v.value["current_input"], json!(null), "{v:?}");
    assert_eq!(v.value["sample_rate"], json!(48000), "{v:?}");
    assert_eq!(v.value["buffer_size"], json!(256), "{v:?}");
    assert_eq!(v.value["latency_offset_ms"], json!(0.0), "{v:?}");
}

/// C-48: launch order is `settings::apply` BEFORE the host injects
/// the device lists — saved selections must survive through
/// `Core::restore_device_selection`, not the commands (which reject a
/// non-null id against an empty list). The restored ids then save
/// back verbatim.
#[test]
fn saved_devices_survive_launch_without_device_list() {
    let dir = tempfile::TempDir::new().unwrap();
    std::fs::write(
        settings::file_path(dir.path()),
        r#"{"output_device":"out-b","input_device":"in-b","sample_rate":44100}"#,
    )
    .unwrap();

    // A core with no device lists injected — exactly launch state.
    let mut core = Core::new();
    settings::apply(&mut core, &settings::load(dir.path()));
    assert_eq!(core.audio_device_id(), Some("out-b"));
    assert_eq!(core.input_device_id(), Some("in-b"));
    assert_eq!(core.audio_sample_rate(), 44_100);

    // A save writes the same selections back — nothing was lost.
    settings::save(dir.path(), &core).unwrap();
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(settings::file_path(dir.path())).unwrap())
            .unwrap();
    assert_eq!(saved["output_device"], json!("out-b"));
    assert_eq!(saved["input_device"], json!("in-b"));
    assert_eq!(saved["sample_rate"], json!(44100));
}

/// With no live output (document-only / silent), `set_audio_config`
/// stores the values but reports `applied:false`.
#[test]
fn set_audio_config_headless_not_applied() {
    let mut d = dispatcher();
    let r = d
        .call(
            "set_audio_config",
            json!({"sample_rate": 44100, "buffer_size": 512}),
        )
        .unwrap();
    assert_eq!(r.value["applied"], json!(false), "{r:?}");
    assert_eq!(r.value["sample_rate"], json!(44100));
    assert_eq!(r.value["buffer_size"], json!(512));
}
