//! M1-4/M1-5 acceptance tests: compile `Project` → `EngineProject`, the
//! allocation-free `Engine::process`, kit sampler voices, loop wrap,
//! the metronome, and offline render (docs/milestones.md:46-55).

use std::sync::Arc;

use rdaw_core::{
    Clip, Command, Core, Instrument, NewNote, Note, Origin, Pad, Pattern, PatternOrigin, Project,
    SamplerMode, Slot, Strip, Track, TrackKind, TrackRole, BAR_TICKS, PPQ,
};
use rdaw_engine::{channel, compile, render_offline, AudioRenderer, Engine};

const SR: u32 = 48_000;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

/// Kick (GM 36) on every quarter note of a one-bar pattern at 120 BPM,
/// one clip starting at tick 0, built through real commands on `core`
/// (kept by the caller so transport commands like `set_loop` follow).
/// `clip_len` lets tests make the clip longer than the pattern so
/// repeats unroll.
fn build_kick(core: &mut Core, clip_len: Option<u64>) {
    build_hit(core, 36, clip_len)
}

/// `build_kick` on any kit pad `key` — e.g. rim (GM 37), a 3 840-sample
/// hit whose tail can't overlap 250 ms-spaced hits at fast tempos.
fn build_hit(core: &mut Core, key: u8, clip_len: Option<u64>) {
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
            pattern,
            notes: [0, 960, 1920, 2880]
                .into_iter()
                .map(|start| NewNote {
                    key: u64::from(key),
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
            len: clip_len,
        },
        user(),
    )
    .expect("add_pattern_clip");
}

fn kick_project(clip_len: Option<u64>) -> Project {
    let mut core = Core::new();
    build_kick(&mut core, clip_len);
    core.project()
}

/// `build_hit` at a chosen tempo (the default is 120 BPM) and pad `key`.
fn kick_project_tempo(bpm: f64, key: u8) -> Project {
    let mut core = Core::new();
    build_hit(&mut core, key, None);
    core.dispatch(Command::SetTempo { bpm }, user())
        .expect("set_tempo");
    core.project()
}

/// `build_kick` plus a `set_loop` on the same core.
fn kick_project_looped(clip_len: Option<u64>, start: u64, end: u64) -> Project {
    let mut core = Core::new();
    build_kick(&mut core, clip_len);
    core.dispatch(
        Command::SetLoop {
            start: Some(start),
            end: Some(end),
            clear: None,
        },
        user(),
    )
    .expect("set_loop");
    core.project()
}

/// A two-bar pattern in a two-bar clip whose bars cannot be confused:
/// bar 1 kicks (GM 36) on the quarter notes, bar 2 rim hits (GM 37)
/// on the offbeats half a beat later. A render shows bar 1's grid,
/// bar 2's grid, or nothing — never a mix.
fn build_two_bars(core: &mut Core) {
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
                length_ticks: Some(BAR_TICKS * 2),
            },
            user(),
        )
        .expect("create_pattern");
    let pattern = r.value["pattern_id"]
        .as_str()
        .expect("pattern_id")
        .to_string();
    let slot = r.value["slot_id"].as_str().expect("slot_id").to_string();

    let notes = [0, 960, 1920, 2880]
        .into_iter()
        .map(|start| NewNote {
            key: 36,
            start,
            len: 240,
            vel: None,
            detune: None,
        })
        .chain([480, 1440, 2400, 3360].into_iter().map(|start| NewNote {
            key: 37,
            start: BAR_TICKS + start,
            len: 240,
            vel: None,
            detune: None,
        }))
        .collect();
    core.dispatch(Command::AddNotes { pattern, notes }, user())
        .expect("add_notes");

    core.dispatch(
        Command::AddPatternClip {
            track,
            slot: Some(slot),
            pattern: None,
            start: 0,
            len: Some(BAR_TICKS * 2),
        },
        user(),
    )
    .expect("add_pattern_clip");
}

/// Left channel of an interleaved stereo buffer.
fn mono(stereo: &[f32]) -> Vec<f32> {
    stereo.chunks_exact(2).map(|frame| frame[0]).collect()
}

/// Onset detector for isolated one-shot hits: an onset is the first sample
/// whose |x| rises above 40% of the signal peak while "armed". Armed starts
/// true (so a hit at sample 0 registers) and re-arms only after |x| stays
/// below 2% of peak for ≥500 consecutive samples — within a kick the
/// zero-crossing dips under that floor are ≤ ~320 samples, while the
/// silence before the next hit is ~2.3k. A 4800-sample (100 ms)
/// refractory rejects any double-trigger within a hit.
fn detect_onsets(x: &[f32]) -> Vec<usize> {
    let peak = x.iter().fold(0.0f32, |a, b| a.max(b.abs()));
    let hi = peak * 0.4;
    let lo = peak * 0.02;
    let mut onsets = Vec::new();
    let mut armed = true;
    let mut quiet = usize::MAX;
    let mut last = 0usize;
    for (i, &v) in x.iter().enumerate() {
        let a = v.abs();
        if a < lo {
            quiet = quiet.saturating_add(1);
        } else {
            quiet = 0;
        }
        if quiet >= 500 {
            armed = true;
        }
        if armed && a > hi && (onsets.is_empty() || i - last > 4800) {
            onsets.push(i);
            last = i;
            armed = false;
        }
    }
    onsets
}

/// Assert `onsets` is exactly `expected` (in frames), each within ±48
/// samples (±1 ms at 48 kHz).
fn assert_onsets(onsets: &[usize], expected: &[usize]) {
    assert_eq!(onsets.len(), expected.len(), "onsets: {onsets:?}");
    for (i, (&got, &want)) in onsets.iter().zip(expected.iter()).enumerate() {
        assert!(
            got.abs_diff(want) <= 48,
            "onset {i}: got {got}, want {want} (±48)"
        );
    }
}

#[test]
fn four_on_the_floor_onsets_at_120bpm() {
    let project = kick_project(None);
    let ep = compile(&project, SR);
    // 333 deliberately does not divide 24000 (one beat).
    let audio = render_offline(&ep, SR, SR as usize * 2, 333);
    let onsets = detect_onsets(&mono(&audio));
    assert_onsets(&onsets, &[0, 24_000, 48_000, 72_000]);
}

#[test]
fn onsets_independent_of_block_size() {
    let project = kick_project(None);
    let ep = compile(&project, SR);
    let reference = render_offline(&ep, SR, SR as usize * 2, 333);
    for block in [1, 64, 4096] {
        let audio = render_offline(&ep, SR, SR as usize * 2, block);
        assert_eq!(audio, reference, "block size {block} changed the audio");
    }
}

#[test]
fn compile_skips_bad_refs_without_panic() {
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
                    pads: vec![
                        Pad {
                            id: "pd1".to_string(),
                            key: 36,
                            sample: "kit:kick".to_string(),
                            ..Pad::default()
                        },
                        Pad {
                            id: "pd2".to_string(),
                            key: 37,
                            sample: "kit:does_not_exist".to_string(),
                            ..Pad::default()
                        },
                        Pad {
                            id: "pd3".to_string(),
                            key: 38,
                            sample: "audio:not-a-kit-ref".to_string(),
                            ..Pad::default()
                        },
                    ],
                },
            },
        },
        clips: Vec::new(),
        strip: Strip::default(),
        automation: vec![],
        mute: false,
        solo: false,
    });
    project.patterns.insert(
        "p1".to_string(),
        Pattern {
            id: "p1".to_string(),
            name: "P1".to_string(),
            length_ticks: BAR_TICKS,
            swing: 0.0,
            row_lengths: Default::default(),
            origin: PatternOrigin::Manual,
            performance: Default::default(),
            notes: vec![
                Note {
                    id: "n1".to_string(),
                    key: 36,
                    start: 0,
                    len: 240,
                    vel: 0.8,
                    detune: 0.0,
                },
                // Pad exists but its kit name is unknown → skipped.
                Note {
                    id: "n2".to_string(),
                    key: 37,
                    start: 960,
                    len: 240,
                    vel: 0.8,
                    detune: 0.0,
                },
                // Pad exists but references non-kit audio → skipped.
                Note {
                    id: "n3".to_string(),
                    key: 38,
                    start: 1920,
                    len: 240,
                    vel: 0.8,
                    detune: 0.0,
                },
                // No pad on this key at all → skipped.
                Note {
                    id: "n4".to_string(),
                    key: 50,
                    start: 2880,
                    len: 240,
                    vel: 0.8,
                    detune: 0.0,
                },
            ],
        },
    );
    project.slots.insert(
        "s1".to_string(),
        Slot {
            id: "s1".to_string(),
            track: "t1".to_string(),
            variants: vec!["p1".to_string()],
            active: 0,
            keeper: None,
        },
    );
    // `active` out of range for its variants.
    project.slots.insert(
        "s2".to_string(),
        Slot {
            id: "s2".to_string(),
            track: "t1".to_string(),
            variants: vec!["p1".to_string()],
            active: 7,
            keeper: None,
        },
    );
    // Points at a pattern that does not exist.
    project.slots.insert(
        "s3".to_string(),
        Slot {
            id: "s3".to_string(),
            track: "t1".to_string(),
            variants: vec!["ghost".to_string()],
            active: 0,
            keeper: None,
        },
    );
    project.tracks[0].clips = vec![
        // The only clip that may sound: one kick at tick 0.
        Clip::PatternClip {
            id: "c1".to_string(),
            slot: "s1".to_string(),
            start: 0,
            len: BAR_TICKS,
            offset: 0,
            muted: false,
        },
        Clip::PatternClip {
            id: "c2".to_string(),
            slot: "s2".to_string(),
            start: 0,
            len: BAR_TICKS,
            offset: 0,
            muted: false,
        },
        // Clip pointing at a missing slot.
        Clip::PatternClip {
            id: "c3".to_string(),
            slot: "ghost".to_string(),
            start: 0,
            len: BAR_TICKS,
            offset: 0,
            muted: false,
        },
        Clip::PatternClip {
            id: "c4".to_string(),
            slot: "s3".to_string(),
            start: 0,
            len: BAR_TICKS,
            offset: 0,
            muted: false,
        },
        // Valid but muted — must not sound a second kick at 0.5 s.
        Clip::PatternClip {
            id: "c5".to_string(),
            slot: "s1".to_string(),
            start: BAR_TICKS,
            len: BAR_TICKS,
            offset: 0,
            muted: true,
        },
    ];

    let ep = compile(&project, SR);
    assert_eq!(ep.events.len(), 1, "only the valid hit survives: {ep:?}");
    // 0.96 s covers the whole kick tail; a second clip would show at 0.5 s.
    let audio = render_offline(&ep, SR, 46_000, 333);
    assert_onsets(&detect_onsets(&mono(&audio)), &[0]);
}

#[test]
fn stopped_engine_outputs_silence() {
    let project = kick_project(None);
    let ep = compile(&project, SR);
    let mut engine = Engine::new(SR);
    engine.set_project(Arc::new(ep));

    let mut buf = vec![0.0f32; 1024];
    engine.process(&mut buf);
    assert!(
        buf.iter().all(|&s| s == 0.0),
        "stopped engine must be silent"
    );

    engine.play();
    engine.process(&mut buf);
    assert!(buf.iter().any(|&s| s != 0.0), "playing engine must sound");

    engine.stop();
    let mut buf = vec![1.0f32; 1024];
    engine.process(&mut buf);
    assert!(
        buf.iter().all(|&s| s == 0.0),
        "stop must silence ringing voices"
    );
}

#[test]
fn pattern_repeats_inside_longer_clip() {
    // One-bar pattern in a two-bar clip → the pattern loops once: 8 kicks.
    let project = kick_project(Some(BAR_TICKS * 2));
    let ep = compile(&project, SR);
    assert_eq!(ep.events.len(), 8, "events: {:?}", ep.events);
    let audio = render_offline(&ep, SR, SR as usize * 4, 333);
    let onsets = detect_onsets(&mono(&audio));
    assert_onsets(
        &onsets,
        &[0, 24_000, 48_000, 72_000, 96_000, 120_000, 144_000, 168_000],
    );
}

/// Peak |x| over `x[start .. start + len]` (clamped to the buffer).
fn peak_in(x: &[f32], start: usize, len: usize) -> f32 {
    x[start..(start + len).min(x.len())]
        .iter()
        .fold(0.0f32, |a, b| a.max(b.abs()))
}

/// `(peak |x|, rising zero-crossings)` over the first 10 ms after
/// `onset` — identifies WHICH metronome click sounded: the accent
/// (2.4 kHz, gain 1.0) is ~2x louder and ~2x higher-pitched than the
/// normal click (1.2 kHz, gain 0.5).
fn click_signature(x: &[f32], onset: usize) -> (f32, usize) {
    let end = (onset + 480).min(x.len());
    let mut peak = 0.0f32;
    let mut crossings = 0usize;
    let mut prev = x[onset];
    for &v in &x[onset..end] {
        peak = peak.max(v.abs());
        if prev <= 0.0 && v > 0.0 {
            crossings += 1;
        }
        prev = v;
    }
    (peak, crossings)
}

#[test]
fn loop_wraps_sample_accurately() {
    // One-bar loop over a one-bar kick clip → the four kicks repeat
    // every 96 000 frames. Block 333 does not divide 96 000, so the
    // wrap lands mid-block every time.
    let project = kick_project_looped(None, 0, BAR_TICKS);
    let ep = compile(&project, SR);
    let audio = render_offline(&ep, SR, SR as usize * 4, 333);
    let onsets = detect_onsets(&mono(&audio));
    assert_onsets(
        &onsets,
        &[0, 24_000, 48_000, 72_000, 96_000, 120_000, 144_000, 168_000],
    );
}

#[test]
fn loop_wrap_mid_block_independent_of_block_size() {
    let project = kick_project_looped(None, 0, BAR_TICKS);
    let ep = compile(&project, SR);
    let reference = render_offline(&ep, SR, SR as usize * 4, 333);
    for block in [1, 4096] {
        let audio = render_offline(&ep, SR, SR as usize * 4, block);
        assert_eq!(audio, reference, "block size {block} changed the audio");
    }
}

#[test]
fn loop_not_at_tick_0_wraps_to_loop_start_onsets() {
    // Loop covers bar 2 only; the transport starts at the loop start.
    // Bar 2's offbeat hits (12 000 + n*24 000 inside the bar) must
    // repeat every 96 000 frames — and bar 1's on-beat hits must never
    // sound: a wrap to tick 0 (or no wrap) both break this grid.
    let mut core = Core::new();
    build_two_bars(&mut core);
    core.dispatch(
        Command::SetLoop {
            start: Some(BAR_TICKS),
            end: Some(BAR_TICKS * 2),
            clear: None,
        },
        user(),
    )
    .expect("set_loop");
    let ep = compile(&core.project(), SR);

    // `render_offline` always starts at tick 0; drive the engine
    // directly to start at the loop start instead.
    let mut engine = Engine::new(SR);
    engine.set_project(Arc::new(ep));
    engine.set_playhead(BAR_TICKS);
    engine.play();
    let frames = SR as usize * 4; // two loop lengths
    let mut audio = vec![0.0f32; frames * 2];
    let mut done = 0;
    while done < frames {
        let n = (frames - done).min(333);
        engine.process(&mut audio[done * 2..(done + n) * 2]);
        done += n;
    }

    let onsets = detect_onsets(&mono(&audio));
    assert_onsets(
        &onsets,
        &[
            12_000, 36_000, 60_000, 84_000, 108_000, 132_000, 156_000, 180_000,
        ],
    );
}

#[test]
fn metronome_clicks_on_the_beats() {
    // Empty project (no tracks): only the metronome may sound.
    let mut core = Core::new();
    core.dispatch(Command::SetTempo { bpm: 120.0 }, user())
        .expect("set_tempo");
    core.dispatch(Command::SetMetronome { enabled: true }, user())
        .expect("set_metronome");
    let ep = compile(&core.project(), SR);
    let audio = render_offline(&ep, SR, SR as usize * 2, 333);
    let mono_audio = mono(&audio);
    let onsets = detect_onsets(&mono_audio);
    assert_onsets(&onsets, &[0, 24_000, 48_000, 72_000]);
    // The downbeat (tick 0) plays the accent: clearly louder.
    let accent = peak_in(&mono_audio, 0, 1_500);
    for &onset in &onsets[1..] {
        let peak = peak_in(&mono_audio, onset, 1_500);
        assert!(
            accent > peak * 1.2,
            "downbeat peak {accent} should top beat peak {peak}"
        );
    }
}

#[test]
fn metronome_off_is_silent() {
    let mut core = Core::new();
    core.dispatch(Command::SetTempo { bpm: 120.0 }, user())
        .expect("set_tempo");
    // Metronome defaults to off.
    let ep = compile(&core.project(), SR);
    let audio = render_offline(&ep, SR, SR as usize * 2, 333);
    assert!(
        audio.iter().all(|&s| s == 0.0),
        "disabled metronome must be silent"
    );
}

#[test]
fn metronome_clicks_after_loop_wrap() {
    // Two-beat loop: beat 2 is the (exclusive) loop end, so the wrap
    // itself must re-click the loop-start beat at frame 48 000 — and
    // tick 0 is a downbeat, so that click must be the ACCENT. The
    // onset check alone would pass without a wrap (48 000 is beat 3
    // either way); the click signature is what proves it.
    let mut core = Core::new();
    core.dispatch(Command::SetTempo { bpm: 120.0 }, user())
        .expect("set_tempo");
    core.dispatch(Command::SetMetronome { enabled: true }, user())
        .expect("set_metronome");
    core.dispatch(
        Command::SetLoop {
            start: Some(0),
            end: Some(2 * u64::from(PPQ)),
            clear: None,
        },
        user(),
    )
    .expect("set_loop");
    let ep = compile(&core.project(), SR);
    let audio = render_offline(&ep, SR, SR as usize * 2, 333);
    let mono_audio = mono(&audio);
    let onsets = detect_onsets(&mono_audio);
    assert_onsets(&onsets, &[0, 24_000, 48_000, 72_000]);

    // Downbeats on ticks 0 → accents at 0 and (after the wrap) 48 000;
    // the beats in between (tick 960 each time) stay normal.
    let accent = click_signature(&mono_audio, 0);
    let wrapped = click_signature(&mono_audio, 48_000);
    assert!(
        (wrapped.0 - accent.0).abs() <= 0.01,
        "wrapped click peak {} should match the accent's {}",
        wrapped.0,
        accent.0
    );
    assert_eq!(
        wrapped.1, accent.1,
        "wrapped click should be the accent's pitch"
    );
    for &onset in &[24_000usize, 72_000] {
        let normal = click_signature(&mono_audio, onset);
        assert!(
            wrapped.0 > normal.0 * 1.5,
            "wrapped click peak {} should clearly top the normal {}",
            wrapped.0,
            normal.0
        );
        assert!(
            normal.1 <= accent.1 / 2,
            "normal click crossings {} vs accent {}",
            normal.1,
            accent.1
        );
    }
}

/// Companion to `metronome_clicks_after_loop_wrap`: without a loop,
/// frame 48 000 is tick 1 920 — a mid-bar beat — so it must sound the
/// NORMAL click. If the looped render's 48 000 click matched this
/// one, the wrap never happened.
#[test]
fn metronome_without_loop_plays_normal_click_on_beat_3() {
    let mut core = Core::new();
    core.dispatch(Command::SetTempo { bpm: 120.0 }, user())
        .expect("set_tempo");
    core.dispatch(Command::SetMetronome { enabled: true }, user())
        .expect("set_metronome");
    let ep = compile(&core.project(), SR);
    let audio = render_offline(&ep, SR, SR as usize * 2, 333);
    let mono_audio = mono(&audio);
    let onsets = detect_onsets(&mono_audio);
    assert_onsets(&onsets, &[0, 24_000, 48_000, 72_000]);

    let accent = click_signature(&mono_audio, 0);
    let normal = click_signature(&mono_audio, 24_000);
    let beat3 = click_signature(&mono_audio, 48_000);
    assert!(
        (beat3.0 - normal.0).abs() <= 0.01,
        "beat-3 peak {} should match the normal click's {}",
        beat3.0,
        normal.0
    );
    assert_eq!(
        beat3.1, normal.1,
        "beat-3 click should be the normal click's pitch"
    );
    assert!(
        accent.0 > beat3.0 * 1.5,
        "beat-3 peak {} must stay well under the accent {}",
        beat3.0,
        accent.0
    );
}

/// Drive `AudioRenderer::render` in stereo for `frames` output frames
/// in 333-frame blocks — the live-output path (`channel` + control
/// sends), same block size `render_offline` uses so outputs compare
/// sample-for-sample. `between_blocks` runs before each block: that is
/// where control sends (project swaps) go, like a real host.
fn render_live(
    renderer: &mut AudioRenderer,
    frames: usize,
    mut between_blocks: impl FnMut(usize),
) -> Vec<f32> {
    let mut out = vec![0.0f32; frames * 2];
    let mut done = 0;
    while done < frames {
        between_blocks(done);
        let n = (frames - done).min(333);
        renderer.render(&mut out[done * 2..(done + n) * 2], 2);
        done += n;
    }
    out
}

/// C-37 fix: a mid-flight project swap must not cut ringing voices or
/// shift the playhead — the output stays sample-identical to an
/// uninterrupted render.
#[test]
fn swap_same_project_while_playing_is_seamless() {
    let project = kick_project(None);
    let reference = render_offline(&compile(&project, SR), SR, SR as usize, 333);

    let (handle, mut renderer) = channel(SR);
    handle
        .set_project(Arc::new(compile(&project, SR)))
        .expect("set_project");
    handle.play().expect("play");
    // Swap right after the block covering frame ~24010: at drain time
    // the playhead is 24 309, inside the second kick's tail.
    let swap = Arc::new(compile(&project, SR));
    let mut swapped = false;
    let out = render_live(&mut renderer, SR as usize, |done| {
        if done == 24_309 && !swapped {
            handle.set_project(Arc::clone(&swap)).expect("swap");
            swapped = true;
        }
    });
    assert_eq!(out, reference, "a same-project swap must be seamless");
}

/// C-37 fix: hammering swaps every block must not double-trigger or
/// skip an event — the four kicks still land exactly on the beats.
#[test]
fn swap_never_double_triggers_or_skips() {
    let project = kick_project(None);
    let (handle, mut renderer) = channel(SR);
    handle
        .set_project(Arc::new(compile(&project, SR)))
        .expect("set_project");
    handle.play().expect("play");
    let swap = Arc::new(compile(&project, SR));
    let out = render_live(&mut renderer, SR as usize * 2, |_| {
        handle.set_project(Arc::clone(&swap)).expect("swap");
    });
    let onsets = detect_onsets(&mono(&out));
    assert_onsets(&onsets, &[0, 24_000, 48_000, 72_000]);
}

/// C-37 fix: a tempo-change swap keeps the exact musical position via
/// the fractional tick — no doubled onset, and the remaining hits land
/// at the new tempo's beat frames.
#[test]
fn tempo_change_swap_keeps_position() {
    let (handle, mut renderer) = channel(SR);
    handle
        .set_project(Arc::new(compile(&kick_project_tempo(120.0, 37), SR)))
        .expect("set_project");
    handle.play().expect("play");
    let fast = Arc::new(compile(&kick_project_tempo(240.0, 37), SR));
    let mut swapped = false;
    let out = render_live(&mut renderer, SR as usize * 2, |done| {
        if done == 24_309 && !swapped {
            handle.set_project(Arc::clone(&fast)).expect("swap");
            swapped = true;
        }
    });
    let onsets = detect_onsets(&mono(&out));
    // Playhead at swap: frame 24 309 = tick 972.36 (spt 25) → frame
    // ~12 155 at spt 12.5. Hits at ticks 1 920 / 2 880 (frames 24 000 /
    // 36 000 under the new tempo) land at output 24 309 + (24 000 −
    // 12 155) = 36 154 and + 23 845 = 48 154. Tick 960's hit at frame
    // 12 000 precedes the new playhead: played already, not repeated.
    // Rim hits: 250 ms spacing would sit inside a kick tail and defeat
    // the onset detector.
    assert_onsets(&onsets, &[0, 24_000, 36_154, 48_154]);
}
