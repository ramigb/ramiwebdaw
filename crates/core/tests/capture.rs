//! `hum_to_notes`/`beatbox_to_pattern` core side (C-248): the two
//! host-served commands answer `engine_required` on a document-only
//! core, the shared `validate_*` arg checks teach the fix, and the
//! `land_*` fns the host calls with its ML results commit ONE undo
//! step each.

use rdaw_core::{
    BeatHit, BeatLabel, CaptureSource, Clip, Command, Core, CoreError, HumNote, Instrument, Origin,
    PatternOrigin, SamplerMode, TrackKind, BAR_TICKS,
};
use serde_json::Value;
use std::path::{Path, PathBuf};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rdaw-capture-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn origin() -> Origin {
    Origin::Agent("test-bot".to_string())
}

fn dispatch(core: &mut Core, c: Command) -> Result<Value, CoreError> {
    core.dispatch(c, origin()).map(|r| r.value)
}

/// A tiny 48kHz stereo i16 WAV at `dir/<name>.wav`.
fn write_wav(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(format!("{name}.wav"));
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(&path, spec).unwrap();
    for i in 0..4800u32 {
        let s = (f32::sin(i as f32 * 0.02) * 12_000.0) as i16;
        w.write_sample(s).unwrap();
        w.write_sample(-s).unwrap();
    }
    w.finalize().unwrap();
    path
}

/// `add_track` shorthand — returns the new track id.
fn add_track(core: &mut Core, kind: &str, preset: Option<&str>) -> String {
    dispatch(
        core,
        Command::AddTrack {
            kind: kind.to_string(),
            instrument_preset: preset.map(str::to_string),
            name: None,
            index: None,
        },
    )
    .unwrap()["track_id"]
        .as_str()
        .unwrap()
        .to_string()
}

/// A `synth_basic` track with a one-bar pattern + slot + clip at
/// tick 0 → `(track, slot)`.
fn melodic_with_clip(core: &mut Core) -> (String, String) {
    let track = add_track(core, "instrument", Some("synth_basic"));
    let slot = dispatch(
        core,
        Command::CreatePattern {
            track: track.clone(),
            name: None,
            length_ticks: None,
        },
    )
    .unwrap()["slot_id"]
        .as_str()
        .unwrap()
        .to_string();
    dispatch(
        core,
        Command::AddPatternClip {
            track: track.clone(),
            slot: Some(slot.clone()),
            pattern: None,
            start: 0,
            len: None,
        },
    )
    .unwrap();
    (track, slot)
}

/// The default project's "Drums" kit track id (`Core::new` seeds it
/// with a slot + clip at tick 0).
fn drums_track(core: &Core) -> String {
    core.project()
        .tracks
        .iter()
        .find(|t| t.name == "Drums")
        .expect("default project has a Drums track")
        .id
        .clone()
}

fn hum(start_sec: f64, end_sec: f64, midi: u8, velocity: f32) -> HumNote {
    HumNote {
        start_sec,
        end_sec,
        midi,
        velocity,
    }
}

fn hit(time_sec: f64, label: BeatLabel) -> BeatHit {
    BeatHit {
        time_sec,
        label,
        velocity: 0.8,
    }
}

#[test]
fn hum_to_notes_engine_required_on_document_core() {
    let mut core = Core::new();
    for cmd in [
        Command::HumToNotes {
            track: "t1".to_string(),
            audio: None,
            record_bars: Some(4),
            key_snap: None,
        },
        Command::BeatboxToPattern {
            track: "t1".to_string(),
            audio: None,
            record_bars: Some(4),
        },
    ] {
        let e = core.dispatch(cmd, origin()).unwrap_err();
        assert_eq!(e.code, "engine_required", "{}", e.message);
        assert!(e.message.contains("headless"), "{}", e.message);
    }
}

#[test]
fn hum_to_notes_validate_args_teach_the_fix() {
    let mut core = Core::new();
    let kit = drums_track(&core);
    let synth = add_track(&mut core, "instrument", Some("synth_basic"));
    let audio_tr = add_track(&mut core, "audio", None);

    // Exactly one of audio|record_bars — both and neither error.
    for (audio, bars) in [(Some("a1"), Some(4)), (None, None)] {
        let e = core.validate_hum_to_notes(&synth, audio, bars).unwrap_err();
        assert_eq!(e.code, "invalid_args");
        assert!(
            e.message.contains("audio") && e.message.contains("record_bars"),
            "{}",
            e.message
        );
    }
    // record_bars range 1–16.
    for bars in [0, 17] {
        let e = core
            .validate_hum_to_notes(&synth, None, Some(bars))
            .unwrap_err();
        assert_eq!(e.code, "invalid_args");
        assert!(
            e.message.contains("record_bars") && e.message.contains("16"),
            "{}",
            e.message
        );
    }
    // A kit or audio track errors, listing the melodic id + kind.
    for bad in [&kit, &audio_tr] {
        let e = core.validate_hum_to_notes(bad, None, Some(4)).unwrap_err();
        assert_eq!(e.code, "invalid_args", "{bad}");
        assert!(e.message.contains(&synth), "{}", e.message);
        assert!(e.message.contains("synth"), "{}", e.message);
    }
    // An unknown track id lists existing tracks.
    let e = core
        .validate_hum_to_notes("nope", None, Some(4))
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(&kit), "{}", e.message);
    // A good record_bars call resolves.
    assert_eq!(
        core.validate_hum_to_notes(&synth, None, Some(4)).unwrap(),
        CaptureSource::RecordBars(4)
    );
}

#[test]
fn hum_to_notes_validate_audio_resolves_to_blob() {
    let dir = temp_dir("hum-audio");
    let mut core = Core::new_empty();
    let audio = dispatch(
        &mut core,
        Command::ImportAudio {
            path: write_wav(&dir, "take").to_string_lossy().into_owned(),
        },
    )
    .unwrap()["audio_id"]
        .as_str()
        .unwrap()
        .to_string();
    let synth = add_track(&mut core, "instrument", Some("synth_basic"));

    match core.validate_hum_to_notes(&synth, Some(&audio), None) {
        Ok(CaptureSource::Audio(p)) => assert_eq!(p, core.audio_path(&audio).unwrap()),
        other => panic!("expected an Audio source, got {other:?}"),
    }
    // An unknown audio id lists the valid ids.
    let e = core
        .validate_hum_to_notes(&synth, Some("nope"), None)
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains(&audio), "{}", e.message);
    // A doc entry whose blob is gone → audio_not_synced.
    std::fs::remove_file(core.audio_path(&audio).unwrap()).unwrap();
    let e = core
        .validate_hum_to_notes(&synth, Some(&audio), None)
        .unwrap_err();
    assert_eq!(e.code, "audio_not_synced", "{}", e.message);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn beatbox_to_pattern_validate_args_teach_the_fix() {
    let mut core = Core::new();
    let kit = drums_track(&core);
    let synth = add_track(&mut core, "instrument", Some("synth_basic"));
    let audio_tr = add_track(&mut core, "audio", None);

    // Same source rules as hum: both/neither and the 1–16 range.
    for (audio, bars) in [(Some("a1"), Some(2)), (None, None), (None, Some(0))] {
        let e = core
            .validate_beatbox_to_pattern(&kit, audio, bars)
            .unwrap_err();
        assert_eq!(e.code, "invalid_args", "{audio:?}/{bars:?}");
    }
    // A synth or audio track errors and lists the kit track id.
    for bad in [&synth, &audio_tr] {
        let e = core
            .validate_beatbox_to_pattern(bad, None, Some(4))
            .unwrap_err();
        assert_eq!(e.code, "invalid_args", "{bad}");
        assert!(e.message.contains("kit"), "{}", e.message);
        assert!(e.message.contains(&kit), "{}", e.message);
    }
    assert_eq!(
        core.validate_beatbox_to_pattern(&kit, None, Some(8))
            .unwrap(),
        CaptureSource::RecordBars(8)
    );
}

/// 120 BPM → 1920 ticks/s → one 16th step every 0.125 s.
#[test]
fn land_hum_quantizes_and_snaps_to_key() {
    let mut core = Core::new_empty();
    dispatch(&mut core, Command::SetTempo { bpm: 120.0 }).unwrap();
    dispatch(
        &mut core,
        Command::SetKey {
            root: "C".to_string(),
            scale: "major".to_string(),
        },
    )
    .unwrap();
    let (track, slot) = melodic_with_clip(&mut core);

    let pid = core
        .land_hum(
            &track,
            &[
                // C# snaps down to C; start 0, 4 steps long.
                hum(0.0, 0.5, 61, 0.9),
                // 576 ticks → step 2 (480); 230 ticks → one step.
                hum(0.30, 0.42, 67, 0.5),
            ],
            true,
            &origin(),
        )
        .expect("land_hum");

    let project = core.project();
    let pat = &project.patterns[&pid];
    assert_eq!(pat.origin, PatternOrigin::Hum);
    assert_eq!(pat.name, "Hum 1");
    let mut notes = pat.notes.clone();
    notes.sort_by_key(|n| n.start);
    assert_eq!((notes[0].key, notes[0].start, notes[0].len), (60, 0, 960));
    assert_eq!((notes[1].key, notes[1].start, notes[1].len), (67, 480, 240));
    assert!((notes[0].vel - f64::from(0.9f32)).abs() < 1e-12);
    // The new alternative is the slot's active one.
    let sl = &project.slots[&slot];
    assert_eq!(sl.variants.len(), 2);
    assert_eq!(sl.variants[sl.active], pid);
}

#[test]
fn land_hum_snap_off_keeps_chromatic() {
    let mut core = Core::new_empty();
    dispatch(
        &mut core,
        Command::SetKey {
            root: "C".to_string(),
            scale: "major".to_string(),
        },
    )
    .unwrap();
    let (track, _slot) = melodic_with_clip(&mut core);
    let pid = core
        .land_hum(&track, &[hum(0.0, 0.25, 61, 0.8)], false, &origin())
        .unwrap();
    assert_eq!(core.project().patterns[&pid].notes[0].key, 61);
}

#[test]
fn land_hum_lands_new_alternative_in_one_undo() {
    let mut core = Core::new_empty();
    let (track, slot) = melodic_with_clip(&mut core);
    let before = core.project();

    let pid = core
        .land_hum(&track, &[hum(0.0, 0.25, 60, 0.8)], false, &origin())
        .unwrap();

    let project = core.project();
    let sl = &project.slots[&slot];
    assert_eq!(sl.variants.len(), 2);
    assert_eq!(sl.active, 1);
    assert_eq!(sl.variants[1], pid);
    // The previous alternative is byte-identical — never edited.
    assert_eq!(
        project.patterns[&sl.variants[0]],
        before.patterns[&sl.variants[0]]
    );
    // ONE undo restores the exact previous project.
    dispatch(&mut core, Command::Undo {}).unwrap();
    assert_eq!(core.project(), before);
}

#[test]
fn land_hum_no_clip_track_gets_slot_and_clip() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core, "instrument", Some("synth_basic"));
    let before = core.project();

    let pid = core
        .land_hum(&track, &[hum(0.0, 1.0, 60, 0.8)], false, &origin())
        .unwrap();

    let project = core.project();
    let tr = project.tracks.iter().find(|t| t.id == track).unwrap();
    assert_eq!(tr.clips.len(), 1);
    let Clip::PatternClip {
        slot, start, len, ..
    } = &tr.clips[0]
    else {
        panic!("capture lands a pattern clip");
    };
    assert_eq!(*start, 0);
    let sl = &project.slots[slot];
    assert_eq!(sl.track, track);
    assert_eq!(sl.variants, vec![pid.clone()]);
    assert_eq!(sl.active, 0);
    let pat = &project.patterns[&pid];
    assert_eq!(pat.origin, PatternOrigin::Hum);
    // One bar at the default 90 BPM covers a 1 s take.
    assert_eq!(pat.length_ticks, BAR_TICKS);
    assert_eq!(*len, pat.length_ticks);
    // …and ONE undo removes slot, clip and pattern.
    dispatch(&mut core, Command::Undo {}).unwrap();
    assert_eq!(core.project(), before);
}

#[test]
fn land_hum_pattern_length_covers_notes() {
    let mut core = Core::new_empty();
    dispatch(&mut core, Command::SetTempo { bpm: 120.0 }).unwrap();
    let (track, _slot) = melodic_with_clip(&mut core);
    // 6.6 s of notes at 120 BPM → 4 bars (15360 ticks).
    let pid = core
        .land_hum(&track, &[hum(0.0, 6.6, 60, 0.8)], false, &origin())
        .unwrap();
    assert_eq!(core.project().patterns[&pid].length_ticks, 4 * BAR_TICKS);
}

#[test]
fn land_hum_keeps_a_longer_slot_length() {
    let mut core = Core::new_empty();
    dispatch(&mut core, Command::SetTempo { bpm: 120.0 }).unwrap();
    let track = add_track(&mut core, "instrument", Some("synth_basic"));
    let slot = dispatch(
        &mut core,
        Command::CreatePattern {
            track: track.clone(),
            name: None,
            length_ticks: Some(8 * BAR_TICKS),
        },
    )
    .unwrap()["slot_id"]
        .as_str()
        .unwrap()
        .to_string();
    dispatch(
        &mut core,
        Command::AddPatternClip {
            track: track.clone(),
            slot: Some(slot),
            pattern: None,
            start: 0,
            len: None,
        },
    )
    .unwrap();
    // Short take on an 8-bar slot pattern → the new alternative
    // keeps 8 bars.
    let pid = core
        .land_hum(&track, &[hum(0.0, 1.0, 60, 0.8)], false, &origin())
        .unwrap();
    assert_eq!(core.project().patterns[&pid].length_ticks, 8 * BAR_TICKS);
}

#[test]
fn land_hum_too_long_errors_before_any_write() {
    let mut core = Core::new_empty();
    dispatch(&mut core, Command::SetTempo { bpm: 120.0 }).unwrap();
    let (track, _slot) = melodic_with_clip(&mut core);
    let before = core.project();
    // 131 s of notes → 66 bars > the 64-bar cap.
    let e = core
        .land_hum(&track, &[hum(0.0, 131.0, 60, 0.8)], false, &origin())
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("64"), "{}", e.message);
    assert!(e.message.contains("shorter"), "{}", e.message);
    assert_eq!(core.project(), before);
}

#[test]
fn land_hum_drops_unusable_notes_and_empty_errors() {
    let mut core = Core::new_empty();
    let (track, _slot) = melodic_with_clip(&mut core);
    let before = core.project();
    // A MIDI > 127 note and a negative-time note drop; the good one lands.
    let pid = core
        .land_hum(
            &track,
            &[
                hum(0.0, 0.25, 200, 0.8),
                hum(-0.4, 0.2, 62, 0.8),
                hum(0.0, 0.25, 60, 0.8),
            ],
            false,
            &origin(),
        )
        .unwrap();
    let pat = &core.project().patterns[&pid];
    assert_eq!(pat.notes.len(), 1);
    assert_eq!(pat.notes[0].key, 60);
    // Everything dropped → error, doc untouched.
    let e = core
        .land_hum(&track, &[hum(0.0, 0.25, 200, 0.8)], false, &origin())
        .unwrap_err();
    assert_eq!(e.code, "invalid_args", "{}", e.message);
    let e = core.land_hum(&track, &[], false, &origin()).unwrap_err();
    assert_eq!(e.code, "invalid_args", "{}", e.message);
    dispatch(&mut core, Command::Undo {}).unwrap();
    assert_eq!(core.project(), before);
}

#[test]
fn land_hum_wrong_kind_errors_list_melodic_tracks() {
    let mut core = Core::new();
    let kit = drums_track(&core);
    let synth = add_track(&mut core, "instrument", Some("synth_basic"));
    let e = core
        .land_hum(&kit, &[hum(0.0, 0.25, 36, 0.8)], false, &origin())
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("kit"), "{}", e.message);
    assert!(e.message.contains(&synth), "{}", e.message);
}

#[test]
fn land_beatbox_maps_hits_to_kit_pads_in_one_undo() {
    let mut core = Core::new();
    dispatch(&mut core, Command::SetTempo { bpm: 120.0 }).unwrap();
    let track = drums_track(&core);
    let before = core.project();
    let slot = match &before.tracks.iter().find(|t| t.id == track).unwrap().clips[0] {
        Clip::PatternClip { slot, .. } => slot.clone(),
        _ => panic!("the Drums track starts with a pattern clip"),
    };

    let pid = core
        .land_beatbox(
            &track,
            &[
                hit(0.0, BeatLabel::Kick),
                hit(0.125, BeatLabel::Hat),  // exactly step 1
                hit(0.26, BeatLabel::Snare), // ~499 ticks → step 2
                hit(0.255, BeatLabel::Kick), // ~490 ticks → step 2
            ],
            &origin(),
        )
        .unwrap();

    let project = core.project();
    let pat = &project.patterns[&pid];
    assert_eq!(pat.origin, PatternOrigin::Beatbox);
    let mut notes = pat.notes.clone();
    notes.sort_by_key(|n| (n.start, n.key));
    // Starter-kit GM keys: kick 36, snare 38, closed hat 42.
    assert_eq!(
        notes
            .iter()
            .map(|n| (n.key, n.start, n.len))
            .collect::<Vec<_>>(),
        vec![(36, 0, 240), (42, 240, 240), (36, 480, 240), (38, 480, 240)]
    );
    // New active alternative; ONE undo restores the seed state.
    let sl = &project.slots[&slot];
    assert_eq!(sl.variants[sl.active], pid);
    dispatch(&mut core, Command::Undo {}).unwrap();
    assert_eq!(core.project(), before);
}

#[test]
fn land_beatbox_prefers_closed_hat_and_plain_kick() {
    let mut core = Core::new_empty();
    let track = add_track(&mut core, "instrument", Some("starter_kit"));
    // The 12-pad starter kit has kick (36) + kick_808 (35), and
    // hat_closed (42) + hat_open (46) — plain kick and the closed
    // hat win.
    let pid = core
        .land_beatbox(
            &track,
            &[hit(0.0, BeatLabel::Kick), hit(0.0, BeatLabel::Hat)],
            &origin(),
        )
        .unwrap();
    let pat = &core.project().patterns[&pid];
    let mut keys: Vec<u8> = pat.notes.iter().map(|n| n.key).collect();
    keys.sort_unstable();
    assert_eq!(keys, vec![36, 42]);
}

#[test]
fn land_beatbox_missing_pad_lists_the_kits_pads() {
    let mut core = Core::new();
    let track = drums_track(&core);
    // Remove the snare pad (GM key 38).
    let pad_id = {
        let project = core.project();
        let tr = project.tracks.iter().find(|t| t.id == track).unwrap();
        let TrackKind::Instrument {
            instrument:
                Instrument::Sampler {
                    mode: SamplerMode::Kit { pads },
                },
        } = &tr.kind
        else {
            panic!("Drums is a kit track");
        };
        pads.iter().find(|p| p.key == 38).unwrap().id.clone()
    };
    dispatch(
        &mut core,
        Command::RemovePad {
            track: track.clone(),
            pad: pad_id,
        },
    )
    .unwrap();
    let before = core.project();

    let e = core
        .land_beatbox(&track, &[hit(0.0, BeatLabel::Snare)], &origin())
        .unwrap_err();
    assert_eq!(e.code, "invalid_args");
    assert!(e.message.contains("snare"), "{}", e.message);
    assert!(e.message.contains("kit:kick"), "{}", e.message);
    assert!(e.message.contains(&track), "{}", e.message);
    assert_eq!(core.project(), before);
}

#[test]
fn land_beatbox_empty_or_dropped_errors() {
    let mut core = Core::new();
    let track = drums_track(&core);
    let before = core.project();
    let e = core.land_beatbox(&track, &[], &origin()).unwrap_err();
    assert_eq!(e.code, "invalid_args", "{}", e.message);
    let e = core
        .land_beatbox(&track, &[hit(-0.5, BeatLabel::Kick)], &origin())
        .unwrap_err();
    assert_eq!(e.code, "invalid_args", "{}", e.message);
    assert_eq!(core.project(), before);
}

#[test]
fn land_beatbox_wrong_kind_errors_list_kit_tracks() {
    let mut core = Core::new();
    let kit = drums_track(&core);
    let synth = add_track(&mut core, "instrument", Some("synth_basic"));
    let audio_tr = add_track(&mut core, "audio", None);
    for bad in [&synth, &audio_tr] {
        let e = core
            .land_beatbox(bad, &[hit(0.0, BeatLabel::Kick)], &origin())
            .unwrap_err();
        assert_eq!(e.code, "invalid_args", "{bad}");
        assert!(e.message.contains(&kit), "{}", e.message);
    }
}

/// `PatternOrigin::Hum`/`Beatbox` survive the doc round-trip:
/// write → materialize → save → open in a fresh core.
#[test]
fn land_hum_and_beatbox_origins_round_trip() {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir_s = tmp.path().join("song").to_string_lossy().into_owned();
    let mut core = Core::new();
    let kit = drums_track(&core);
    let synth = add_track(&mut core, "instrument", Some("synth_basic"));

    let hum_pid = core
        .land_hum(&synth, &[hum(0.0, 0.5, 60, 0.8)], false, &origin())
        .unwrap();
    let beat_pid = core
        .land_beatbox(&kit, &[hit(0.0, BeatLabel::Kick)], &origin())
        .unwrap();
    // Materialize already reads the doc wire form back.
    let project = core.project();
    assert_eq!(project.patterns[&hum_pid].origin, PatternOrigin::Hum);
    assert_eq!(project.patterns[&beat_pid].origin, PatternOrigin::Beatbox);

    dispatch(
        &mut core,
        Command::SaveProject {
            path: Some(dir_s.clone()),
        },
    )
    .unwrap();
    let mut loaded = Core::new_empty();
    dispatch(&mut loaded, Command::OpenProject { path: dir_s }).unwrap();
    let project = loaded.project();
    assert_eq!(project.patterns[&hum_pid].origin, PatternOrigin::Hum);
    assert_eq!(project.patterns[&beat_pid].origin, PatternOrigin::Beatbox);
}
