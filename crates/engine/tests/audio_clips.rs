//! C-105 M5-5 acceptance tests: `Clip::AudioClip` on an audio track
//! sounds in the engine — placed on its tick, sourced from
//! `src_offset_sec`, cut at the clip end (or the file end), muted
//! with the clip or the track, chased when the playhead starts inside
//! it, and never voice-stolen by pattern hits.
//!
//! WAVs are generated with hound into a per-test temp dir and go in
//! through real commands (`import_audio`, `add_audio_clip`); buffers
//! reach the engine through `compile_with_audio` + `decode_mono` —
//! the same path the Dispatcher drives. Projects run at 120 BPM /
//! 48 kHz (SPT = 25 frames/tick).

use std::path::{Path, PathBuf};
use std::sync::Arc;

// The disabler is installed so `clip_fades_no_alloc`'s
// `assert_no_alloc` guard can catch heap traffic in `process`
// (permissive outside guards — the other tests are unaffected).
#[cfg(debug_assertions)]
#[global_allocator]
static A: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;

use rdaw_core::{Command, Core, DispatchOk, Origin, BAR_TICKS};
use rdaw_engine::{compile_with_audio, decode_mono, render_offline, AudioBuffers, Engine};

const SR: u32 = 48_000;
/// Samples per tick at 120 BPM / 48 kHz.
const SPT: f64 = 25.0;
/// Ticks per second of audio at 120 BPM (1920 = 0.5 bars = 2 beats).
const TICKS_PER_SEC: u64 = 1920;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

fn dispatch(core: &mut Core, cmd: Command) -> DispatchOk {
    core.dispatch(cmd, user()).expect("command")
}

/// A mono i16 WAV at `dir/name`, `frames` samples mapped by `f`.
fn write_wav(
    dir: &Path,
    name: &str,
    sample_rate: u32,
    frames: u32,
    f: impl Fn(u32) -> f32,
) -> PathBuf {
    let path = dir.join(name);
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(&path, spec).unwrap();
    for i in 0..frames {
        w.write_sample((f(i).clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16)
            .unwrap();
    }
    w.finalize().unwrap();
    path
}

fn core_at_120() -> Core {
    let mut core = Core::new_empty();
    dispatch(&mut core, Command::SetTempo { bpm: 120.0 });
    core
}

fn add_audio_track(core: &mut Core) -> String {
    dispatch(
        core,
        Command::AddTrack {
            kind: "audio".to_string(),
            instrument_preset: None,
            name: None,
            index: None,
        },
    )
    .value["track_id"]
        .as_str()
        .expect("track_id")
        .to_string()
}

fn import(core: &mut Core, path: &Path) -> String {
    dispatch(
        core,
        Command::ImportAudio {
            path: path.to_string_lossy().into_owned(),
        },
    )
    .value["audio_id"]
        .as_str()
        .expect("audio_id")
        .to_string()
}

fn add_clip(core: &mut Core, track: &str, audio: &str, start: u64, len: Option<u64>) -> String {
    dispatch(
        core,
        Command::AddAudioClip {
            track: track.to_string(),
            audio: audio.to_string(),
            start,
            len,
        },
    )
    .value["clip_id"]
        .as_str()
        .expect("clip_id")
        .to_string()
}

/// Audio track + one clip: `(core, track_id, clip_id)`.
fn audio_project(wav: &Path, start: u64, len: Option<u64>) -> (Core, String, String) {
    let mut core = core_at_120();
    let audio = import(&mut core, wav);
    let track = add_audio_track(&mut core);
    let clip = add_clip(&mut core, &track, &audio, start, len);
    (core, track, clip)
}

/// Every `project.audio` entry decoded at the engine rate — the same
/// buffers the Dispatcher's cache hands `compile_with_audio`. The map
/// must outlive the render (the AudioBuffers invariant).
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

/// Offline render → mono mixdown (one channel; both carry the same
/// mono clip at center pan).
fn render(core: &Core, frames: usize) -> Vec<f32> {
    let audio = buffers(core);
    let ep = compile_with_audio(&core.project(), SR, &audio);
    render_offline(&ep, SR, frames, 333)
        .chunks_exact(2)
        .map(|f| f[0])
        .collect()
}

fn all_zero(x: &[f32]) -> bool {
    x.iter().all(|&s| s == 0.0)
}

#[test]
fn audio_clip_lands_on_its_start_tick() {
    let dir = tempfile::TempDir::new().unwrap();
    // One second of constant 0.5; at 120 BPM that is exactly 1920 ticks.
    let wav = write_wav(dir.path(), "tone.wav", SR, SR, |_| 0.5);
    let (core, _track, _clip) = audio_project(&wav, BAR_TICKS, None);

    let x = render(&core, (2 * BAR_TICKS) as usize * SPT as usize);
    let start = (BAR_TICKS as f64 * SPT) as usize; // 96 000
    let end = ((BAR_TICKS + TICKS_PER_SEC) as f64 * SPT) as usize; // 144 000
    assert!(all_zero(&x[..start]), "must be silent before the clip");
    assert!(
        (x[start] - 0.5).abs() < 0.01,
        "first sounding frame = clip start: {}",
        x[start]
    );
    assert!(
        x[start..end].iter().all(|&s| (s - 0.5).abs() < 0.01),
        "clip body holds the source level"
    );
    assert!(
        all_zero(&x[end..]),
        "silent after the clip end (file end, here)"
    );
}

#[test]
fn audio_clip_src_offset_and_clip_end() {
    let dir = tempfile::TempDir::new().unwrap();
    // 1 s ramp 0→1: the output value names the source frame.
    let ramp = write_wav(dir.path(), "ramp.wav", SR, SR, |i| i as f32 / SR as f32);
    let (mut core, _track, clip) = audio_project(&ramp, 0, None);

    // Left-trim 480 ticks (0.25 s): the clip keeps its absolute audio
    // — take src_offset_sec becomes 0.25, so the first sounding
    // sample is source frame 12 000 (value 0.25). Then shorten the
    // clip to 960 ticks: it must cut mid-file at its end tick.
    dispatch(
        &mut core,
        Command::TrimClip {
            clip: clip.clone(),
            start: Some(480),
            len: None,
        },
    );
    dispatch(
        &mut core,
        Command::TrimClip {
            clip,
            start: None,
            len: Some(960),
        },
    );
    let x = render(&core, (BAR_TICKS as usize) * SPT as usize);
    let clip_start = (480.0 * SPT) as usize; // 12 000
    let clip_end = ((480 + 960) as f64 * SPT) as usize; // 36 000
    assert!(all_zero(&x[..clip_start]), "silent before the clip");
    assert!(
        (x[clip_start] - 0.25).abs() < 0.005,
        "src_offset 0.25 s → first sample = source 12 000 (0.25): {}",
        x[clip_start]
    );
    // Mid-clip the output tracks the ramp source frame-for-frame.
    let mid = clip_start + 10_000;
    assert!(
        (x[mid] - mid as f32 / SR as f32).abs() < 0.005,
        "mid-clip sample = source frame {mid}: {}",
        x[mid]
    );
    // The clip end cuts a still-longer file (release ≤ 64 frames).
    assert!(
        all_zero(&x[clip_end + 128..]),
        "silent after the clip end frame"
    );

    // A clip longer than its file: sounds until the file end, then
    // silence to the clip end.
    let short = write_wav(dir.path(), "short.wav", SR, SR / 2, |_| 0.5);
    let mut core2 = core_at_120();
    let audio2 = import(&mut core2, &short);
    let track2 = add_audio_track(&mut core2);
    add_clip(&mut core2, &track2, &audio2, 0, Some(2 * TICKS_PER_SEC));
    let x = render(&core2, (2 * TICKS_PER_SEC) as usize * SPT as usize); // 96 000
    let file_end = (SR / 2) as usize; // 24 000
    assert!(
        x[..file_end].iter().all(|&s| (s - 0.5).abs() < 0.01),
        "the file sounds in full"
    );
    assert!(
        all_zero(&x[file_end..]),
        "silent after the file end though the clip runs on"
    );
}

#[test]
fn muted_audio_clip_and_track_are_silent() {
    let dir = tempfile::TempDir::new().unwrap();
    let wav = write_wav(dir.path(), "tone.wav", SR, SR / 2, |_| 0.5);
    let (mut core, track, clip) = audio_project(&wav, 0, None);
    let frames = (BAR_TICKS as usize) * SPT as usize;
    assert!(!all_zero(&render(&core, frames)), "sanity: it sounds");

    // Clip muted → silent.
    dispatch(
        &mut core,
        Command::SetClipMuted {
            clips: vec![clip.clone()],
            muted: true,
        },
    );
    assert!(all_zero(&render(&core, frames)), "muted clip is silent");
    dispatch(
        &mut core,
        Command::SetClipMuted {
            clips: vec![clip],
            muted: false,
        },
    );

    // Track muted → silent.
    dispatch(
        &mut core,
        Command::SetTrackMute {
            track: track.clone(),
            mute: true,
        },
    );
    assert!(all_zero(&render(&core, frames)), "muted track is silent");
    dispatch(
        &mut core,
        Command::SetTrackMute {
            track: track.clone(),
            mute: false,
        },
    );

    // Another track soloed → silent.
    let other = add_audio_track(&mut core);
    dispatch(
        &mut core,
        Command::SetTrackSolo {
            track: other,
            solo: true,
        },
    );
    assert!(
        all_zero(&render(&core, frames)),
        "a non-solo track under a solo is silent"
    );
}

#[test]
fn audio_clip_resampled_44100_to_48000() {
    let dir = tempfile::TempDir::new().unwrap();
    // 1 s of constant 0.5 at 44.1 kHz → resampled buffer is 48 000
    // frames. The clip is deliberately longer (2 s of ticks) so the
    // buffer reaches its natural end — no release tail to count.
    let wav = write_wav(dir.path(), "tone44.wav", 44_100, 44_100, |_| 0.5);
    let (core, _track, _clip) = audio_project(&wav, 0, Some(2 * TICKS_PER_SEC));

    let x = render(&core, (BAR_TICKS as usize) * SPT as usize); // 96 000
    let sounding = x.iter().take_while(|&&s| s != 0.0).count();
    assert!(
        (44_100f64 * f64::from(SR) / 44_100.0 - sounding as f64).abs() <= 2.0,
        "44.1 kHz × 48/44.1 ≈ 48 000 sounding frames, got {sounding}"
    );
    assert!(all_zero(&x[48_100..]), "silent after the resampled end");
}

#[test]
fn playhead_inside_audio_clip_chases() {
    let dir = tempfile::TempDir::new().unwrap();
    let ramp = write_wav(dir.path(), "ramp.wav", SR, SR, |i| i as f32 / SR as f32);
    let (core, _track, _clip) = audio_project(&ramp, 0, None);
    let audio = buffers(&core);
    let ep = compile_with_audio(&core.project(), SR, &audio);

    // Seek mid-clip (tick 960 → frame 24 000 → source 24 000 = 0.5),
    // then play: the chase must start the ramp at its source position
    // with only the short MIN_FADE entry, not from the clip start.
    let mut engine = Engine::new(SR);
    engine.set_project(Arc::new(ep));
    engine.set_playhead(960);
    engine.play();
    let mut out = vec![0.0f32; 2 * 24_000];
    for chunk in out.chunks_mut(333 * 2) {
        engine.process(chunk);
    }
    let x: Vec<f32> = out.chunks_exact(2).map(|f| f[0]).collect();
    assert!(x[0] > 0.0 && x[0] < 0.1, "chase fades in: {}", x[0]);
    for k in [64usize, 1_000, 5_000, 20_000] {
        let want = (24_000 + k) as f32 / SR as f32;
        assert!(
            (x[k] - want).abs() < 0.01,
            "frame {k}: chase source position {want}, got {}",
            x[k]
        );
    }

    // Same chase, but the seek lands while already playing.
    let mut engine = Engine::new(SR);
    engine.set_project(Arc::new(compile_with_audio(&core.project(), SR, &audio)));
    engine.play();
    let mut warm = vec![0.0f32; 2 * 1_000];
    engine.process(&mut warm);
    engine.set_playhead(960);
    for chunk in out.chunks_mut(333 * 2) {
        engine.process(chunk);
    }
    let x: Vec<f32> = out.chunks_exact(2).map(|f| f[0]).collect();
    for k in [64usize, 1_000, 5_000] {
        let want = (24_000 + k) as f32 / SR as f32;
        assert!(
            (x[k] - want).abs() < 0.01,
            "playing seek frame {k}: want {want}, got {}",
            x[k]
        );
    }
}

#[test]
fn audio_clip_chases_on_loop_wrap() {
    let dir = tempfile::TempDir::new().unwrap();
    let ramp = write_wav(dir.path(), "ramp.wav", SR, SR, |i| i as f32 / SR as f32);
    let (mut core, _track, _clip) = audio_project(&ramp, 0, None);
    // A loop inside the clip (ticks 240..480 → frames 6 000..12 000):
    // every wrap must restart the clip's voice at the loop start's
    // source position.
    dispatch(
        &mut core,
        Command::SetLoop {
            start: Some(240),
            end: Some(480),
            clear: None,
        },
    );
    let x = render(&core, 30_000);
    // Lap 1 plays source 0..12 000; every later lap replays the loop
    // region's source range 6 000..12 000.
    let lap2 = |k: usize| (x[12_000 + k] - (6_000 + k) as f32 / SR as f32).abs();
    let lap3 = |k: usize| (x[18_000 + k] - (6_000 + k) as f32 / SR as f32).abs();
    for k in [200usize, 1_000, 4_000, 5_900] {
        assert!(lap2(k) < 0.01, "lap 2 frame {k}: {}", x[12_000 + k]);
        assert!(lap3(k) < 0.01, "lap 3 frame {k}: {}", x[18_000 + k]);
    }
}

#[test]
fn missing_audio_buffer_is_silent_not_panic() {
    let dir = tempfile::TempDir::new().unwrap();
    let wav = write_wav(dir.path(), "tone.wav", SR, SR / 2, |_| 0.5);
    let (core, _track, _clip) = audio_project(&wav, 0, None);
    // A project with an audio clip but no decoded buffers — the
    // unsynced-blob case: silent, never a panic.
    let ep = compile_with_audio(&core.project(), SR, &AudioBuffers::new());
    assert!(ep.audio_events.is_empty());
    let stereo = render_offline(&ep, SR, 48_000, 333);
    assert!(stereo.iter().all(|&s| s == 0.0));
}

#[test]
fn audio_clip_survives_project_swap() {
    let dir = tempfile::TempDir::new().unwrap();
    let ramp = write_wav(dir.path(), "ramp.wav", SR, SR, |i| i as f32 / SR as f32);
    let (mut core, _track, _clip) = audio_project(&ramp, 0, None);
    let audio = buffers(&core);

    let mut engine = Engine::new(SR);
    engine.set_project(Arc::new(compile_with_audio(&core.project(), SR, &audio)));
    engine.play();
    // Play into the middle of the clip (source frame 30 000).
    let mut warm = vec![0.0f32; 2 * 30_000];
    engine.process(&mut warm);

    // An unrelated tempo-free edit swaps in a recompiled project: the
    // sounding voice survives on its own Arc — no re-chase, so the
    // ramp continues at single amplitude (a doubled voice would read
    // ~2×).
    dispatch(
        &mut core,
        Command::RenameProject {
            name: "Swapped".to_string(),
        },
    );
    engine.set_project(Arc::new(compile_with_audio(&core.project(), SR, &audio)));
    let mut out = vec![0.0f32; 2 * 17_900];
    for chunk in out.chunks_mut(333 * 2) {
        engine.process(chunk);
    }
    let x: Vec<f32> = out.chunks_exact(2).map(|f| f[0]).collect();
    for k in [0usize, 1_000, 5_000, 17_000] {
        let want = (30_000 + k) as f32 / SR as f32;
        assert!(
            (x[k] - want).abs() < 0.02,
            "frame {k}: the old voice continues at {want}, got {} (a re-chase would double it)",
            x[k]
        );
    }
}

#[test]
fn audio_clip_not_stolen_by_busy_pattern() {
    let dir = tempfile::TempDir::new().unwrap();
    let wav = write_wav(dir.path(), "tone.wav", SR, SR, |_| 0.5);
    let (mut core, _track, _clip) = audio_project(&wav, 0, None);

    // A kit track firing 80 overlapping hits inside the first step —
    // far more than the kit voice range holds — while the clip plays.
    let kit = dispatch(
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
        .unwrap()
        .to_string();
    let r = dispatch(
        &mut core,
        Command::CreatePattern {
            track: kit.clone(),
            name: None,
            length_ticks: Some(BAR_TICKS),
        },
    );
    let pattern = r.value["pattern_id"].as_str().unwrap().to_string();
    let slot = r.value["slot_id"].as_str().unwrap().to_string();
    dispatch(
        &mut core,
        Command::AddNotes {
            pattern,
            notes: (0..80u64)
                .map(|i| rdaw_core::NewNote {
                    key: 36,
                    start: i * 3,
                    len: 240,
                    vel: None,
                    detune: None,
                })
                .collect(),
        },
    );
    dispatch(
        &mut core,
        Command::AddPatternClip {
            track: kit,
            slot: Some(slot),
            pattern: None,
            start: 0,
            len: Some(240),
        },
    );

    let x = render(&core, SR as usize); // 48 000 = the whole clip
                                        // The 80 kicks ring for ~21 600 frames and lift the mix well
                                        // above the clip's constant 0.5; afterwards only the un-stolen
                                        // clip remains to its end.
    assert!(
        x[..20_000].iter().any(|&s| s.abs() > 0.6),
        "sanity: the busy pattern sounds above the clip level"
    );
    assert!(
        x[30_000..47_900].iter().all(|&s| (s - 0.5).abs() < 0.05),
        "the clip plays to its end despite >64 kit hits"
    );
}

/// C-117: an imported MP3 decodes through the same `decode_mono` path
/// WAVs use and sounds at the clip's start frame. The committed
/// fixture is a 1 s 440 Hz sine at 44.1 kHz (core's tests/fixtures)
/// carrying a Xing/LAME tag, so gapless decode removes the encoder
/// delay and the tone lands right on the clip's start frame (C-120).
#[test]
fn mp3_audio_clip_plays() {
    let mp3 = Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/fixtures/tone.mp3");
    assert!(mp3.is_file(), "MP3 fixture missing: {mp3:?}");

    let mut core = core_at_120();
    let audio = import(&mut core, &mp3);
    let track = add_audio_track(&mut core);
    add_clip(&mut core, &track, &audio, BAR_TICKS, None);

    // Decode directly: the MP3 blob resolves and resamples to 48 kHz.
    let buf = decode_mono(&core.audio_path(&audio).unwrap(), SR).expect("MP3 decodes");
    assert!(
        buf.len() > 40_000 && buf.len() < 60_000,
        "≈1 s at 48 kHz, got {} samples",
        buf.len()
    );
    assert!(
        buf.iter().any(|&s| s.abs() > 0.3),
        "the sine is in the buffer"
    );

    let x = render(
        &core,
        (BAR_TICKS + 2 * TICKS_PER_SEC) as usize * SPT as usize,
    );
    let start = (BAR_TICKS as f64 * SPT) as usize; // 96 000
    assert!(all_zero(&x[..start]), "silent before the clip");
    // Gapless decode trims the MP3 encoder delay, so the first loud
    // sample lands on the clip's start frame — the ±0.5 sine crosses
    // 0.1 within a few frames, 64 covers resampling slack.
    let onset = x[start..]
        .iter()
        .position(|&s| s.abs() > 0.1)
        .expect("the decoded MP3 sounds");
    assert!(
        onset <= 64,
        "MP3 sounds late: first |s|>0.1 {} frames after clip start",
        onset
    );
}

// ─── C-142 M7-1: clip gain + fades render ────────────────────────────

/// Peak |x| over a slice.
fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0f32, |m, s| m.max(s.abs()))
}

#[test]
fn clip_gain_minus_6db_halves_peak() {
    let dir = tempfile::TempDir::new().unwrap();
    // 1 s of constant 0.5 at 48 kHz; the clip plays it for 1920 ticks.
    let wav = write_wav(dir.path(), "tone.wav", SR, SR, |_| 0.5);
    let (mut core, _track, clip) = audio_project(&wav, 0, Some(TICKS_PER_SEC));
    dispatch(
        &mut core,
        Command::SetClipGain {
            clip,
            gain_db: -6.02,
        },
    );

    let frames = (TICKS_PER_SEC as usize) * SPT as usize; // 48 000
    let x = render(&core, frames + 2048);
    let p = peak(&x[..frames]);
    // −6.02 dB ≈ ×0.500 on a 0.5 source → 0.25.
    assert!((p - 0.25).abs() < 0.005, "peak ≈ 0.25, got {p}");
    assert!(all_zero(&x[frames + 128..]), "silent after the clip end");
}

#[test]
fn clip_fade_in_ramps_from_zero() {
    let dir = tempfile::TempDir::new().unwrap();
    let wav = write_wav(dir.path(), "tone.wav", SR, SR, |_| 0.5);
    let (mut core, _track, clip) = audio_project(&wav, 0, Some(TICKS_PER_SEC));
    // 96-tick fade-in = 2400 frames at SPT 25.
    dispatch(
        &mut core,
        Command::SetClipFades {
            clip,
            fade_in: Some(96),
            fade_out: None,
            curve: None,
        },
    );

    let frames = (TICKS_PER_SEC as usize) * SPT as usize;
    let x = render(&core, frames);
    assert_eq!(x[0], 0.0, "the fade starts at 0: {}", x[0]);
    assert!(
        x[..600].iter().all(|&s| s < 0.5 * 0.5),
        "first quarter of the fade stays below half: {}",
        x[600]
    );
    assert!(
        (x[1200] - 0.25).abs() < 0.02,
        "mid-fade ≈ half level: {}",
        x[1200]
    );
    assert!(
        (x[2400] - 0.5).abs() < 0.01,
        "fade complete at 2400 frames: {}",
        x[2400]
    );
    assert!(
        x[3000..frames - 128]
            .iter()
            .all(|&s| (s - 0.5).abs() < 0.01),
        "body holds the source level after the fade"
    );
}

#[test]
fn clip_fade_out_reaches_zero_at_clip_end() {
    let dir = tempfile::TempDir::new().unwrap();
    let wav = write_wav(dir.path(), "tone.wav", SR, SR, |_| 0.5);
    let (mut core, _track, clip) = audio_project(&wav, 0, Some(TICKS_PER_SEC));
    // 96-tick fade-out ending at the clip end (frame 48 000).
    dispatch(
        &mut core,
        Command::SetClipFades {
            clip,
            fade_in: None,
            fade_out: Some(96),
            curve: None,
        },
    );

    let frames = (TICKS_PER_SEC as usize) * SPT as usize; // clip end frame
    let x = render(&core, frames + 2048);
    assert!(
        (x[frames - 2400] - 0.5).abs() < 0.01,
        "full level at the fade start: {}",
        x[frames - 2400]
    );
    assert!(
        (x[frames - 1200] - 0.25).abs() < 0.02,
        "mid-fade ≈ half level: {}",
        x[frames - 1200]
    );
    assert_eq!(x[frames - 1], 0.0, "0 at the last clip frame");
    assert!(
        all_zero(&x[frames..]),
        "silent from the clip end — no release tail re-opens the envelope"
    );
}

/// The fade math is per-sample but allocation-free: `process` renders
/// a faded clip inside `assert_no_alloc` like every other voice path.
#[cfg(debug_assertions)]
#[test]
fn clip_fades_no_alloc() {
    use assert_no_alloc::{assert_no_alloc, reset_violation_count, violation_count};

    let dir = tempfile::TempDir::new().unwrap();
    let wav = write_wav(dir.path(), "tone.wav", SR, SR, |_| 0.5);
    let (mut core, _track, clip) = audio_project(&wav, 0, Some(TICKS_PER_SEC));
    dispatch(
        &mut core,
        Command::SetClipFades {
            clip,
            fade_in: Some(96),
            fade_out: Some(96),
            curve: Some("equal_power".to_string()),
        },
    );

    // Everything that may allocate is built before the guarded section.
    let audio = buffers(&core);
    let ep = compile_with_audio(&core.project(), SR, &audio);
    let mut engine = Engine::new(SR);
    engine.set_project(Arc::new(ep));
    engine.play();
    let mut buf = vec![0.0f32; 8192];

    reset_violation_count();
    assert_no_alloc(|| {
        for _ in 0..8 {
            engine.process(&mut buf);
        }
    });
    assert_eq!(
        violation_count(),
        0,
        "process() allocated while rendering clip fades"
    );
}

/// Replacing an audio file updates what an existing clip renders —
/// without touching the clip itself — and a shorter replacement simply
/// ends early.
#[test]
fn replace_audio_renders_new_audio_on_existing_clip() {
    let dir = tempfile::TempDir::new().unwrap();
    let v1 = write_wav(dir.path(), "v1.wav", SR, SR, |_| 0.25);
    let v2 = write_wav(dir.path(), "v2.wav", SR, SR / 2, |_| 0.75);
    let (mut core, _track, _clip) = audio_project(&v1, 0, Some(TICKS_PER_SEC));
    let audio_id = core.project().audio.keys().next().unwrap().clone();

    let frames = (TICKS_PER_SEC as usize) * SPT as usize;
    let before = render(&core, frames);
    assert!(
        (before[2_000] - 0.25).abs() < 0.02,
        "before replace: expected ~0.25, got {}",
        before[2_000]
    );

    dispatch(
        &mut core,
        Command::ReplaceAudio {
            audio: audio_id,
            path: v2.to_string_lossy().into_owned(),
        },
    );

    let after = render(&core, frames);
    assert!(
        (after[2_000] - 0.75).abs() < 0.02,
        "after replace: expected ~0.75, got {}",
        after[2_000]
    );
    // Replacement is half as long (0.5 s = 24 000 frames), so the tail
    // of the 1-second clip ends early in silence.
    assert!(
        all_zero(&after[26_000..frames]),
        "shorter replacement should end early in silence"
    );
}
