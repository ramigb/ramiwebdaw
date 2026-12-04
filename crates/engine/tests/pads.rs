//! M2-3b acceptance tests: the engine honours every pad field — pan,
//! pitch, start/end trim, ADSR, choke groups (per kit, never across
//! tracks) and one-shot vs gated — sample-accurately and without
//! allocation (docs/milestones.md:59-67, docs/product.md:135).
//!
//! All projects are built through real `Core` commands and rendered
//! with `render_offline` at 120 BPM / 48 kHz, where one tick is exactly
//! 25 frames and one 16th step (240 ticks) is 6 000 frames.

use rdaw_core::{
    Command, Core, Instrument, NewNote, Origin, PadMode, Project, SamplerMode, TrackKind,
    BAR_TICKS, STEP_TICKS,
};
use rdaw_engine::{compile, render_offline};

const SR: u32 = 48_000;
/// Samples per tick at 120 BPM / 48 kHz.
const SPT: u64 = 25;
// Starter-kit GM keys.
const KICK: u64 = 36;
const HAT_CLOSED: u64 = 42;
const HAT_OPEN: u64 = 46;
const CRASH: u64 = 49;
/// Choke fade: 5 ms at 48 kHz.
const CHOKE_FADE: usize = 240;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

/// Add a starter-kit track with a default one-bar pattern. Returns
/// (track id, pattern id, slot id) so the caller can add notes/clips.
fn add_kit_track(core: &mut Core) -> (String, String, String) {
    let r = core
        .dispatch(
            Command::AddTrack {
                kind: "instrument".to_string(),
                instrument_preset: Some("starter_kit".to_string()),
                name: None,
                index: None,
            },
            user(),
        )
        .expect("add_track");
    let track = r.value["track_id"].as_str().expect("track_id").to_string();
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
    (track, pattern, slot)
}

/// Fill `pattern` with `notes` = (key, start ticks, len ticks, vel) and
/// place one clip at tick 0 playing it for `clip_ticks`.
fn add_clip(
    core: &mut Core,
    track: &str,
    pattern: &str,
    slot: &str,
    notes: &[(u64, u64, u64, Option<f64>)],
    clip_ticks: u64,
) {
    core.dispatch(
        Command::AddNotes {
            pattern: pattern.to_string(),
            notes: notes
                .iter()
                .map(|&(key, start, len, vel)| NewNote {
                    key,
                    start,
                    len,
                    vel,
                    detune: None,
                })
                .collect(),
        },
        user(),
    )
    .expect("add_notes");
    core.dispatch(
        Command::AddPatternClip {
            track: track.to_string(),
            slot: Some(slot.to_string()),
            pattern: None,
            start: 0,
            len: Some(clip_ticks),
        },
        user(),
    )
    .expect("add_pattern_clip");
}

/// One starter-kit track, one pattern carrying `notes`, one clip of one
/// bar from tick 0 — all through real commands at 120 BPM.
fn kit_project(notes: &[(u64, u64, u64, Option<f64>)]) -> (Core, String) {
    let mut core = Core::new();
    core.dispatch(Command::SetTempo { bpm: 120.0 }, user())
        .expect("set_tempo");
    let (track, pattern, slot) = add_kit_track(&mut core);
    add_clip(&mut core, &track, &pattern, &slot, notes, BAR_TICKS);
    (core, track)
}

/// Id of the pad mapped to `key` on `track`'s kit.
fn pad_id(project: &Project, track: &str, key: u64) -> String {
    let track = project
        .tracks
        .iter()
        .find(|t| t.id == track)
        .expect("track exists");
    let TrackKind::Instrument { instrument } = &track.kind else {
        panic!("expected an instrument track")
    };
    let Instrument::Sampler {
        mode: SamplerMode::Kit { pads },
    } = instrument
    else {
        panic!("track {} is not a kit sampler", track.id)
    };
    pads.iter()
        .find(|p| u64::from(p.key) == key)
        .expect("pad for key")
        .id
        .clone()
}

/// `update_pad` fields a test can set; `None` leaves the pad unchanged.
#[derive(Default)]
struct PadEdit {
    gain_db: Option<f64>,
    pan: Option<f64>,
    pitch: Option<f64>,
    start: Option<f64>,
    end: Option<f64>,
    attack_ms: Option<f64>,
    release_ms: Option<f64>,
    choke: Option<u64>,
    mode: Option<PadMode>,
}

fn edit_pad(core: &mut Core, track: &str, key: u64, edit: PadEdit) {
    let pad = pad_id(&core.project(), track, key);
    core.dispatch(
        Command::UpdatePad {
            track: track.to_string(),
            pad,
            key: None,
            sample: None,
            gain_db: edit.gain_db,
            pan: edit.pan,
            pitch: edit.pitch,
            start: edit.start,
            end: edit.end,
            attack_ms: edit.attack_ms,
            decay_ms: None,
            sustain: None,
            release_ms: edit.release_ms,
            choke: edit.choke,
            mode: edit.mode,
            mute: None,
            solo: None,
        },
        user(),
    )
    .expect("update_pad");
}

/// Compile + render the project to interleaved stereo for `frames`.
fn render(core: &Core, frames: usize) -> Vec<f32> {
    render_offline(&compile(&core.project(), SR), SR, frames, 512)
}

/// Left channel of an interleaved stereo buffer.
fn mono(stereo: &[f32]) -> Vec<f32> {
    stereo.chunks_exact(2).map(|frame| frame[0]).collect()
}

/// RMS of `x` over `range`.
fn rms(x: &[f32], range: std::ops::Range<usize>) -> f64 {
    let slice = &x[range];
    (slice
        .iter()
        .map(|v| f64::from(*v) * f64::from(*v))
        .sum::<f64>()
        / slice.len().max(1) as f64)
        .sqrt()
}

/// RMS of the sample-wise difference `a − b` over `range` — everything
/// `a` has that `b` doesn't.
fn residual_rms(a: &[f32], b: &[f32], range: std::ops::Range<usize>) -> f64 {
    let sum: f64 = a[range.clone()]
        .iter()
        .zip(&b[range.clone()])
        .map(|(x, y)| {
            let d = f64::from(*x - *y);
            d * d
        })
        .sum();
    (sum / (range.end - range.start).max(1) as f64).sqrt()
}

/// Peak |x| over `x[range]` (0 for an empty range).
fn peak(x: &[f32], range: std::ops::Range<usize>) -> f32 {
    x[range].iter().fold(0.0f32, |a, b| a.max(b.abs()))
}

/// Frames of audible signal from 0: index after the last sample above
/// threshold (0 when silent).
fn sounding_len(x: &[f32]) -> usize {
    x.iter()
        .rposition(|v| v.abs() > 1e-6)
        .map(|i| i + 1)
        .unwrap_or(0)
}

/// M2 "Choke works": the starter kit puts both hats in group 1. An open
/// hat at step 0 must be cut by the closed hat at step 2 — after the
/// 5 ms choke fade its contribution is exactly zero.
#[test]
fn choke_works_closed_hat_cuts_open_hat() {
    let notes = [
        (HAT_OPEN, 0, STEP_TICKS, Some(1.0)),
        (HAT_CLOSED, 2 * STEP_TICKS, STEP_TICKS, Some(1.0)),
    ];
    let closed_only = [(HAT_CLOSED, 2 * STEP_TICKS, STEP_TICKS, Some(1.0))];

    let (core_both, _) = kit_project(&notes);
    let (core_closed, _) = kit_project(&closed_only);
    let both = mono(&render(&core_both, SR as usize));
    let closed = mono(&render(&core_closed, SR as usize));

    // Closed onset at 480 ticks = 12 000 frames. The residual (both −
    // closed-only) isolates the open hat: it must be silent from the
    // choke fade end (+2 frames of slack) through +300 ms.
    let closed_onset = (2 * STEP_TICKS * SPT) as usize;
    let window =
        closed_onset + CHOKE_FADE + 2..closed_onset + CHOKE_FADE + 2 + SR as usize / 10 * 3;
    let res = residual_rms(&both, &closed, window.clone());
    assert!(
        res < 1e-6,
        "choked open hat still audible after the fade: residual RMS {res}"
    );

    // Control: take the open hat out of the group — the same residual
    // must now carry the hat's ringing tail.
    let (mut core_free, track) = kit_project(&notes);
    edit_pad(
        &mut core_free,
        &track,
        HAT_OPEN,
        PadEdit {
            choke: Some(0),
            ..PadEdit::default()
        },
    );
    let free = mono(&render(&core_free, SR as usize));
    let res = residual_rms(&free, &closed, window);
    assert!(
        res > 1e-3,
        "unchoked open hat should keep sounding: residual RMS {res}"
    );
}

/// Choke groups are per kit: the same group number on another track's
/// sampler must not cut this track's voices.
#[test]
fn choke_is_per_track() {
    let mut core = Core::new();
    core.dispatch(Command::SetTempo { bpm: 120.0 }, user())
        .expect("set_tempo");
    let (t1, p1, s1) = add_kit_track(&mut core);
    let (t2, p2, s2) = add_kit_track(&mut core);
    add_clip(
        &mut core,
        &t1,
        &p1,
        &s1,
        &[(HAT_OPEN, 0, STEP_TICKS, Some(1.0))],
        BAR_TICKS,
    );
    add_clip(
        &mut core,
        &t2,
        &p2,
        &s2,
        &[(HAT_CLOSED, 2 * STEP_TICKS, STEP_TICKS, Some(1.0))],
        BAR_TICKS,
    );

    let both = mono(&render(&core, SR as usize));
    let (core_closed, _) = kit_project(&[(HAT_CLOSED, 2 * STEP_TICKS, STEP_TICKS, Some(1.0))]);
    let closed = mono(&render(&core_closed, SR as usize));

    let closed_onset = (2 * STEP_TICKS * SPT) as usize;
    let window =
        closed_onset + CHOKE_FADE + 2..closed_onset + CHOKE_FADE + 2 + SR as usize / 10 * 3;
    let res = residual_rms(&both, &closed, window);
    assert!(
        res > 1e-3,
        "a choke group must not cross tracks: residual RMS {res}"
    );
}

/// A gated pad releases at note-off: the crash rings until the note's
/// end (240 ticks = 6 000 frames), then fades out over the release.
/// The same pad as a one-shot ignores the note length entirely.
#[test]
fn gated_stops_at_note_end() {
    let note = [(CRASH, 0, STEP_TICKS, Some(1.0))];
    let off = (STEP_TICKS * SPT) as usize; // 6 000

    let (mut core, track) = kit_project(&note);
    edit_pad(
        &mut core,
        &track,
        CRASH,
        PadEdit {
            mode: Some(PadMode::Gated),
            release_ms: Some(0.0),
            ..PadEdit::default()
        },
    );
    let gated = mono(&render(&core, 30_000));
    assert!(
        rms(&gated, 0..off) > 1e-3,
        "gated pad should sound during the note"
    );
    // After off + the (release 0 → 64-frame) fade: exactly silent.
    let silent = rms(&gated, off + 64 + 2..30_000);
    assert!(
        silent < 1e-6,
        "gated pad still sounding after note-off: RMS {silent}"
    );

    let (core_oneshot, _) = kit_project(&note);
    let oneshot = mono(&render(&core_oneshot, 30_000));
    assert!(
        rms(&oneshot, off + 64 + 2..30_000) > 1e-3,
        "one-shot must ignore note-off and keep sounding"
    );
}

/// Pitch +12 doubles the playback rate, so the same buffer sounds for
/// half as many output frames (±2 for the fractional endpoint).
#[test]
fn pitch_up_12_plays_twice_as_fast() {
    let note = [(HAT_CLOSED, 0, STEP_TICKS, Some(1.0))];
    let (core_flat, _) = kit_project(&note);
    let flat = mono(&render(&core_flat, 20_000));
    let len_flat = sounding_len(&flat);
    assert!(len_flat > 4_000, "flat hat should ring: {len_flat}");

    let (mut core_up, track) = kit_project(&note);
    edit_pad(
        &mut core_up,
        &track,
        HAT_CLOSED,
        PadEdit {
            pitch: Some(12.0),
            ..PadEdit::default()
        },
    );
    let up = mono(&render(&core_up, 20_000));
    let len_up = sounding_len(&up);

    let half = len_flat as f64 / 2.0;
    assert!(
        (len_up as f64 - half).abs() <= 2.0,
        "pitch +12 length {len_up} vs half of {len_flat}"
    );
}

/// Pan −1 must put nothing in the right channel and full signal left.
#[test]
fn pan_hard_left_silences_right() {
    let (mut core, track) = kit_project(&[(KICK, 0, STEP_TICKS, Some(1.0))]);
    edit_pad(
        &mut core,
        &track,
        KICK,
        PadEdit {
            pan: Some(-1.0),
            ..PadEdit::default()
        },
    );
    let audio = render(&core, 10_000);
    assert!(
        audio.chunks_exact(2).all(|f| f[1] == 0.0),
        "hard-left pad leaked into the right channel"
    );
    assert!(
        rms(&mono(&audio), 0..10_000) > 1e-3,
        "hard-left pad lost its left channel"
    );
}

/// `start`/`end` trim the played region: start 0.5 plays exactly the
/// buffer's second half — verbatim, then silence.
#[test]
fn start_end_trims_the_sample() {
    let (mut core, track) = kit_project(&[(CRASH, 0, STEP_TICKS, Some(1.0))]);
    edit_pad(
        &mut core,
        &track,
        CRASH,
        PadEdit {
            gain_db: Some(0.0),
            start: Some(0.5),
            ..PadEdit::default()
        },
    );
    let ep = compile(&core.project(), SR);
    let event = &ep.events[0];
    let buffer = &ep.samples[event.sample as usize];
    assert_eq!(
        event.start as usize,
        buffer.len() / 2,
        "start 0.5 should index the buffer midpoint"
    );
    assert_eq!(event.end as usize, buffer.len());
    let region = (event.end - event.start) as usize;
    // The trimmed region is exactly half the sample, give or take a
    // rounding frame — the test's "≈ half" tolerance.
    assert!((region as f64 - buffer.len() as f64 / 2.0).abs() <= 1.0);

    let audio = mono(&render_offline(&ep, SR, buffer.len(), 512));
    for (i, &want) in buffer[event.start as usize..event.end as usize]
        .iter()
        .enumerate()
    {
        assert_eq!(audio[i], want, "frame {i} of the trimmed region");
    }
    assert!(
        audio[region..].iter().all(|&s| s == 0.0),
        "trimmed pad kept sounding past its end"
    );
}

/// Attack time is a linear ramp from 0: the first frames are near
/// silence and the envelope reaches full level only at the attack end.
#[test]
fn attack_ramps_from_zero() {
    let (mut core, track) = kit_project(&[(CRASH, 0, STEP_TICKS, Some(1.0))]);
    // 100 ms = 4 800 frames at 48 kHz.
    edit_pad(
        &mut core,
        &track,
        CRASH,
        PadEdit {
            attack_ms: Some(100.0),
            ..PadEdit::default()
        },
    );
    let audio = mono(&render(&core, 20_000));
    assert!(
        audio[0].abs() < 0.01,
        "attack must start at zero: x[0] = {}",
        audio[0]
    );
    let early = peak(&audio, 0..480); // envelope ≤ 0.1
    let late = peak(&audio, 4_320..4_800); // envelope ≥ 0.9
    assert!(
        early < late * 0.3,
        "no ramp: early peak {early}, late peak {late}"
    );
}

/// A pad with all defaults (pitch 0, full sample, no envelope, centered,
/// one-shot) must render the decoded buffer verbatim on both channels —
/// bit-identical to a straight sample copy.
#[test]
fn default_pad_output_unchanged() {
    let (core, _track) = kit_project(&[(KICK, 0, STEP_TICKS, Some(1.0))]);
    let ep = compile(&core.project(), SR);
    let event = &ep.events[0];
    let buffer = &ep.samples[event.sample as usize];
    assert_eq!(event.rate, 1.0);
    assert_eq!((event.start, event.end), (0, buffer.len() as u32));
    assert_eq!((event.pan_l, event.pan_r), (1.0, 1.0));
    assert_eq!(event.off_frame, None);

    let audio = render_offline(&ep, SR, buffer.len() + 1_024, 512);
    for (i, &want) in buffer.iter().enumerate() {
        assert_eq!(audio[2 * i], want, "left frame {i}");
        assert_eq!(audio[2 * i + 1], want, "right frame {i}");
    }
    assert!(
        audio[2 * buffer.len()..].iter().all(|&s| s == 0.0),
        "default pad kept sounding past the buffer end"
    );
}

#[test]
fn pad_mute_and_solo_gate_kit_playback() {
    // Kick at beat 1 (tick 0), Snare (GM 38) at beat 2 (tick 960).
    const SNARE: u64 = 38;
    let (mut core, track) = kit_project(&[
        (KICK, 0, STEP_TICKS, Some(1.0)),
        (SNARE, 960, STEP_TICKS, Some(1.0)),
    ]);
    let beat2 = (960.0 * (SR as f64 * 60.0 / (120.0 * 960.0))) as usize; // 24000 frames
    let total = beat2 + 12_000;

    // Baseline: both pads sound.
    let base = mono(&render(&core, total));
    assert!(peak(&base, 0..4000) > 0.05, "baseline kick must sound");
    assert!(
        peak(&base, beat2..beat2 + 4000) > 0.05,
        "baseline snare must sound"
    );

    // Mute kick: kick is silent, snare still sounds.
    let kick_id = pad_id(&core.project(), &track, KICK);
    let snare_id = pad_id(&core.project(), &track, SNARE);
    core.dispatch(
        Command::UpdatePad {
            track: track.clone(),
            pad: kick_id.clone(),
            key: None,
            sample: None,
            gain_db: None,
            pan: None,
            pitch: None,
            start: None,
            end: None,
            attack_ms: None,
            decay_ms: None,
            sustain: None,
            release_ms: None,
            choke: None,
            mode: None,
            mute: Some(true),
            solo: None,
        },
        user(),
    )
    .expect("mute kick");
    let muted = mono(&render(&core, total));
    assert_eq!(peak(&muted, 0..4000), 0.0, "muted kick must be silent");
    assert!(
        peak(&muted, beat2..beat2 + 4000) > 0.05,
        "unmuted snare must sound"
    );

    // Unmute kick, solo kick: only kick sounds, snare is silent.
    core.dispatch(
        Command::UpdatePad {
            track: track.clone(),
            pad: kick_id.clone(),
            key: None,
            sample: None,
            gain_db: None,
            pan: None,
            pitch: None,
            start: None,
            end: None,
            attack_ms: None,
            decay_ms: None,
            sustain: None,
            release_ms: None,
            choke: None,
            mode: None,
            mute: Some(false),
            solo: Some(true),
        },
        user(),
    )
    .expect("solo kick");
    let solo_kick = mono(&render(&core, total));
    assert!(peak(&solo_kick, 0..4000) > 0.05, "soloed kick must sound");
    assert_eq!(
        peak(&solo_kick, beat2..beat2 + 4000),
        0.0,
        "non-soloed snare must be silent"
    );

    // Solo snare as well: both sound.
    core.dispatch(
        Command::UpdatePad {
            track: track.clone(),
            pad: snare_id,
            key: None,
            sample: None,
            gain_db: None,
            pan: None,
            pitch: None,
            start: None,
            end: None,
            attack_ms: None,
            decay_ms: None,
            sustain: None,
            release_ms: None,
            choke: None,
            mode: None,
            mute: None,
            solo: Some(true),
        },
        user(),
    )
    .expect("solo snare");
    let solo_both = mono(&render(&core, total));
    assert!(peak(&solo_both, 0..4000) > 0.05, "both solo: kick sounds");
    assert!(
        peak(&solo_both, beat2..beat2 + 4000) > 0.05,
        "both solo: snare sounds"
    );
}
