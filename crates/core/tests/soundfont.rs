//! `set_soundfont` / `list_soundfont_presets` and the `"soundfont"`
//! library entry kind, using the bundled GM font as a user font.

use std::fs;
use std::path::Path;

use rdaw_core::{Command, Core, Instrument, Origin, Query, TrackKind};
use tempfile::TempDir;

const GM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/gm/Jnsgm2.sf2");

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

fn new_track(core: &mut Core) -> String {
    core.dispatch(
        Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: Some("synth_basic".to_string()),
            name: None,
            index: None,
        },
        user(),
    )
    .expect("add_track")
    .value["track_id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn instrument(core: &Core, track: &str) -> Instrument {
    let p = core.project();
    match &p.tracks.iter().find(|t| t.id == track).unwrap().kind {
        TrackKind::Instrument { instrument } => instrument.clone(),
        _ => panic!("instrument track"),
    }
}

fn set(
    core: &mut Core,
    track: &str,
    path: Option<&str>,
    bank: Option<u16>,
    preset: Option<u8>,
) -> Result<rdaw_core::DispatchOk, rdaw_core::CoreError> {
    core.dispatch(
        Command::SetSoundfont {
            track: track.to_string(),
            path: path.map(str::to_string),
            bank,
            preset,
        },
        user(),
    )
}

#[test]
fn set_soundfont_loads_a_font_switches_presets_and_undoes() {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("My Font.sf2");
    fs::copy(GM, &src).unwrap();
    let mut core = Core::new_empty();
    let t = new_track(&mut core);

    set(&mut core, &t, Some(src.to_str().unwrap()), None, None).expect("loads");
    let Instrument::SoundFont {
        font,
        name,
        bank,
        preset,
        preset_name,
    } = instrument(&core, &t)
    else {
        panic!("soundfont instrument")
    };
    assert_eq!((bank, preset, name.as_str()), (0, 0, "My Font.sf2"));
    assert!(!preset_name.is_empty());
    assert!(
        core.media_dir().join(&font).is_file(),
        "font copied into media by hash"
    );

    // Preset change without a path keeps the font.
    set(&mut core, &t, None, Some(0), Some(40)).expect("preset change");
    let Instrument::SoundFont {
        font: f2, preset, ..
    } = instrument(&core, &t)
    else {
        panic!()
    };
    assert_eq!((f2.as_str(), preset), (font.as_str(), 40));
    // A drum kit bank.
    set(&mut core, &t, None, Some(128), Some(0)).expect("drum kit");

    // A preset the font lacks lists the valid ones.
    let e = set(&mut core, &t, None, Some(7), Some(99)).unwrap_err();
    assert!(e.message.contains("0:0 "), "{}", e.message);

    let v = core
        .query(Query::ListSoundfontPresets {
            track: Some(t.clone()),
            path: None,
        })
        .unwrap();
    assert!(v["presets"].as_array().unwrap().len() >= 128);
    assert!(v["presets"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["drums"] == true));

    core.dispatch(Command::Undo {}, user()).expect("undo");
    let Instrument::SoundFont { bank, preset, .. } = instrument(&core, &t) else {
        panic!()
    };
    assert_eq!((bank, preset), (0, 40));
}

#[test]
fn a_soundfont_survives_save_and_open() {
    let dir = TempDir::new().unwrap();
    let mut core = Core::new_empty();
    let t = new_track(&mut core);
    set(&mut core, &t, Some(GM), Some(0), Some(40)).expect("loads");
    let proj = dir.path().join("song");
    core.dispatch(
        Command::SaveProject {
            path: Some(proj.to_string_lossy().into_owned()),
        },
        user(),
    )
    .expect("save");
    let mut opened = Core::new_empty();
    opened
        .dispatch(
            Command::OpenProject {
                path: proj.to_string_lossy().into_owned(),
            },
            user(),
        )
        .expect("open");
    let Instrument::SoundFont { font, preset, .. } = instrument(&opened, &t) else {
        panic!()
    };
    assert_eq!(preset, 40);
    assert!(
        opened.media_dir().join(&font).is_file(),
        "font blob saved with the project"
    );
    opened
        .query(Query::ListSoundfontPresets {
            track: Some(t.clone()),
            path: None,
        })
        .expect("presets still readable after open");
}

#[test]
fn set_soundfont_errors_teach_the_fix() {
    let mut core = Core::new_empty();
    let t = new_track(&mut core);
    let e = set(&mut core, &t, None, Some(0), Some(0)).unwrap_err();
    assert!(e.message.contains("pass \"path\""), "{}", e.message);
    let e = set(&mut core, &t, Some("/nope/x.sf2"), None, None).unwrap_err();
    assert!(e.message.contains("not an existing file"), "{}", e.message);
    let dir = TempDir::new().unwrap();
    let bad = dir.path().join("bad.sf2");
    fs::write(&bad, b"RIFF....WAVE").unwrap();
    let e = set(&mut core, &t, Some(bad.to_str().unwrap()), None, None).unwrap_err();
    assert_eq!(e.code, "unsupported_soundfont");
    assert!(
        matches!(instrument(&core, &t), Instrument::Synth { .. }),
        "failed load changes nothing"
    );
}

#[test]
fn library_lists_sf2_as_soundfont() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("piano.sf2"), b"x").unwrap();
    let mut core = Core::new_empty();
    let root = core
        .dispatch(
            Command::AddLibraryFolder {
                path: dir.path().to_string_lossy().into_owned(),
            },
            user(),
        )
        .unwrap()
        .value["folders"][0]
        .as_str()
        .unwrap()
        .to_string();
    let v = core.query(Query::ListLibraryDir { path: root }).unwrap();
    assert_eq!(v["entries"][0]["kind"], "soundfont");
    let _ = Path::new(GM);
}
