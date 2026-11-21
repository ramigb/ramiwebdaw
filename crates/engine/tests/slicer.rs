//! M8-2 tests (C-165): an `Instrument::Slicer` track sounds — a note at
//! key `root_key + i` one-shots slice i of the slicer's audio,
//! `[markers_sec[i], markers_sec[i+1])` (the last slice runs to the
//! audio end), in `compile_with_audio` + `render_offline` — the same
//! compile path live playback uses.
//!
//! Projects are built through real `Core` commands (`import_audio`,
//! `set_instrument` preset `"slicer"`, `set_slice_markers`) at 120 BPM /
//! 48 kHz, where one tick is exactly 25 frames and one 16th step
//! (240 ticks) is 6 000 frames. The fixture WAV is 2 s of four
//! contiguous tone bursts — slice i's range holds a sine of distinct
//! frequency `FREQ[i]` and amplitude `AMP[i]`, so a rendered region is
//! identifiable by both.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rdaw_core::{Command, Core, DispatchOk, NewNote, Origin, STEP_TICKS};
use rdaw_engine::{compile_with_audio, decode_mono, render_offline, AudioBuffers};

const SR: u32 = 48_000;
/// Samples per tick at 120 BPM / 48 kHz.
const SPT: u64 = 25;
/// Fresh slicer root key (`SLICER_ROOT_DEFAULT`).
const ROOT: u64 = 36;
/// Fixture length: 2 s.
const FILE_SEC: f64 = 2.0;
/// Slice starts (seconds) — the marker list set on the instrument.
const MARKERS: [f64; 4] = [0.2, 0.5, 0.8, 1.1];
/// Per-slice burst frequency (Hz) and peak amplitude.
const FREQ: [f64; 4] = [400.0, 800.0, 1200.0, 1600.0];
const AMP: [f64; 4] = [0.30, 0.45, 0.60, 0.75];
/// Frames in slice i (rounded the way compile rounds them).
const SLICE_FRAMES: [usize; 4] = [14_400, 14_400, 14_400, 43_200];
/// 1 ms onset tolerance in frames.
const MS: usize = 48;
/// Steps for `every_slice_triggers_at_its_step`: 1 s apart (8 steps).
const STEPS: [u64; 4] = [0, 8, 16, 24];
/// Long enough for step 24's frame (144 000) + the 0.9 s last slice.
const RENDER: usize = 192_000;
const PATTERN_TICKS: u64 = 7_680;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

fn dispatch(core: &mut Core, cmd: Command) -> DispatchOk {
    core.dispatch(cmd, user()).expect("command")
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rdaw-slicer-engine-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The 2 s mono fixture: inside slice i's marker range a sine of
/// `FREQ[i]`/`AMP[i]` starting at phase 0, silence elsewhere.
fn write_fixture(dir: &Path) -> PathBuf {
    let path = dir.join("bursts.wav");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: SR,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(&path, spec).unwrap();
    for j in 0..(FILE_SEC * f64::from(SR)) as usize {
        let t = j as f64 / f64::from(SR);
        let mut s = 0.0f64;
        for i in 0..MARKERS.len() {
            let end = MARKERS.get(i + 1).copied().unwrap_or(FILE_SEC);
            if t >= MARKERS[i] && t < end {
                s = AMP[i] * (2.0 * std::f64::consts::PI * FREQ[i] * (t - MARKERS[i])).sin();
            }
        }
        w.write_sample((s * f64::from(i16::MAX)).round() as i16)
            .unwrap();
    }
    w.finalize().unwrap();
    path
}

/// One instrument track switched to a slicer chopping the fixture, a
/// 2-bar pattern and slot. Returns (core, track, pattern, slot).
fn slicer_project(dir: &Path) -> (Core, String, String, String) {
    let mut core = Core::new_empty();
    dispatch(&mut core, Command::SetTempo { bpm: 120.0 });
    let wav = write_fixture(dir);
    let audio = dispatch(
        &mut core,
        Command::ImportAudio {
            path: wav.to_string_lossy().into_owned(),
        },
    )
    .value["audio_id"]
        .as_str()
        .expect("audio_id")
        .to_string();
    let track = dispatch(
        &mut core,
        Command::AddTrack {
            kind: "instrument".to_string(),
            instrument_preset: Some("starter_kit".to_string()),
            name: None,
            index: None,
        },
    )
    .value["track_id"]
        .as_str()
        .expect("track_id")
        .to_string();
    dispatch(
        &mut core,
        Command::SetInstrument {
            track: track.clone(),
            preset: "slicer".to_string(),
            audio: Some(audio),
        },
    );
    dispatch(
        &mut core,
        Command::SetSliceMarkers {
            track: track.clone(),
            markers_sec: MARKERS.to_vec(),
        },
    );
    let r = dispatch(
        &mut core,
        Command::CreatePattern {
            track: track.clone(),
            name: None,
            length_ticks: Some(PATTERN_TICKS),
        },
    );
    let pattern = r.value["pattern_id"]
        .as_str()
        .expect("pattern_id")
        .to_string();
    let slot = r.value["slot_id"].as_str().expect("slot_id").to_string();
    (core, track, pattern, slot)
}

/// A full-velocity one-step note.
fn note(key: u64, start: u64) -> NewNote {
    NewNote {
        key,
        start,
        len: STEP_TICKS,
        vel: Some(1.0),
        detune: None,
    }
}

/// Fill `pattern` with `notes` and place one clip at tick 0.
fn add_clip(core: &mut Core, track: &str, pattern: &str, slot: &str, notes: Vec<NewNote>) {
    dispatch(
        core,
        Command::AddNotes {
            pattern: pattern.to_string(),
            notes,
        },
    );
    dispatch(
        core,
        Command::AddPatternClip {
            track: track.to_string(),
            slot: Some(slot.to_string()),
            pattern: None,
            start: 0,
            len: Some(PATTERN_TICKS),
        },
    );
}

/// Every `project.audio` entry decoded at the engine rate — the same
/// buffers the Dispatcher's cache hands `compile_with_audio`.
fn buffers(core: &Core) -> AudioBuffers {
    core.project()
        .audio
        .iter()
        .map(|(id, f)| {
            let buf = decode_mono(&core.audio_path(id).expect("blob on disk"), SR).expect("decode");
            (f.hash.clone(), Arc::from(buf.as_slice()))
        })
        .collect()
}

/// Offline render with `audio` → mono mixdown (both channels carry the
/// same centered signal).
fn render_with(core: &Core, audio: &AudioBuffers, frames: usize) -> Vec<f32> {
    let ep = compile_with_audio(&core.project(), SR, audio);
    render_offline(&ep, SR, frames, 333)
        .chunks_exact(2)
        .map(|f| f[0])
        .collect()
}

fn render(core: &Core, frames: usize) -> Vec<f32> {
    let audio = buffers(core);
    render_with(core, &audio, frames)
}

/// First index in `x[from..]` whose |s| exceeds the onset floor.
fn onset(x: &[f32], from: usize) -> Option<usize> {
    x[from..]
        .iter()
        .position(|&s| s.abs() > 0.01)
        .map(|p| p + from)
}

fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0f32, |m, s| m.max(s.abs()))
}

/// Positive-going zero crossings — a tone of `f` Hz gives `f × dur`.
fn up_crossings(x: &[f32]) -> usize {
    x.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count()
}

fn all_zero(x: &[f32]) -> bool {
    x.iter().all(|&s| s == 0.0)
}

fn step_frame(step: u64) -> usize {
    (step * STEP_TICKS * SPT) as usize
}

#[test]
fn every_slice_triggers_at_its_step() {
    let dir = temp_dir("every");
    let (mut core, track, pattern, slot) = slicer_project(&dir);
    // One note per slice: key 36+i on step STEPS[i] — each step's
    // sound must be slice i's burst starting on the step's frame.
    let notes = STEPS
        .iter()
        .enumerate()
        .map(|(i, &s)| note(ROOT + i as u64, s * STEP_TICKS))
        .collect();
    add_clip(&mut core, &track, &pattern, &slot, notes);
    let out = render(&core, RENDER);

    for (i, &step) in STEPS.iter().enumerate() {
        let start_f = step_frame(step);
        let len_f = SLICE_FRAMES[i];
        // Energy appears at the step's frame, within 1 ms — the
        // preceding gap is checked silent by the previous iteration
        // (and below for slice 0).
        let on = onset(&out, start_f).unwrap_or_else(|| panic!("slice {i} never sounded"));
        assert!(
            on - start_f <= MS,
            "slice {i} onset at frame {on}, expected within 1 ms of {start_f}"
        );
        // The sounding region is slice i's burst: its peak amplitude
        // is AMP[i] (well separated from the other slices' levels).
        let p = peak(&out[start_f + 200..start_f + len_f - 200]);
        assert!(
            (f64::from(p) - AMP[i]).abs() < 0.03,
            "slice {i} peak {p}, expected {} — wrong slice content?",
            AMP[i]
        );
        // And its frequency is FREQ[i] over a mid region (±5 %).
        let n = up_crossings(&out[start_f + 2_000..start_f + len_f - 2_000]) as f64;
        let want = FREQ[i] * (len_f - 4_000) as f64 / f64::from(SR);
        assert!(
            (n - want).abs() / want < 0.05,
            "slice {i} freq ≈ {} Hz, expected {}",
            n * f64::from(SR) / (len_f - 4_000) as f64,
            FREQ[i]
        );
        // The audio between slices is silent: nothing sounds from the
        // slice's end until the next step (or the render end).
        let next = STEPS.get(i + 1).map(|&s| step_frame(s)).unwrap_or(RENDER);
        assert!(
            all_zero(&out[start_f + len_f..next]),
            "energy past slice {i}'s range"
        );
    }
}

#[test]
fn slice_plays_only_its_range() {
    let dir = temp_dir("range");
    let (mut core, track, pattern, slot) = slicer_project(&dir);
    // A single note on slice 1 (key 37): only burst 1 may sound.
    add_clip(&mut core, &track, &pattern, &slot, vec![note(ROOT + 1, 0)]);
    let out = render(&core, 48_000);

    let on = onset(&out, 0).expect("slice 1 never sounded");
    assert!(on <= MS, "onset {on}, expected at frame 0");
    // Slice 1's amplitude is 0.45 — bursts 0/2/3 peak at
    // 0.30/0.60/0.75, all outside the tolerance.
    let p = peak(&out[200..14_200]);
    assert!(
        (f64::from(p) - AMP[1]).abs() < 0.03,
        "peak {p}, expected slice 1's {}",
        AMP[1]
    );
    // And slice 1's frequency — 800 Hz, not 400/1200/1600.
    let n = up_crossings(&out[2_000..14_000]) as f64;
    let want = FREQ[1] * 12_000.0 / f64::from(SR);
    assert!(
        (n - want).abs() / want < 0.05,
        "freq ≈ {} Hz, expected {}",
        n * f64::from(SR) / 12_000.0,
        FREQ[1]
    );
    // Slice 1 spans [0.5, 0.8) — 14 400 frames — then silence.
    assert!(all_zero(&out[SLICE_FRAMES[1]..]));
}

#[test]
fn slicer_with_missing_audio_is_silent() {
    let dir = temp_dir("missing");
    let (mut core, track, pattern, slot) = slicer_project(&dir);
    add_clip(&mut core, &track, &pattern, &slot, vec![note(ROOT, 0)]);
    // The buffer never arrived (blob not synced): compile must not
    // panic and the render stays silent.
    let out = render_with(&core, &AudioBuffers::new(), RENDER);
    assert!(all_zero(&out));
}

#[test]
fn out_of_range_key_is_silent() {
    let dir = temp_dir("oor");
    let (mut core, track, pattern, slot) = slicer_project(&dir);
    // Keys below root_key and at/above root_key + 4 have no slice.
    add_clip(
        &mut core,
        &track,
        &pattern,
        &slot,
        vec![note(ROOT - 1, 0), note(ROOT + 4, 8 * STEP_TICKS)],
    );
    let out = render(&core, RENDER);
    assert!(all_zero(&out));
}

#[test]
fn muted_slicer_track_is_silent() {
    let dir = temp_dir("mute");
    let (mut core, track, pattern, slot) = slicer_project(&dir);
    add_clip(&mut core, &track, &pattern, &slot, vec![note(ROOT, 0)]);
    dispatch(
        &mut core,
        Command::SetTrackMute {
            track: track.clone(),
            mute: true,
        },
    );
    let out = render(&core, 96_000);
    assert!(all_zero(&out));
}

#[test]
fn slice_detune_shifts_rate() {
    let dir = temp_dir("detune");
    let (mut core, track, pattern, slot) = slicer_project(&dir);
    // +12 semitones doubles the rate — kit-detune rules apply to
    // slices too: slice 1's 0.3 s plays in 0.15 s at 1600 Hz.
    let mut detuned = note(ROOT + 1, 0);
    detuned.detune = Some(12.0);
    add_clip(&mut core, &track, &pattern, &slot, vec![detuned]);
    let out = render(&core, 48_000);

    // Half the slice frames at rate 2.0 (the last slice frames are
    // the tail fade — allow a small slack).
    assert!(all_zero(&out[SLICE_FRAMES[1] / 2 + 200..]));
    let n = up_crossings(&out[1_000..7_000]) as f64;
    let want = FREQ[1] * 2.0 * 6_000.0 / f64::from(SR);
    assert!(
        (n - want).abs() / want < 0.05,
        "detuned freq ≈ {} Hz, expected {}",
        n * f64::from(SR) / 6_000.0,
        FREQ[1] * 2.0
    );
}

#[test]
fn slicer_to_kit_renders_identically() {
    let dir = temp_dir("to-kit");
    let (mut core, track, pattern, slot) = slicer_project(&dir);
    // A pattern hitting every slice, like every_slice_triggers_at_its_step.
    let notes = STEPS
        .iter()
        .enumerate()
        .map(|(i, &s)| note(ROOT + i as u64, s * STEP_TICKS))
        .collect();
    add_clip(&mut core, &track, &pattern, &slot, notes);
    let audio = buffers(&core);
    let before = render_with(&core, &audio, RENDER);

    dispatch(
        &mut core,
        Command::SlicerToKit {
            track: track.clone(),
        },
    );
    let after = render_with(&core, &audio, RENDER);

    assert_eq!(before.len(), after.len());
    let max_diff = before
        .iter()
        .zip(&after)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max);
    assert!(
        max_diff < 1e-6,
        "the converted kit must render identically — max sample diff {max_diff}"
    );
    assert!(
        peak(&after) > 0.01,
        "the converted render must not be silent"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn kit_pad_with_audio_id_plays() {
    let dir = temp_dir("kit-aid");
    let (mut core, track, pattern, slot) = slicer_project(&dir);
    dispatch(
        &mut core,
        Command::SlicerToKit {
            track: track.clone(),
        },
    );
    // A single note on slice 1's key — the AudioId pad must one-shot
    // just its trimmed range, like slice_plays_only_its_range.
    add_clip(&mut core, &track, &pattern, &slot, vec![note(ROOT + 1, 0)]);
    let out = render(&core, 48_000);

    let on = onset(&out, 0).expect("the AudioId pad never sounded");
    assert!(on <= MS, "onset {on}, expected at frame 0");
    let p = peak(&out[200..14_200]);
    assert!(
        (f64::from(p) - AMP[1]).abs() < 0.03,
        "peak {p}, expected slice 1's {}",
        AMP[1]
    );
    assert!(
        all_zero(&out[SLICE_FRAMES[1]..]),
        "the pad stops at its end fraction"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn kit_pad_with_missing_audio_is_silent() {
    let dir = temp_dir("kit-miss");
    let (mut core, track, pattern, slot) = slicer_project(&dir);
    dispatch(
        &mut core,
        Command::SlicerToKit {
            track: track.clone(),
        },
    );
    add_clip(&mut core, &track, &pattern, &slot, vec![note(ROOT, 0)]);
    // The buffer never arrived (blob not synced): compile must not
    // panic and the render stays silent.
    let out = render_with(&core, &AudioBuffers::new(), RENDER);
    assert!(all_zero(&out));
    let _ = std::fs::remove_dir_all(&dir);
}
