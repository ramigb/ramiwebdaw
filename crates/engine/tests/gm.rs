//! General MIDI instruments sound through the built-in backend while the
//! document keeps only the portable GM program/percussion identity.

use rdaw_core::{
    Command, Core, Instrument, NewNote, Origin, Project, TrackKind, BAR_TICKS, STEP_TICKS,
};
use rdaw_engine::{compile, render_offline};

const SR: u32 = 48_000;

fn user() -> Origin {
    Origin::User("test".to_string())
}

fn gm_project(preset: &str, key: u8) -> Project {
    let mut core = Core::new_empty();
    core.dispatch(Command::SetTempo { bpm: 120.0 }, user())
        .unwrap();
    let r = core
        .dispatch(
            Command::AddTrack {
                kind: "instrument".to_string(),
                instrument_preset: Some(preset.to_string()),
                name: None,
                index: None,
            },
            user(),
        )
        .unwrap();
    let track = r.value["track_id"].as_str().unwrap().to_string();
    let r = core
        .dispatch(
            Command::CreatePattern {
                track: track.clone(),
                name: None,
                length_ticks: Some(BAR_TICKS),
            },
            user(),
        )
        .unwrap();
    let pattern = r.value["pattern_id"].as_str().unwrap().to_string();
    let slot = r.value["slot_id"].as_str().unwrap().to_string();
    core.dispatch(
        Command::AddNotes {
            pattern,
            notes: vec![NewNote {
                key: u64::from(key),
                start: 0,
                len: STEP_TICKS,
                vel: None,
                detune: None,
            }],
        },
        user(),
    )
    .unwrap();
    core.dispatch(
        Command::AddPatternClip {
            track,
            slot: Some(slot),
            pattern: None,
            start: 0,
            len: Some(BAR_TICKS),
        },
        user(),
    )
    .unwrap();
    core.project()
}

fn peak(stereo: &[f32]) -> f32 {
    stereo.iter().map(|v| v.abs()).fold(0.0, f32::max)
}

#[test]
fn gm_melodic_program_is_a_document_identity_and_renders_audio() {
    let project = gm_project("gm_000", 60);
    let TrackKind::Instrument { instrument } = &project.tracks[0].kind else {
        panic!("instrument track")
    };
    assert!(matches!(
        instrument,
        Instrument::Gm {
            program: 0,
            percussion: false
        }
    ));

    let ep = compile(&project, SR);
    assert_eq!(ep.events.len(), 1, "the note becomes one GM render event");
    let audio = render_offline(&ep, SR, SR as usize / 2, 256);
    assert!(peak(&audio) > 0.001, "GM piano must be audible");
}

#[test]
fn gm_percussion_uses_the_standard_key_map_and_renders_audio() {
    let project = gm_project("gm_percussion_standard", 36);
    let TrackKind::Instrument { instrument } = &project.tracks[0].kind else {
        panic!("instrument track")
    };
    assert!(matches!(
        instrument,
        Instrument::Gm {
            percussion: true,
            ..
        }
    ));
    let ep = compile(&project, SR);
    assert_eq!(ep.events.len(), 1);
    let audio = render_offline(&ep, SR, SR as usize / 2, 256);
    assert!(peak(&audio) > 0.001, "GM bass drum must be audible");
}

#[test]
fn repeated_identical_gm_notes_share_one_compiled_buffer() {
    let mut project = gm_project("gm_000", 60);
    let pattern_id = project.tracks[0]
        .clips
        .first()
        .and_then(|_| project.patterns.keys().next().cloned())
        .expect("pattern");
    let pattern = project.patterns.get_mut(&pattern_id).expect("pattern");
    let vel = pattern.notes[0].vel;
    pattern.notes.push(rdaw_core::Note {
        id: "again".to_string(),
        key: 60,
        start: STEP_TICKS * 2,
        len: STEP_TICKS,
        vel,
        detune: 0.0,
    });
    let ep = compile(&project, SR);
    assert_eq!(ep.events.len(), 2);
    assert_eq!(ep.events[0].sample, ep.events[1].sample);
}

#[test]
fn gm_audition_uses_the_same_sound_backend() {
    let piano = Instrument::Gm {
        program: 0,
        percussion: false,
    };
    let preview = rdaw_engine::audition_instrument(&piano, 60, 0.9, SR, None)
        .expect("GM piano audition renders");
    assert!(preview.buffer.iter().any(|s| s.abs() > 0.001));
}

#[test]
fn a_user_soundfont_renders_once_loaded_and_is_silent_before() {
    const FONT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/gm/Jnsgm2.sf2");
    let hash = "ab".repeat(32);
    let mut project = gm_project("gm_000", 60);
    project.tracks[0].kind = TrackKind::Instrument {
        instrument: Instrument::SoundFont {
            font: hash.clone(),
            name: "user.sf2".to_string(),
            bank: 0,
            preset: 40,
            preset_name: "Violin".to_string(),
        },
    };
    let mut unloaded = project.clone();
    if let TrackKind::Instrument {
        instrument: Instrument::SoundFont { font, .. },
    } = &mut unloaded.tracks[0].kind
    {
        *font = "cd".repeat(32);
    }
    assert!(
        compile(&unloaded, SR).events.is_empty(),
        "a font not on this machine plays nothing"
    );

    rdaw_engine::load_font(&hash, std::path::Path::new(FONT)).expect("loads");
    let ep = compile(&project, SR);
    assert_eq!(ep.events.len(), 1);
    let audio = render_offline(&ep, SR, SR as usize / 2, 256);
    assert!(peak(&audio) > 0.001, "SoundFont violin must be audible");
    let preview = rdaw_engine::audition_instrument(
        match &project.tracks[0].kind {
            TrackKind::Instrument { instrument } => instrument,
            _ => unreachable!(),
        },
        60,
        0.9,
        SR,
        None,
    )
    .expect("audition renders");
    assert!(preview.buffer.iter().any(|s| s.abs() > 0.001));
}
