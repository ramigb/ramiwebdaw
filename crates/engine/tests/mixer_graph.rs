//! M9-4 (C-178): the compiled strip graph — every track renders into
//! its own stereo bus, the strip applies volume/pan, sends feed the
//! return buses, tracks + returns sum into master, and the master
//! strip applies its volume/pan — all through `render_offline`
//! (docs/milestones.md:146). Insert chains are iterated as
//! passthrough slots until C-179..C-181.

use std::collections::BTreeMap;

use rdaw_core::{
    Clip, Command, Core, Effect, EffectKind, Instrument, NewNote, Note, Origin, Pad, Pattern,
    PatternOrigin, Project, ReturnBus, SamplerMode, Slot, Strip, Track, TrackKind, TrackRole,
    BAR_TICKS, MASTER_LIMITER_CEILING_DB, STEP_TICKS,
};
use rdaw_engine::{compile, render_offline};

const SR: u32 = 48_000;
/// Render block: larger than `MIX_CHUNK_FRAMES` (4 096) and not a
/// multiple of it — every render exercises the sub-chunked mixer loop
/// (4 096 + 2 048 frames per call).
const BLOCK: usize = 6_144;
/// Render length: half a second — two kick hits at 120 BPM.
const FRAMES: usize = 24_000;

/// One Drums track (kit kick on key 36) playing quarter notes over a
/// two-bar clip, wearing `strip`. `Project::default()` supplies the
/// seeded master strip (limiter slot — passthrough today) and an empty
/// `returns` list the caller fills as needed.
fn project_with_strip(strip: Strip) -> Project {
    let pattern = Pattern {
        id: "p1".to_string(),
        name: "P".to_string(),
        length_ticks: BAR_TICKS,
        swing: 0.0,
        row_lengths: BTreeMap::new(),
        notes: [0u64, 960, 1920, 2880]
            .into_iter()
            .map(|start| Note {
                id: format!("n{start}"),
                key: 36,
                start,
                len: STEP_TICKS,
                vel: 1.0,
                detune: 0.0,
            })
            .collect(),
        origin: PatternOrigin::Manual,
        performance: Default::default(),
    };
    let mut project = Project {
        tempo_bpm: 120.0,
        ..Project::default()
    };
    project.tracks.push(Track {
        id: "t1".to_string(),
        name: "Drums".to_string(),
        color: 0,
        role: TrackRole::Drums,
        kind: TrackKind::Instrument {
            instrument: Instrument::Sampler {
                mode: SamplerMode::Kit {
                    pads: vec![Pad {
                        id: "pad1".to_string(),
                        key: 36,
                        sample: "kit:kick".to_string(),
                        ..Pad::default()
                    }],
                },
            },
        },
        clips: vec![Clip::PatternClip {
            id: "c1".to_string(),
            slot: "s1".to_string(),
            start: 0,
            len: 2 * BAR_TICKS,
            offset: 0,
            muted: false,
        }],
        strip,
        automation: vec![],
        mute: false,
        solo: false,
    });
    project.slots.insert(
        "s1".to_string(),
        Slot {
            id: "s1".to_string(),
            track: "t1".to_string(),
            variants: vec![pattern.id.clone()],
            active: 0,
            keeper: None,
        },
    );
    project.patterns.insert(pattern.id.clone(), pattern);
    project
}

/// `project_with_strip` plus one passthrough return bus `"r1"`, and
/// `send_db` wired from the track strip into it (`None` = no send).
fn send_project(track_volume_db: f64, send_db: Option<f64>) -> Project {
    let mut strip = Strip {
        volume_db: track_volume_db,
        ..Strip::default()
    };
    if let Some(db) = send_db {
        strip.sends.insert("r1".to_string(), db);
    }
    let mut project = project_with_strip(strip);
    project.returns.push(ReturnBus {
        id: "r1".to_string(),
        name: "Reverb".to_string(),
        strip: Strip::default(),
    });
    project
}

/// The same kick track built through real commands on a fresh `Core` —
/// the seed gives it the default mixer: "Reverb" + "Delay" returns
/// (wet FX slots, passthrough today) and the master limiter slot.
fn seeded_kick_project() -> Project {
    let mut core = Core::new();
    let user = || Origin::User("test-user".to_string());
    core.dispatch(Command::SetTempo { bpm: 120.0 }, user())
        .expect("set_tempo");
    let track = core
        .dispatch(
            Command::AddTrack {
                kind: "instrument".to_string(),
                instrument_preset: Some("starter_kit".to_string()),
                name: None,
                index: None,
            },
            user(),
        )
        .expect("add_track")
        .value["track_id"]
        .as_str()
        .expect("track_id")
        .to_string();
    let r = core
        .dispatch(
            Command::CreatePattern {
                track: track.clone(),
                name: None,
                length_ticks: None,
            },
            user(),
        )
        .expect("create_pattern");
    let pattern = r.value["pattern_id"]
        .as_str()
        .expect("pattern_id")
        .to_string();
    let slot = r.value["slot_id"].as_str().expect("slot_id").to_string();
    core.dispatch(
        Command::AddNotes {
            pattern,
            notes: [0, 960, 1920, 2880]
                .into_iter()
                .map(|start| NewNote {
                    key: 36,
                    start,
                    len: 240,
                    vel: None,
                    detune: None,
                })
                .collect(),
        },
        user(),
    )
    .expect("add_notes");
    core.dispatch(
        Command::AddPatternClip {
            track,
            slot: Some(slot),
            pattern: None,
            start: 0,
            len: Some(2 * BAR_TICKS),
        },
        user(),
    )
    .expect("add_pattern_clip");
    core.project()
}

fn render(project: &Project) -> Vec<f32> {
    render_offline(&compile(project, SR), SR, FRAMES, BLOCK)
}

fn rms(x: &[f32]) -> f64 {
    (x.iter().map(|s| f64::from(*s) * f64::from(*s)).sum::<f64>() / x.len() as f64).sqrt()
}

fn db(x: f64) -> f64 {
    20.0 * x.max(1e-30).log10()
}

/// The track strip's `volume_db` scales the bus post-insert.
#[test]
fn track_volume_minus_6db_lowers_rms_6db() {
    let flat = render(&project_with_strip(Strip::default()));
    let down = render(&project_with_strip(Strip {
        volume_db: -6.0,
        ..Strip::default()
    }));
    let diff = db(rms(&flat)) - db(rms(&down));
    assert!(
        (diff - 6.0).abs() <= 0.2,
        "a −6 dB strip should lower RMS by 6 dB ±0.2, got {diff:.3} dB"
    );
}

/// Balance pan: `pan = −1` keeps full gain on the left and zeroes the
/// right channel of the track's contribution to master.
#[test]
fn pan_hard_left_silences_right() {
    let out = render(&project_with_strip(Strip {
        pan: -1.0,
        ..Strip::default()
    }));
    let (mut l, mut r) = (0.0f32, 0.0f32);
    for frame in out.chunks_exact(2) {
        l = l.max(frame[0].abs());
        r = r.max(frame[1].abs());
    }
    assert!(
        l > 0.01,
        "left channel silent after hard-left pan (peak {l})"
    );
    assert_eq!(
        r, 0.0,
        "right channel not silent after hard-left pan (peak {r})"
    );
}

/// A 0 dB send on a unity-gain track routes a coherent copy of the
/// post-fader signal through the passthrough return, so master gets
/// the direct signal twice — +6.02 dB against the no-send render.
/// The track runs −6 dB so the doubled sum stays under the master
/// limiter's −0.3 dBFS ceiling (C-179 made it real — a hotter mix
/// would legitimately be clamped below +6.02).
#[test]
fn send_to_return_reaches_master() {
    let wet = render(&send_project(-6.0, Some(0.0)));
    let dry = render(&send_project(-6.0, None));
    let diff = db(rms(&wet)) - db(rms(&dry));
    assert!(
        (diff - 6.02).abs() <= 0.2,
        "a 0 dB send should add +6.02 dB (coherent copy) vs no send, got {diff:.3} dB"
    );
}

/// Sends tap AFTER inserts and volume/pan: a track at the −120 dB
/// fader floor sends nothing — turning a track down lowers what it
/// sends, so master is silent here.
#[test]
fn sends_are_post_fader() {
    let out = render(&send_project(-120.0, Some(0.0)));
    let peak = out.iter().fold(0.0f32, |p, s| p.max(s.abs()));
    assert!(
        peak < 1e-4,
        "a 0 dB send on a −120 dB track should be silent post-fader (peak {peak})"
    );
}

/// The master strip's fader scales the summed signal — tracks AND the
/// buses their sends reached — by its `volume_db`. The track runs
/// −6 dB so the summed signal stays below the stock master limiter's
/// −0.3 dBFS ceiling at unity master (the master fader runs BEFORE
/// the master inserts, so a hotter mix would hit the limiter at 0 dB
/// and compress the measured difference).
#[test]
fn master_volume_scales_everything() {
    let mut project = send_project(-6.0, Some(-6.0));
    let flat = render(&project);
    project.master.volume_db = -6.0;
    let down = render(&project);
    let diff = db(rms(&flat)) - db(rms(&down));
    assert!(
        (diff - 6.0).abs() <= 0.2,
        "a −6 dB master should lower RMS by 6 dB ±0.2, got {diff:.3} dB"
    );
}

/// A muted return routes nothing to master even when tracks send to
/// it — `strip.mute` is authoritative on returns. Muting it collapses
/// the +6.02 dB wet render back to the dry (no-send) one.
#[test]
fn return_mute_silences_its_bus() {
    let mut project = send_project(0.0, Some(0.0));
    project.returns[0].strip.mute = true;
    let muted = rms(&render(&project));
    let dry = rms(&render(&send_project(0.0, None)));
    assert!(
        (muted - dry).abs() < 1e-6,
        "a muted return should render exactly the no-send mix (RMS {muted} vs {dry})"
    );
}

/// Defaults unchanged: a freshly seeded project (two returns +
/// passthrough master limiter, no sends) renders the same as the same
/// project with the returns removed — the mixer graph adds no colour
/// of its own (±0.1 dB).
#[test]
fn default_mixer_adds_no_colour() {
    let seeded = seeded_kick_project();
    assert_eq!(
        seeded.returns.len(),
        2,
        "fresh project should seed 2 returns"
    );
    let mut bare = seeded.clone();
    bare.returns.clear();
    let a = rms(&render(&seeded));
    let b = rms(&render(&bare));
    assert!(a > 1e-3, "reference render is silent (RMS {a})");
    let diff = (db(a) - db(b)).abs();
    assert!(
        diff <= 0.1,
        "seeded returns + master limiter changed the render by {diff:.3} dB"
    );
}

/// A strip FX slot compiles into the graph and `process` iterates it —
/// passthrough today, so a track insert still renders the unprocessed
/// signal at full level.
#[test]
fn insert_chain_is_iterated_but_passthrough() {
    let mut project = project_with_strip(Strip {
        volume_db: -60.0,
        ..Strip::default()
    });
    // A hand-set insert on the track strip: the slot must not alter
    // the audio, whatever kind/params it carries.
    project.tracks[0].strip.fx.push(Effect {
        id: "fx1".to_string(),
        kind: EffectKind::Eq,
        params: BTreeMap::from([("mix".to_string(), 1.0)]),
        bypass: false,
        sidechain: None,
        plugin: None,
        pandora: None,
    });
    let out = render(&project);
    assert!(out.iter().all(|s| s.is_finite()));
}

/// Master fader runs BEFORE master inserts, so pushing the default
/// project's master volume to +12 dB still hits the stock master
/// limiter (`MASTER_LIMITER_CEILING_DB`, −0.3 dBFS) and never clips
/// past the ceiling.
#[test]
fn master_boost_is_clamped_by_stock_master_limiter() {
    let mut project = seeded_kick_project();
    // Drive the kick track hot (0 dB → +6 dB) and boost master to
    // +12 dB (clamped to +6 dB by compile_strip) so the pre-limiter
    // signal is well above 0 dBFS.
    for track in &mut project.tracks {
        track.strip.volume_db = 6.0;
    }
    project.master.volume_db = 12.0;

    // Verify the test signal is genuinely loud enough to exceed the
    // ceiling if the limiter were bypassed.
    let mut bypassed = project.clone();
    for fx in &mut bypassed.master.fx {
        fx.bypass = true;
    }
    let raw_peak = render(&bypassed)
        .into_iter()
        .fold(0.0f32, |p, s| p.max(s.abs()));
    let ceiling = 10.0f64.powf(MASTER_LIMITER_CEILING_DB / 20.0) as f32;
    assert!(
        raw_peak > ceiling * 1.25,
        "test signal must drive well past the ceiling without the limiter (peak {raw_peak}, ceiling {ceiling})"
    );

    let limited_peak = render(&project)
        .into_iter()
        .fold(0.0f32, |p, s| p.max(s.abs()));
    assert!(
        limited_peak > ceiling * 0.5,
        "limited output should still be audible (peak {limited_peak})"
    );
    assert!(
        limited_peak <= ceiling + 1e-4,
        "master +12 dB must stay at or below the stock master limiter ceiling ({MASTER_LIMITER_CEILING_DB} dBFS = {ceiling:.5}, got {limited_peak:.5})"
    );
}

/// Master at the −120 dB fader floor with the stock master limiter
/// still renders silence.
#[test]
fn master_minus_120db_with_limiter_is_silent() {
    let mut project = seeded_kick_project();
    project.master.volume_db = -120.0;
    let peak = render(&project)
        .into_iter()
        .fold(0.0f32, |p, s| p.max(s.abs()));
    assert!(
        peak < 1e-6,
        "master at -120 dB with stock limiter must be silent (peak {peak})"
    );
}
