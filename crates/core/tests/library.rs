//! M2-5 acceptance tests: `add_library_folder` / `remove_library_folder`,
//! `list_library_folders`, and `search_samples` name mode — including the
//! "kit kicks rank first" done-when (docs/milestones.md:59-67,
//! docs/product.md:150-158, docs/architecture.md:113).

use std::fs;
use std::path::Path;

use rdaw_core::{Command, Core, CoreError, Origin, Query};
use serde_json::Value;
use tempfile::TempDir;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

fn add_folder(core: &mut Core, dir: &Path) -> Value {
    core.dispatch(
        Command::AddLibraryFolder {
            path: dir.to_string_lossy().into_owned(),
        },
        user(),
    )
    .expect("add_library_folder")
    .value
}

fn search(
    core: &Core,
    query: &str,
    mode: Option<&str>,
    kind: Option<&str>,
    limit: Option<u64>,
) -> Result<Value, CoreError> {
    core.query(Query::SearchSamples {
        query: query.to_string(),
        mode: mode.map(str::to_string),
        kind: kind.map(str::to_string),
        limit,
    })
}

fn names(results: &[Value]) -> Vec<&str> {
    results
        .iter()
        .map(|r| r["name"].as_str().unwrap())
        .collect()
}

#[test]
fn search_kick_ranks_kit_kicks_first() {
    let dir = TempDir::new().unwrap();
    for f in ["Kick_01.wav", "kick.wav", "my kicker loop.wav", "snare.wav"] {
        fs::write(dir.path().join(f), b"x").unwrap();
    }
    let mut core = Core::new_empty();
    let v = add_folder(&mut core, dir.path());
    assert_eq!(v["folders"].as_array().unwrap().len(), 1);

    let r = search(&core, "kick", None, None, None).expect("search_samples");
    let results = r["results"].as_array().unwrap();
    // The two kit kicks top the list — kit beats folder on score ties,
    // "kick" before "kick_808" on the shorter-name tie.
    assert_eq!(results[0]["source"], "kit");
    assert_eq!(results[0]["sample"], "kit:kick");
    assert_eq!(results[0]["kind"], "kick");
    assert_eq!(results[1]["source"], "kit");
    assert_eq!(results[1]["sample"], "kit:kick_808");

    // Folder kick files follow: same-score "kick" before "Kick_01"
    // (shorter name), then the prefix-only "my kicker loop".
    assert_eq!(
        names(results),
        ["kick", "kick_808", "kick", "Kick_01", "my kicker loop"]
    );
    assert_eq!(r["total"], 5);

    // snare.wav has no "kick" hit and is excluded.
    assert!(!names(results).contains(&"snare"));

    // Folder hits carry a kind guess and an absolute path.
    for hit in results.iter().filter(|h| h["source"] == "folder") {
        assert_eq!(hit["kind"], "kick");
        assert!(Path::new(hit["path"].as_str().unwrap()).is_absolute());
        assert!(hit.get("sample").is_none());
    }
    for hit in results.iter().filter(|h| h["source"] == "kit") {
        assert!(hit.get("path").is_none());
    }
}

#[test]
fn search_kind_filter() {
    let dir = TempDir::new().unwrap();
    for f in ["loop_kick.wav", "loop_snare.wav", "loop_hat.flac"] {
        fs::write(dir.path().join(f), b"x").unwrap();
    }
    let mut core = Core::new_empty();
    add_folder(&mut core, dir.path());

    // "loop" hits every file's exact "loop" token; kind narrows it.
    let r = search(&core, "loop", None, Some("hat"), None).unwrap();
    assert_eq!(names(r["results"].as_array().unwrap()), ["loop_hat"]);
    assert_eq!(r["results"][0]["source"], "folder");
    assert_eq!(r["results"][0]["kind"], "hat");
    assert_eq!(r["total"], 1);

    let r = search(&core, "loop", None, Some("snare"), None).unwrap();
    assert_eq!(names(r["results"].as_array().unwrap()), ["loop_snare"]);

    let r = search(&core, "loop", None, Some("kick"), None).unwrap();
    assert_eq!(names(r["results"].as_array().unwrap()), ["loop_kick"]);

    // The kit has no "loop" names, so an unfiltered search is folder-only.
    let r = search(&core, "loop", None, None, None).unwrap();
    assert_eq!(r["total"], 3);

    // Kit kinds are guessed too: rim and shaker are "perc".
    let r = search(&core, "rim", None, Some("perc"), None).unwrap();
    assert_eq!(names(r["results"].as_array().unwrap()), ["rim"]);
    let r = search(&core, "shaker", None, Some("perc"), None).unwrap();
    assert_eq!(names(r["results"].as_array().unwrap()), ["shaker"]);

    // Unknown kind errors and lists the valid ones.
    let err = search(&core, "loop", None, Some("brass"), None).unwrap_err();
    assert!(err.message.contains("brass"), "{}", err.message);
    for k in [
        "kick", "snare", "clap", "hat", "cymbal", "tom", "perc", "other",
    ] {
        assert!(err.message.contains(k), "{} missing {}", err.message, k);
    }
}

#[test]
fn search_vibe_mode_errors_with_fix() {
    let core = Core::new_empty();
    for mode in ["vibe", "both"] {
        let err = search(&core, "kick", Some(mode), None, None).unwrap_err();
        assert!(err.message.contains("CLAP"), "{}", err.message);
        assert!(
            err.message.contains("\"name\""),
            "error must point at the working mode: {}",
            err.message
        );
    }
    // A misspelled mode also lists the valid ones.
    let err = search(&core, "kick", Some("namee"), None, None).unwrap_err();
    assert!(err.message.contains("\"name\""), "{}", err.message);
}

#[test]
fn add_library_folder_rejects_missing_dir() {
    let mut core = Core::new_empty();

    let missing = "/definitely/not/a/real-dir-rdaw-c54";
    let err = core
        .dispatch(
            Command::AddLibraryFolder {
                path: missing.to_string(),
            },
            user(),
        )
        .unwrap_err();
    assert!(err.message.contains(missing), "{}", err.message);
    assert!(err.message.contains("exist"), "{}", err.message);

    // An existing file is not a directory.
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("a.wav");
    fs::write(&file, b"x").unwrap();
    let err = core
        .dispatch(
            Command::AddLibraryFolder {
                path: file.to_string_lossy().into_owned(),
            },
            user(),
        )
        .unwrap_err();
    assert!(err.message.contains("directory"), "{}", err.message);

    // Adding twice — even via a "." spelling — is a no-op.
    add_folder(&mut core, dir.path());
    let v = add_folder(&mut core, &dir.path().join("."));
    assert_eq!(v["folders"].as_array().unwrap().len(), 1);
    let canon = fs::canonicalize(dir.path()).unwrap();
    assert_eq!(
        v["folders"][0].as_str().unwrap(),
        canon.to_string_lossy().as_ref()
    );

    // list_library_folders reports the same list.
    let v = core.query(Query::ListLibraryFolders {}).unwrap();
    assert_eq!(v["folders"].as_array().unwrap().len(), 1);
}

#[test]
fn remove_unknown_folder_lists_folders() {
    let mut core = Core::new_empty();
    let dir = TempDir::new().unwrap();
    add_folder(&mut core, dir.path());
    let canon = fs::canonicalize(dir.path())
        .unwrap()
        .to_string_lossy()
        .into_owned();

    let err = core
        .dispatch(
            Command::RemoveLibraryFolder {
                path: "/not/in/the/list".to_string(),
            },
            user(),
        )
        .unwrap_err();
    assert!(err.message.contains(&canon), "{}", err.message);

    // Removing a different spelling of the same directory works
    // (canonical-path match), and the list is then empty.
    let v = core
        .dispatch(
            Command::RemoveLibraryFolder {
                path: dir.path().join(".").to_string_lossy().into_owned(),
            },
            user(),
        )
        .expect("remove_library_folder")
        .value;
    assert_eq!(v["folders"].as_array().unwrap().len(), 0);
}

#[test]
fn library_folders_are_not_in_the_doc() {
    let mut core = Core::new_empty();
    let dir = TempDir::new().unwrap();
    add_folder(&mut core, dir.path());
    let canon = fs::canonicalize(dir.path())
        .unwrap()
        .to_string_lossy()
        .into_owned();

    // The materialized doc holds no trace of the path…
    let doc_json = serde_json::to_string(&core.project()).unwrap();
    assert!(!doc_json.contains(&canon));
    assert!(!doc_json.contains(dir.path().to_string_lossy().as_ref()));

    // …and neither do the exported ops (what a peer would receive).
    let bytes = core.export_updates(&[]).unwrap();
    assert!(
        !bytes.windows(canon.len()).any(|w| w == canon.as_bytes()),
        "exported ops must not contain a local folder path"
    );

    // And nothing is undoable.
    let v = core.dispatch(Command::Undo {}, user()).expect("undo").value;
    assert_eq!(v["undone"], false);
}

#[test]
fn search_skips_non_audio_files() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("kick.wav"), b"x").unwrap();
    fs::write(dir.path().join("kick_notes.txt"), b"x").unwrap();
    fs::write(dir.path().join("kick.md"), b"x").unwrap();
    fs::write(dir.path().join("kick_upper.FLAC"), b"x").unwrap();
    let deep = dir.path().join("deep");
    fs::create_dir(&deep).unwrap();
    fs::write(deep.join("deep_kick.aiff"), b"x").unwrap();

    #[cfg(unix)]
    let outside = TempDir::new().unwrap();
    #[cfg(unix)]
    {
        // A symlinked directory is never followed.
        fs::write(outside.path().join("kick_outside.wav"), b"x").unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("linked")).unwrap();
    }

    let mut core = Core::new_empty();
    add_folder(&mut core, dir.path());
    let r = search(&core, "kick", None, None, None).unwrap();
    let results = r["results"].as_array().unwrap();
    let folder: Vec<&str> = results
        .iter()
        .filter(|h| h["source"] == "folder")
        .map(|h| h["name"].as_str().unwrap())
        .collect();

    // .wav, uppercase .FLAC and a nested .aiff count; .txt/.md don't.
    assert!(folder.contains(&"kick"));
    assert!(folder.contains(&"kick_upper"));
    assert!(folder.contains(&"deep_kick"));
    assert!(!folder.contains(&"kick_notes"));
    assert_eq!(folder.len(), 3);

    #[cfg(unix)]
    assert!(!folder.contains(&"kick_outside"));
}

/// `list_library_dir` browses a library folder: subfolders first, then
/// .wav/.mp3 files, hidden and other files skipped; a path outside
/// every library folder is refused and lists the folders.
#[test]
fn list_library_dir_browses_inside_folders_only() {
    let dir = TempDir::new().unwrap();
    fs::create_dir(dir.path().join("Kicks")).unwrap();
    fs::create_dir(dir.path().join(".hidden")).unwrap();
    for f in ["b.wav", "a.MP3", "notes.txt", ".x.wav"] {
        fs::write(dir.path().join(f), b"x").unwrap();
    }
    fs::write(dir.path().join("Kicks").join("k1.wav"), b"x").unwrap();
    let outside = TempDir::new().unwrap();

    let mut core = Core::new_empty();
    let root = add_folder(&mut core, dir.path())["folders"][0]
        .as_str()
        .unwrap()
        .to_string();
    let v = core
        .query(Query::ListLibraryDir { path: root.clone() })
        .expect("list_library_dir");
    let got: Vec<(&str, &str)> = v["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e["name"].as_str().unwrap(), e["kind"].as_str().unwrap()))
        .collect();
    assert_eq!(
        got,
        [("Kicks", "dir"), ("a.MP3", "file"), ("b.wav", "file")]
    );

    let sub = v["entries"][0]["path"].as_str().unwrap().to_string();
    let v = core.query(Query::ListLibraryDir { path: sub }).unwrap();
    assert_eq!(v["entries"][0]["name"], "k1.wav");

    let e = core
        .query(Query::ListLibraryDir {
            path: outside.path().to_string_lossy().into_owned(),
        })
        .unwrap_err();
    assert!(e.message.contains(&root), "{}", e.message);
}

/// `read_midi_file` reads a .mid under a library folder as project-tick
/// notes, and `list_library_dir` marks it `"midi"`; paths outside every
/// library folder and non-MIDI files are refused.
#[test]
fn read_midi_file_reads_library_midi_only() {
    // Format 0, 96 PPQ: one C4 a beat long.
    let track: &[u8] = &[
        0x00, 0x90, 0x3C, 0x50, 0x60, 0x80, 0x3C, 0x00, 0x00, 0xFF, 0x2F, 0x00,
    ];
    let mut smf = b"MThd\0\0\0\x06\0\0\0\x01\0\x60MTrk".to_vec();
    smf.extend_from_slice(&(track.len() as u32).to_be_bytes());
    smf.extend_from_slice(track);
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("song.mid"), &smf).unwrap();
    fs::write(dir.path().join("b.wav"), b"x").unwrap();
    let outside = TempDir::new().unwrap();
    fs::write(outside.path().join("x.mid"), &smf).unwrap();

    let mut core = Core::new_empty();
    let root = add_folder(&mut core, dir.path())["folders"][0]
        .as_str()
        .unwrap()
        .to_string();
    let v = core
        .query(Query::ListLibraryDir { path: root.clone() })
        .unwrap();
    assert_eq!(v["entries"][1]["name"], "song.mid");
    assert_eq!(v["entries"][1]["kind"], "midi");

    let path = v["entries"][1]["path"].as_str().unwrap().to_string();
    let m = core
        .query(Query::ReadMidiFile {
            path: path.clone(),
            part: None,
        })
        .unwrap();
    assert_eq!(m["parts"][0]["note_count"], 1);
    let m = core
        .query(Query::ReadMidiFile {
            path,
            part: Some(0),
        })
        .unwrap();
    assert_eq!(
        m["parts"][0]["notes"],
        serde_json::json!([{ "key": 60, "start": 0, "len": 960, "vel": 0.63 }])
    );

    let e = core
        .query(Query::ReadMidiFile {
            path: outside.path().join("x.mid").to_string_lossy().into_owned(),
            part: None,
        })
        .unwrap_err();
    assert!(e.message.contains(&root), "{}", e.message);
    let e = core
        .query(Query::ReadMidiFile {
            path: dir.path().join("b.wav").to_string_lossy().into_owned(),
            part: None,
        })
        .unwrap_err();
    assert!(e.message.contains("list_library_dir"), "{}", e.message);
}
