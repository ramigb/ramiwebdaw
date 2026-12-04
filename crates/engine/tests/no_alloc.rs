//! M1-5: `Engine::process` must never (de)allocate on the audio path
//! (docs/milestones.md:46-55). This binary installs `AllocDisabler` as
//! the global allocator, so any heap traffic while `assert_no_alloc`'s
//! guard is held is caught.
//!
//! The crate's `warn_debug` feature is enabled so violations count into
//! `violation_count()` instead of aborting the whole test binary
//! (default behaviour is `handle_alloc_error` → abort, which
//! `#[should_panic]` cannot catch). Both tests are debug-only: without
//! `warn_release` the disabler intentionally does nothing in release
//! builds and `violation_count` is not compiled.
#![cfg(debug_assertions)]

use std::sync::Arc;
use std::time::Duration;

use assert_no_alloc::{assert_no_alloc, reset_violation_count, violation_count, AllocDisabler};
use rdaw_core::{
    AutomationPoint, AutomationTarget, Command, Core, Instrument, NewNote, Origin, PadMode,
    Project, SamplerMode, TrackKind, BAR_TICKS, STEP_TICKS,
};
use rdaw_engine::{
    channel, compile_with_audio, decode_mono, kit_sample, AudioBuffers, Engine, InputSource,
    LoopbackLine, Preview, StreamErrorKind, StreamErrorLog,
};

#[global_allocator]
static A: AllocDisabler = AllocDisabler;

const SR: u32 = 48_000;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

/// Id of the pad mapped to `key` on `track`'s kit.
fn kit_pad_id(project: &Project, track: &str, key: u64) -> String {
    let track = project
        .tracks
        .iter()
        .find(|t| t.id == track)
        .expect("track");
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
        .expect("pad")
        .id
        .clone()
}

/// A project built to stress every `process` path that could want to
/// allocate: 80 kick notes packed inside a one-step loop (80 triggers
/// per lap forces voice stealing), a loop far shorter than the block
/// (several mid-block wraps per `process`), the metronome on, and —
/// C-105 — nine overlapping audio clips so the 8-slot audio range
/// steals (and retires a user buffer `Arc`) on every lap.
/// Returns the project plus its decoded [`AudioBuffers`] — the map
/// must stay alive for the whole render (the AudioBuffers invariant
/// makes a voice's `Arc` drop a refcount decrement, never a free).
/// Every gesture at once (phase 2: synth-family voices follow them live).
fn gestures() -> rdaw_core::NotePerformance {
    rdaw_core::NotePerformance {
        shift_ms: 3.0,
        gate: Some(1.5),
        bend: vec![[0.0, -100.0], [30.0, 0.0], [80.0, 200.0]],
        vibrato: Some(rdaw_core::Vibrato {
            delay_ms: 10.0,
            ramp_ms: 20.0,
            rate_hz: 6.0,
            depth_cents: 30.0,
            rate_end_hz: Some(7.0),
        }),
        expr: vec![[0.0, 0.3], [40.0, 1.0]],
        slur: false,
    }
}

fn perform_all(core: &mut Core, pattern: &str, ids: &serde_json::Value) {
    let notes = ids
        .as_array()
        .expect("note_ids")
        .iter()
        .map(|id| rdaw_core::NoteGestures {
            id: id.as_str().expect("id").into(),
            gestures: Some(gestures()),
        })
        .collect();
    core.dispatch(
        Command::SetPerformance {
            pattern: pattern.into(),
            notes,
            on: None,
            phrase: None,
        },
        user(),
    )
    .expect("set_performance");
}

fn busy_project() -> (Project, AudioBuffers) {
    let mut core = Core::new();
    core.dispatch(Command::SetTempo { bpm: 120.0 }, user())
        .expect("set_tempo");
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

    core.dispatch(
        Command::AddNotes {
            pattern: pattern.clone(),
            notes: (0..80)
                .map(|i| NewNote {
                    key: 36,
                    start: i * 3,
                    len: 240,
                    vel: None,
                    detune: None,
                })
                .collect(),
        },
        user(),
    )
    .expect("add_notes");

    // C-60: the guarded render must also walk the new pad paths — a
    // pitched pad (fractional reads), a gated pad (note-off countdown +
    // release stage) and alternating open/closed hats re-firing the
    // choke-group fade every lap.
    let kick_pad = kit_pad_id(&core.project(), &track, 36);
    let crash_pad = kit_pad_id(&core.project(), &track, 49);
    core.dispatch(
        Command::UpdatePad {
            track: track.clone(),
            pad: kick_pad,
            key: None,
            sample: None,
            gain_db: None,
            pan: None,
            pitch: Some(12.0),
            start: None,
            end: None,
            attack_ms: None,
            decay_ms: None,
            sustain: None,
            release_ms: None,
            choke: None,
            mode: None,
            mute: None,
            solo: None,
        },
        user(),
    )
    .expect("update_pad pitch");
    core.dispatch(
        Command::UpdatePad {
            track: track.clone(),
            pad: crash_pad,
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
            release_ms: Some(0.0),
            choke: None,
            mode: Some(PadMode::Gated),
            mute: None,
            solo: None,
        },
        user(),
    )
    .expect("update_pad gated");
    core.dispatch(
        Command::AddNotes {
            pattern,
            notes: [
                (46u64, 0u64, 240u64),
                (42, 60, 240),
                (46, 120, 240),
                (42, 180, 240),
                (49, 0, 60),
            ]
            .into_iter()
            .map(|(key, start, len)| NewNote {
                key,
                start,
                len,
                vel: None,
                detune: None,
            })
            .collect(),
        },
        user(),
    )
    .expect("add_notes pads");

    core.dispatch(
        Command::AddPatternClip {
            track,
            slot: Some(slot),
            pattern: None,
            start: 0,
            len: None,
        },
        user(),
    )
    .expect("add_pattern_clip");

    // C-84: a synth track too — 40 overlapping notes inside the same
    // one-step loop force the 32-voice pool to steal every lap, so
    // `process` walks the synth trigger/render path under the guard.
    let r = core
        .dispatch(
            Command::AddTrack {
                kind: "instrument".to_string(),
                instrument_preset: Some("synth_basic".to_string()),
                name: None,
                index: None,
            },
            user(),
        )
        .expect("add_track synth");
    let synth_track = r.value["track_id"].as_str().expect("track_id").to_string();
    let r = core
        .dispatch(
            Command::CreatePattern {
                track: synth_track.clone(),
                name: None,
                length_ticks: None,
            },
            user(),
        )
        .expect("create_pattern synth");
    let synth_pattern = r.value["pattern_id"]
        .as_str()
        .expect("pattern_id")
        .to_string();
    let synth_slot = r.value["slot_id"].as_str().expect("slot_id").to_string();
    let ids = core
        .dispatch(
            Command::AddNotes {
                pattern: synth_pattern.clone(),
                notes: (0..40)
                    .map(|i| NewNote {
                        key: 48 + i % 36,
                        start: i * 6,
                        len: 120,
                        vel: None,
                        detune: None,
                    })
                    .collect(),
            },
            user(),
        )
        .expect("add_notes synth")
        .value["note_ids"]
        .clone();
    perform_all(&mut core, &synth_pattern, &ids);
    core.dispatch(
        Command::AddPatternClip {
            track: synth_track,
            slot: Some(synth_slot),
            pattern: None,
            start: 0,
            len: None,
        },
        user(),
    )
    .expect("add_pattern_clip synth");

    // C-85: a mono 808 track — dense overlapping note-ons route through
    // the legato/glide path (pending queue, mid-glide retargets) under
    // the guard. The same dense notes also drive both Osmium models
    // (mono glide bass, and poly with voice stealing: 20 notes > 16 voices).
    for preset in ["808", "osmium_bass", "osmium"] {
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
            .expect("add_track 808");
        let bass_track = r.value["track_id"].as_str().expect("track_id").to_string();
        let r = core
            .dispatch(
                Command::CreatePattern {
                    track: bass_track.clone(),
                    name: None,
                    length_ticks: None,
                },
                user(),
            )
            .expect("create_pattern 808");
        let bass_pattern = r.value["pattern_id"]
            .as_str()
            .expect("pattern_id")
            .to_string();
        let bass_slot = r.value["slot_id"].as_str().expect("slot_id").to_string();
        let ids = core
            .dispatch(
                Command::AddNotes {
                    pattern: bass_pattern.clone(),
                    notes: (0..20)
                        .map(|i| NewNote {
                            key: 33 + i % 12,
                            start: i * 12,
                            len: 240,
                            vel: None,
                            detune: None,
                        })
                        .collect(),
                },
                user(),
            )
            .expect("add_notes 808")
            .value["note_ids"]
            .clone();
        perform_all(&mut core, &bass_pattern, &ids);
        core.dispatch(
            Command::AddPatternClip {
                track: bass_track,
                slot: Some(bass_slot),
                pattern: None,
                start: 0,
                len: None,
            },
            user(),
        )
        .expect("add_pattern_clip 808");
    }

    // C-86: a melodic sampler track — pitched voices sharing one
    // buffer through the same pool, gated note-offs (one with detune)
    // inside the one-step loop under the guard.
    let r = core
        .dispatch(
            Command::AddTrack {
                kind: "instrument".to_string(),
                instrument_preset: Some("sampler_melodic".to_string()),
                name: None,
                index: None,
            },
            user(),
        )
        .expect("add_track melodic");
    let mel_track = r.value["track_id"].as_str().expect("track_id").to_string();
    let r = core
        .dispatch(
            Command::CreatePattern {
                track: mel_track.clone(),
                name: None,
                length_ticks: None,
            },
            user(),
        )
        .expect("create_pattern melodic");
    let mel_pattern = r.value["pattern_id"]
        .as_str()
        .expect("pattern_id")
        .to_string();
    let mel_slot = r.value["slot_id"].as_str().expect("slot_id").to_string();
    core.dispatch(
        Command::AddNotes {
            pattern: mel_pattern,
            notes: (0..24)
                .map(|i| NewNote {
                    key: 35 + i % 24,
                    start: i * 10,
                    len: 30,
                    vel: None,
                    detune: (i % 3 == 0).then_some(7.0),
                })
                .collect(),
        },
        user(),
    )
    .expect("add_notes melodic");
    core.dispatch(
        Command::AddPatternClip {
            track: mel_track,
            slot: Some(mel_slot),
            pattern: None,
            start: 0,
            len: None,
        },
        user(),
    )
    .expect("add_pattern_clip melodic");

    // C-105: nine overlapping audio clips on one audio track inside
    // the same one-step loop. The reserved audio range holds 8
    // voices, so every lap the 9th trigger steals — retiring a
    // user-buffer `Arc` on the audio thread (a refcount decrement
    // under the decode-cache invariant). A real WAV goes in through
    // import_audio and is decoded exactly like the Dispatcher's
    // cache does.
    let dir = tempfile::tempdir().expect("tempdir");
    let wav = dir.path().join("clip.wav");
    {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: SR,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(&wav, spec).expect("wav");
        for _ in 0..24_000 {
            w.write_sample(16_384i16).expect("sample");
        }
        w.finalize().expect("finalize");
    }
    let audio_id = core
        .dispatch(
            Command::ImportAudio {
                path: wav.to_string_lossy().into_owned(),
            },
            user(),
        )
        .expect("import_audio")
        .value["audio_id"]
        .as_str()
        .expect("audio_id")
        .to_string();
    let r = core
        .dispatch(
            Command::AddTrack {
                kind: "audio".to_string(),
                instrument_preset: None,
                name: None,
                index: None,
            },
            user(),
        )
        .expect("add_track audio");
    let audio_track = r.value["track_id"].as_str().expect("track_id").to_string();
    for _ in 0..9 {
        core.dispatch(
            Command::AddAudioClip {
                track: audio_track.clone(),
                audio: audio_id.clone(),
                start: 0,
                len: Some(STEP_TICKS),
            },
            user(),
        )
        .expect("add_audio_clip");
    }
    // C-156: arm + monitor it — with a Ring input installed, `render`
    // then walks the per-chunk live-input drain and the monitor mix
    // under the guard.
    core.dispatch(
        Command::SetTrackArm {
            track: audio_track.clone(),
            arm: true,
        },
        user(),
    )
    .expect("set_track_arm");
    core.dispatch(
        Command::SetTrackMonitor {
            track: audio_track,
            monitor: true,
        },
        user(),
    )
    .expect("set_track_monitor");

    // One step (240 ticks = 6 000 frames at 120 BPM): a 1 s block wraps
    // eight times mid-block, re-firing all 80 notes each lap.
    core.dispatch(
        Command::SetLoop {
            start: Some(0),
            end: Some(STEP_TICKS),
            clear: None,
        },
        user(),
    )
    .expect("set_loop");
    core.dispatch(Command::SetMetronome { enabled: true }, user())
        .expect("set_metronome");

    // C-178: a send into the seeded "Reverb" return — the guarded
    // render then walks the post-insert/post-fader send → return →
    // master route through the strip graph (2 returns + a send).
    let first_track = core.project().tracks[0].id.clone();
    let first_return = core.project().returns[0].id.clone();
    core.dispatch(
        Command::SetSend {
            track: first_track.clone(),
            return_id: first_return,
            level_db: Some(0.0),
        },
        user(),
    )
    .expect("set_send");

    // C-179: an EQ insert on the first track — the guarded render
    // walks the biquad state (params, coefficient retargets) and the
    // seeded master limiter's peak detector + envelope; every swap
    // in `renderer_never_allocates` also exercises `carry_from`.
    let r = core
        .dispatch(
            Command::AddEffect {
                track: first_track.clone(),
                kind: "eq".to_string(),
                index: None,
            },
            user(),
        )
        .expect("add_effect eq");
    let eq = r.value["effect_id"]
        .as_str()
        .expect("effect_id")
        .to_string();
    core.dispatch(
        Command::SetEffectParam {
            track: first_track.clone(),
            effect: eq.clone(),
            param: "hpf_hz".to_string(),
            value: 300.0,
        },
        user(),
    )
    .expect("set_effect_param hpf");

    // C-182: a volume lane + an effect-param lane on the first track —
    // every guarded render evaluates both lanes per sub-chunk and
    // writes them into the live strip (fader ramp endpoints, in-place
    // `params` write) — the apply path must stay allocation-free.
    let r = core
        .dispatch(
            Command::AddAutomationLane {
                track: first_track.clone(),
                target: AutomationTarget::Volume,
            },
            user(),
        )
        .expect("add_automation_lane volume");
    let vol_lane = r.value["lane_id"].as_str().expect("lane_id").to_string();
    core.dispatch(
        Command::SetAutomationPoints {
            track: first_track.clone(),
            lane: vol_lane,
            points: vec![
                AutomationPoint {
                    ticks: 0,
                    value: 0.0,
                },
                AutomationPoint {
                    ticks: STEP_TICKS,
                    value: -12.0,
                },
            ],
        },
        user(),
    )
    .expect("set_automation_points volume");
    let r = core
        .dispatch(
            Command::AddAutomationLane {
                track: first_track.clone(),
                target: AutomationTarget::EffectParam {
                    effect: eq,
                    param: "hpf_hz".to_string(),
                },
            },
            user(),
        )
        .expect("add_automation_lane hpf");
    let hpf_lane = r.value["lane_id"].as_str().expect("lane_id").to_string();
    core.dispatch(
        Command::SetAutomationPoints {
            track: first_track.clone(),
            lane: hpf_lane,
            points: vec![
                AutomationPoint {
                    ticks: 0,
                    value: 20.0,
                },
                AutomationPoint {
                    ticks: STEP_TICKS,
                    value: 2000.0,
                },
            ],
        },
        user(),
    )
    .expect("set_automation_points hpf");

    // C-180: a delay insert on the same track — the guarded render
    // walks the smoothed fractional tap + feedback filter, and the
    // send above already runs the seeded "Reverb" return's FDN under
    // the guard. `renderer_never_allocates` additionally swaps to a
    // build whose `time_ms` differs, so the delay's carried-over
    // state + smoothed retarget run under the guard too.
    let r = core
        .dispatch(
            Command::AddEffect {
                track: first_track.clone(),
                kind: "delay".to_string(),
                index: None,
            },
            user(),
        )
        .expect("add_effect delay");
    let delay = r.value["effect_id"]
        .as_str()
        .expect("effect_id")
        .to_string();
    core.dispatch(
        Command::SetEffectParam {
            track: first_track.clone(),
            effect: delay,
            param: "time_ms".to_string(),
            value: 90.0,
        },
        user(),
    )
    .expect("set_effect_param time_ms");

    // C-181: a compressor on the kit track sidechained to the audio
    // track — a HIGHER bus index — so the guarded render walks the
    // source-first track order and the disjoint key slice. The spare
    // project in `renderer_never_allocates` changes `ratio`, so the
    // swap also exercises the compressor's param retarget under the
    // guard.
    let r = core
        .dispatch(
            Command::AddEffect {
                track: first_track.clone(),
                kind: "compressor".to_string(),
                index: None,
            },
            user(),
        )
        .expect("add_effect compressor");
    let comp = r.value["effect_id"]
        .as_str()
        .expect("effect_id")
        .to_string();
    let source_track = core
        .project()
        .tracks
        .last()
        .expect("audio track")
        .id
        .clone();
    core.dispatch(
        Command::SetCompressorSidechain {
            track: first_track,
            effect: comp,
            source: Some(source_track),
        },
        user(),
    )
    .expect("set_compressor_sidechain");

    let project = core.project();
    let audio: AudioBuffers = project
        .audio
        .iter()
        .map(|(id, f)| {
            let buf = decode_mono(&core.audio_path(id).expect("blob on disk"), SR).expect("decode");
            (f.hash.clone(), Arc::from(buf.as_slice()))
        })
        .collect();
    (project, audio)
}

#[test]
fn process_never_allocates() {
    let (project, audio) = busy_project();
    let ep = compile_with_audio(&project, SR, &audio);
    let n_buses = ep.mixer.buses.len();
    // Everything that may allocate is built BEFORE the guarded section:
    // the engine, the project `Arc`, and the output buffer.
    let mut engine = Engine::new(SR);
    engine.set_project(Arc::new(ep));
    engine.play();
    let mut buf = vec![0.0f32; SR as usize * 2];
    // C-62: seventeen kit previews — enough to force a preview-slot
    // steal — built outside the guard (decode allocates).
    let mut previews = ["snare", "kick", "clap", "rim", "tom"]
        .iter()
        .cycle()
        .take(17)
        .map(|n| kit_sample(n, 0.0).expect("kit sample"))
        .collect::<Vec<Preview>>()
        .into_iter();

    reset_violation_count();
    assert_no_alloc(|| {
        for _ in 0..8 {
            engine.process(&mut buf);
        }
        // Installing a preview voice is audio-path work too: choke
        // fade, slot take/steal — no allocation. The returned old
        // buffer is OnceLock-pinned, so its drop here is a refcount
        // bump, never a free.
        for p in previews.by_ref() {
            drop(engine.preview(p));
        }
        for _ in 0..8 {
            engine.process(&mut buf);
        }
        // A seek between blocks exercises cursor re-seeding too (and
        // must not silence the previews still ringing). 120 ticks
        // lands inside the nine audio clips — the chase restarts
        // them mid-source into the reserved voice range.
        engine.set_playhead(120);
        for _ in 0..8 {
            engine.process(&mut buf);
        }
    });
    assert_eq!(
        violation_count(),
        0,
        "process() allocated on the audio path"
    );
    // C-189: metering ran inside the guarded renders — every bus's
    // post-fader peak was `fetch_max`ed under the guard, and draining
    // the tap (control-side, allowed to allocate) shows levels moved.
    let mut peaks = Vec::new();
    engine.take_meters(n_buses, &mut peaks);
    assert_eq!(peaks.len(), n_buses);
    assert!(
        peaks.iter().any(|&(l, r)| l > 0.0 || r > 0.0),
        "the guarded render should have metered the busy project: {peaks:?}"
    );
}

/// C-37: `AudioRenderer::render` is what the live outputs actually call
/// (NullOutput thread, cpal callback) — it must satisfy the same rule
/// as `process`: control drains, project swaps with retire-to-ring,
/// channel mapping and publish, all allocation-free. Control sends stay
/// outside the guard: they run on the control thread, where allocation
/// is allowed.
#[test]
fn renderer_never_allocates() {
    let (project, audio) = busy_project();
    let (handle, mut renderer) = channel(SR);
    handle
        .set_project(Arc::new(compile_with_audio(&project, SR, &audio)))
        .expect("set_project");
    // Spare projects: swapping inside the guarded region retires the
    // old `Arc` through the return ring. C-180: the second spare
    // changes the delay insert's `time_ms` (same effect id + kind),
    // so the swap exercises the carried-over delay state's smoothed
    // retarget under the guard. C-181: same for the sidechained
    // compressor's `ratio`.
    let mut project_b = project.clone();
    for t in &mut project_b.tracks {
        for fx in &mut t.strip.fx {
            match fx.kind {
                rdaw_core::EffectKind::Delay => {
                    fx.params.insert("time_ms".to_string(), 140.0);
                }
                rdaw_core::EffectKind::Compressor => {
                    fx.params.insert("ratio".to_string(), 8.0);
                }
                _ => {}
            }
        }
    }
    let spares: Vec<Arc<_>> = [
        compile_with_audio(&project, SR, &audio),
        compile_with_audio(&project_b, SR, &audio),
    ]
    .into_iter()
    .map(Arc::new)
    .collect();
    // C-62: unpinned preview buffers — 18 back-to-back previews fill
    // the preview pool and force steals, so `render` exercises the
    // retire-ring handoff for real (the frees happen in the next send,
    // outside the guard).
    let mut previews = (0..18)
        .map(|_| Preview {
            buffer: Arc::from(vec![0.1f32; 512].as_slice()),
            gain: 1.0,
            pan_l: 1.0,
            pan_r: 1.0,
            rate: 1.0,
            start: 0,
            end: 512,
            attack: 0,
            decay: 0,
            sustain: 1.0,
            release: 0,
            cuts: true,
        })
        .collect::<Vec<Preview>>()
        .into_iter();
    // C-156: a live ring input on the monitored audio track — drained
    // every chunk and mixed into the output — under the same guard.
    let (mut input_tx, input_rx) = rtrb::RingBuffer::<f32>::new(1 << 15);
    for _ in 0..20_000 {
        input_tx.push(0.25).expect("input push");
    }
    handle
        .set_input(InputSource::Ring(input_rx))
        .expect("set_input");

    let mut out = vec![0.0f32; 512 * 6];
    let channel_counts = [1usize, 2, 6];

    reset_violation_count();
    for i in 0..60 {
        match i {
            1 => handle.play().expect("play"),
            10 => handle.set_playhead(120).expect("set_playhead"),
            20 => handle.set_project(Arc::clone(&spares[0])).expect("swap 1"),
            // C-126: a quantized swap — the engine picks the switch
            // point inside `process` (the one-step loop wraps long
            // before the next bar, so it lands on the loop start) and
            // the retired project leaves through the return ring.
            22 => handle
                .set_project_quantized(Arc::clone(&spares[0]), BAR_TICKS)
                .expect("quantized swap"),
            30 => {
                for p in previews.by_ref() {
                    handle.preview(p).expect("preview");
                }
            }
            40 => handle.set_project(Arc::clone(&spares[1])).expect("swap 2"),
            // C-126: a seek and a stop each flush a pending swap inside
            // the guarded render — the retired project still leaves
            // through the return ring.
            45 => handle
                .set_project_quantized(Arc::clone(&spares[0]), BAR_TICKS)
                .expect("quantized swap"),
            46 => handle.set_playhead(0).expect("seek with pending"),
            48 => handle
                .set_project_quantized(Arc::clone(&spares[1]), BAR_TICKS)
                .expect("quantized swap"),
            50 => handle.stop().expect("stop with pending"),
            _ => {}
        }
        let ch = channel_counts[i % channel_counts.len()];
        assert_no_alloc(|| {
            renderer.render(&mut out[..256 * ch], ch);
        });
    }
    assert_eq!(violation_count(), 0, "render() allocated on the audio path");
}

/// C-159/C-160/C-162: a whole recording cycle — arm, stamp, capture,
/// Loopback feed, `end_capture`'s ack and the retired capture's ride
/// home through the return ring — runs under the same guard as
/// `renderer_never_allocates`. Control-side calls
/// (`start_recording`, `request_recording_stop`, `finish_recording`,
/// `collect_garbage`, the `Recording` drop) spawn the writer, join it
/// and free what retired: they stay OUTSIDE the guard, exactly like
/// the control sends above.
///
/// Take 2's arm REPLACES take 1's running capture, so `begin_capture`
/// → `end_capture` retires the whole capture (producer + shared)
/// inside a guarded render. Dropping take 1's `Recording` then queues
/// a take-targeted stop that drains under the guard and must leave
/// take 2 capturing — the take-id match is all that stands between a
/// stale abort and the wrong take.
#[test]
fn renderer_recording_cycle_never_allocates() {
    let (handle, mut renderer) = channel(SR);
    // Loopback input installed before the guard — its `feed` and
    // `delayed` reads then run inside the guarded renders.
    handle
        .set_input(InputSource::Loopback(LoopbackLine::new(96)))
        .expect("set_input");
    let dir = tempfile::tempdir().expect("tempdir");
    let rec1 = handle
        .start_recording(&dir.path().join("take1.wav"), 0)
        .expect("start take 1");
    let mut out = vec![0.0f32; 512 * 2];

    reset_violation_count();
    // Cycle 1: the first guarded render drains SetInput +
    // StartRecording — arm, stamp, capture and the loopback feed all
    // happen under the guard.
    for _ in 0..4 {
        assert_no_alloc(|| renderer.render(&mut out, 2));
    }
    assert_eq!(renderer.capture_frames(), Some(4 * 512));
    // Cycle 2 REPLACES the running capture: the arm drains
    // begin_capture → end_capture(1), retiring the whole capture
    // through the return ring inside this guarded render.
    let rec2 = handle
        .start_recording(&dir.path().join("take2.wav"), 0)
        .expect("start take 2");
    assert_no_alloc(|| renderer.render(&mut out, 2));
    // Dropping take 1's Recording queues its take-targeted stop
    // (C-162); it drains under the guard and must miss take 2.
    drop(rec1);
    for _ in 0..2 {
        assert_no_alloc(|| renderer.render(&mut out, 2));
    }
    assert_eq!(
        renderer.capture_frames(),
        Some(3 * 512),
        "take 2 kept capturing through the stale stop"
    );
    // A normal stop ends take 2 under the guard: the ack stores, then
    // the second capture retires through the return ring.
    handle.request_recording_stop().expect("request stop");
    assert_no_alloc(|| renderer.render(&mut out, 2));
    assert_eq!(renderer.capture_frames(), None, "take 2 ended");
    assert_eq!(
        violation_count(),
        0,
        "a recording cycle allocated on the audio path"
    );
    // The retired take-2 capture came home through the return ring —
    // freed here on the control thread, never mid-render (take 1's
    // retired the same way and was freed inside `drop`'s GC pass).
    assert!(
        handle.collect_garbage() >= 1,
        "the retired capture came home"
    );
    // Control-side aftermath: join take 2's writer.
    handle
        .finish_recording(rec2, Duration::from_secs(2))
        .expect("finish take 2");
}

/// C-47: `StreamErrorLog::record` is what the cpal stream-error
/// callbacks call on the audio driver's thread — it must never
/// allocate, lock, do I/O or print (atomics only). The kinds stand in
/// for the `cpal::Error` values a stream would report; a control
/// thread drains the log with `take`.
#[test]
fn cpal_error_record_never_allocates() {
    let log = StreamErrorLog::new();
    // Built outside the guarded region — like the error values the
    // real callback receives from cpal.
    let kinds = [
        StreamErrorKind::DeviceNotAvailable,
        StreamErrorKind::Xrun,
        StreamErrorKind::DeviceNotAvailable,
    ];

    reset_violation_count();
    assert_no_alloc(|| {
        for _ in 0..1000 {
            for &kind in &kinds {
                log.record(kind);
            }
        }
    });
    assert_eq!(
        violation_count(),
        0,
        "StreamErrorLog::record allocated on the audio error path"
    );

    let (kind, count) = log.take().expect("errors were recorded");
    assert_eq!(count, 3000);
    assert_eq!(kind, StreamErrorKind::DeviceNotAvailable);
    assert!(log.take().is_none(), "a second take() sees an empty log");
}

/// Sound sculpt Phase 2: `Instrument::Resynth` with attack splice + voice
/// stealing (16 overlapping notes > 8 voices) must never allocate or free on
/// the audio thread.
#[test]
fn resynth_process_never_allocates() {
    use rdaw_core::{
        Clip, Note, Pattern, PatternOrigin, ResynthModel, ResynthPartial, Slot, Strip, Track,
        TrackRole,
    };
    use std::collections::BTreeMap;

    let model = ResynthModel {
        source_name: "noalloc".to_string(),
        f0_hz: 261.6256,
        root_key: 60,
        duration_sec: 0.5,
        partials: (1..=12)
            .map(|k| ResynthPartial {
                freq_ratio: k as f32,
                gain: 1.0,
                env: vec![0.4 / k as f32, 0.2 / k as f32, 0.05 / k as f32, 0.0],
            })
            .collect(),
        noise_bands: vec![[0.02; 10]; 4],
        attack_audio: Some("atk".to_string()),
        attack_ms: 30.0,
        brightness: 2.0,
        decay_stretch: 1.0,
        freeze_sec: None,
        morph_amount: 0.0,
        morph_target: None,
    };
    let mut audio = AudioBuffers::default();
    audio.insert("atk".to_string(), Arc::from(vec![0.1f32; 1440]));

    let notes: Vec<Note> = (0..16)
        .map(|i| Note {
            id: format!("n{i}"),
            key: 55 + (i as u8),
            start: i * 60,
            len: 960,
            vel: 0.8,
            detune: 0.0,
        })
        .collect();
    let mut patterns = BTreeMap::new();
    patterns.insert(
        "p1".to_string(),
        Pattern {
            id: "p1".to_string(),
            name: "P1".to_string(),
            length_ticks: BAR_TICKS,
            swing: 0.0,
            row_lengths: BTreeMap::new(),
            notes,
            origin: PatternOrigin::Manual,
            performance: rdaw_core::Performance {
                on: true,
                notes: (0..16).map(|i| (format!("n{i}"), gestures())).collect(),
            },
        },
    );
    let mut slots = BTreeMap::new();
    slots.insert(
        "s1".to_string(),
        Slot {
            id: "s1".to_string(),
            track: "t1".to_string(),
            variants: vec!["p1".to_string()],
            active: 0,
            keeper: None,
        },
    );
    let project = Project {
        tempo_bpm: 120.0,
        tracks: vec![Track {
            id: "t1".to_string(),
            name: "Resynth".to_string(),
            color: 0,
            role: TrackRole::Lead,
            kind: TrackKind::Instrument {
                instrument: Instrument::Resynth { model },
            },
            clips: vec![Clip::PatternClip {
                id: "c1".to_string(),
                slot: "s1".to_string(),
                start: 0,
                len: BAR_TICKS,
                offset: 0,
                muted: false,
            }],
            strip: Strip::default(),
            automation: Vec::new(),
            mute: false,
            solo: false,
        }],
        patterns,
        slots,
        ..Project::default()
    };

    let ep = Arc::new(compile_with_audio(&project, SR, &audio));
    let mut engine = Engine::new(SR);
    engine.set_project(Arc::clone(&ep));
    engine.play();

    let mut out = vec![0.0f32; 256 * 2];
    reset_violation_count();
    assert_no_alloc(|| {
        for _ in 0..80 {
            engine.process(&mut out);
        }
    });
    assert_eq!(
        violation_count(),
        0,
        "Instrument::Resynth allocated on the audio thread"
    );
    // Drain retired buffers outside the guard.
    while engine.take_retired_buffer().is_some() {}
    drop(audio);
}

#[test]
fn performed_plugin_note_reaches_the_processor_without_allocating() {
    use rdaw_core::PluginRef;
    use rdaw_engine::{PluginClock, PluginNote, PluginProcessor};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Debug, Default)]
    struct Recorder(AtomicUsize);

    impl PluginProcessor for Recorder {
        fn process(&self, _: &mut [f32], notes: &[PluginNote<'_>], _: bool, _: PluginClock) {
            for note in notes {
                if let Some(gestures) = note.gestures {
                    assert_eq!(gestures.controls(0.0).0, Some(-100.0));
                    self.0.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }

    let mut core = Core::new();
    let track = core.project().tracks[0].id.clone();
    let origin = user();
    let p = core
        .dispatch(
            Command::CreatePattern {
                track: track.clone(),
                name: None,
                length_ticks: None,
            },
            origin.clone(),
        )
        .unwrap()
        .value;
    let pattern = p["pattern_id"].as_str().unwrap();
    core.dispatch(
        Command::AddNotes {
            pattern: pattern.into(),
            notes: vec![NewNote {
                key: 60,
                start: 0,
                len: STEP_TICKS,
                vel: Some(1.0),
                detune: None,
            }],
        },
        origin.clone(),
    )
    .unwrap();
    core.dispatch(
        serde_json::from_value(serde_json::json!({
            "cmd":"add_pattern_clip","args":{"track":track,"pattern":pattern,"start":0}
        }))
        .unwrap(),
        origin,
    )
    .unwrap();
    let mut project = core.project();
    project.tracks[0].kind = TrackKind::Instrument {
        instrument: Instrument::Plugin {
            plugin: PluginRef::default(),
            params: Default::default(),
        },
    };
    let p = project.patterns.get_mut(pattern).unwrap();
    p.performance.on = true;
    p.performance
        .notes
        .insert(p.notes[0].id.clone(), gestures());

    let rec = Arc::new(Recorder::default());
    let mut ep = rdaw_engine::compile(&project, SR);
    ep.attach_plugins(
        &project,
        &[(track.clone(), rec.clone() as Arc<dyn PluginProcessor>)].into(),
    );
    let mut engine = Engine::new(SR);
    engine.set_project(Arc::new(ep));
    engine.play();
    let mut out = [0.0; 512];
    reset_violation_count();
    assert_no_alloc(|| engine.process(&mut out));
    assert_eq!(violation_count(), 0);
    assert_eq!(rec.0.load(Ordering::Relaxed), 1);

    // Flat keeps the stored gesture but the engine gives the plugin an ordinary note.
    project.patterns.get_mut(pattern).unwrap().performance.on = false;
    let mut ep = rdaw_engine::compile(&project, SR);
    ep.attach_plugins(
        &project,
        &[(track, rec.clone() as Arc<dyn PluginProcessor>)].into(),
    );
    engine.set_project(Arc::new(ep));
    engine.set_playhead(0);
    assert_no_alloc(|| engine.process(&mut out));
    assert_eq!(violation_count(), 0);
    assert_eq!(rec.0.load(Ordering::Relaxed), 1);
}

/// Guard sanity check: the disabler is live, so an allocation inside
/// `assert_no_alloc` IS counted.
#[test]
fn guard_detects_allocation() {
    reset_violation_count();
    assert_no_alloc(|| {
        let _v = Vec::<u8>::with_capacity(8);
    });
    assert!(
        violation_count() > 0,
        "the guard failed to flag an allocation inside assert_no_alloc"
    );
}
