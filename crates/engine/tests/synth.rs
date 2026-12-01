//! C-84 / M4-3: notes on a Synth track (`Instrument::Synth`) sound
//! through the polyphonic synth voice in the engine — live and in
//! `render_offline` (docs/milestones.md:88: "synth A4 → 440 Hz ±1").

use rdaw_core::{
    AutomationLane, AutomationPoint, AutomationTarget, Command, Core, Instrument, NewNote, Origin,
    Project, TrackKind, BAR_TICKS,
};
use rdaw_engine::{compile, render_offline};

const SR: u32 = 48_000;

fn user() -> Origin {
    Origin::User("test-user".to_string())
}

/// One `preset` track with `param_overrides` applied onto the
/// materialized params map (`set_instrument_param` doesn't exist yet —
/// the materialized `Project` is edited directly), one pattern holding
/// `notes` as `(key, start, len)`, one clip of `clip_len` ticks at
/// 120 BPM.
fn synth_project(
    preset: &str,
    param_overrides: &[(&str, f64)],
    notes: &[(u8, u64, u64)],
    clip_len: u64,
) -> Project {
    let mut core = Core::new();
    core.dispatch(Command::SetTempo { bpm: 120.0 }, user())
        .expect("set_tempo");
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
        .expect("add_track");
    let track = r.value["track_id"].as_str().expect("track_id").to_string();

    // Pattern length = clip length → each listed note plays exactly once.
    let r = core
        .dispatch(
            Command::CreatePattern {
                track: track.clone(),
                name: None,
                length_ticks: Some(clip_len),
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
            notes: notes
                .iter()
                .map(|&(key, start, len)| NewNote {
                    key: u64::from(key),
                    start,
                    len,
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
            len: Some(clip_len),
        },
        user(),
    )
    .expect("add_pattern_clip");

    let mut project = core.project();
    for track in &mut project.tracks {
        let TrackKind::Instrument { instrument } = &mut track.kind else {
            continue;
        };
        let Instrument::Synth { params } = instrument else {
            continue;
        };
        for &(id, v) in param_overrides {
            params.insert(id.to_string(), v);
        }
    }
    project
}

/// A plain sine through a wide-open filter: the cleanest possible pitch
/// source for the ±1 Hz measurement.
fn sine_project(notes: &[(u8, u64, u64)], clip_len: u64) -> Project {
    synth_project(
        "synth_basic",
        &[
            // The C-296 staging drops the preset 15 dB; these tests
            // measure the patch itself, so run it at unity.
            ("gain_db", 0.0),
            ("wave", 0.0),
            ("cutoff_hz", 20_000.0),
            ("resonance", 0.0),
            ("filter_env_oct", 0.0),
            ("pitch_env_semis", 0.0),
            ("drive", 0.0),
        ],
        notes,
        clip_len,
    )
}

/// Left channel of an interleaved stereo buffer.
fn mono(stereo: &[f32]) -> Vec<f32> {
    stereo.chunks_exact(2).map(|frame| frame[0]).collect()
}

/// Fundamental frequency from interpolated upward zero crossings.
fn freq_from_zero_crossings(x: &[f32], sr: u32) -> f64 {
    let mut crossings: Vec<f64> = Vec::new();
    for i in 1..x.len() {
        if x[i - 1] < 0.0 && x[i] >= 0.0 {
            let t = -f64::from(x[i - 1]) / (f64::from(x[i]) - f64::from(x[i - 1]));
            crossings.push(i as f64 - 1.0 + t);
        }
    }
    assert!(crossings.len() > 2, "not enough zero crossings");
    let mean =
        crossings.windows(2).map(|w| w[1] - w[0]).sum::<f64>() / (crossings.len() - 1) as f64;
    f64::from(sr) / mean
}

/// Fundamental frequency from the autocorrelation peak in
/// `min_hz`..=`max_hz`, with parabolic interpolation around the peak
/// lag for sub-sample resolution.
fn freq_from_autocorr(x: &[f32], sr: u32, min_hz: f64, max_hz: f64) -> f64 {
    let lo = (f64::from(sr) / max_hz).floor() as usize;
    let hi = ((f64::from(sr) / min_hz).ceil() as usize).min(x.len() / 2);
    let mut r = vec![0.0f64; hi + 2];
    for (lag, slot) in r.iter_mut().enumerate().take(hi + 1).skip(lo) {
        let mut s = 0.0;
        for i in 0..x.len() - lag {
            s += f64::from(x[i]) * f64::from(x[i + lag]);
        }
        *slot = s;
    }
    let best = (lo..=hi).max_by(|&a, &b| r[a].total_cmp(&r[b])).unwrap();
    // Parabolic interpolation around the peak lag.
    let delta = 0.5 * (r[best - 1] - r[best + 1]) / (r[best - 1] - 2.0 * r[best] + r[best + 1]);
    f64::from(sr) / (best as f64 + delta)
}

/// Normalized DFT magnitude at `freq` Hz (Goertzel-style direct
/// evaluation — O(N) is plenty for test windows).
fn magnitude_at(x: &[f32], sr: u32, freq: f64) -> f64 {
    let w = 2.0 * std::f64::consts::PI * freq / f64::from(sr);
    let (mut re, mut im) = (0.0f64, 0.0f64);
    for (i, &s) in x.iter().enumerate() {
        let ph = w * i as f64;
        re += f64::from(s) * ph.cos();
        im -= f64::from(s) * ph.sin();
    }
    2.0 * (re * re + im * im).sqrt() / x.len() as f64
}

/// Peak |x| over `x[start..]`.
fn peak_from(x: &[f32], start: usize) -> f32 {
    x[start.min(x.len())..]
        .iter()
        .fold(0.0f32, |a, b| a.max(b.abs()))
}

/// M4 done-when: a sine A4 renders at 440 Hz ±1.
#[test]
fn synth_a4_is_440_hz() {
    let project = sine_project(&[(69, 0, BAR_TICKS * 2)], BAR_TICKS * 2);
    let ep = compile(&project, SR);
    assert_eq!(ep.synth_events.len(), 1);
    assert_eq!(ep.synth_patches.len(), 1);
    // 4 s at 120 BPM covers the whole two-bar note.
    let audio = render_offline(&ep, SR, SR as usize * 4, 333);
    let x = mono(&audio);
    // Steady window: the second second — attack and decay are long over,
    // the note sustains at 0.8.
    let f = freq_from_zero_crossings(&x[SR as usize..SR as usize * 2], SR);
    assert!((f - 440.0).abs() <= 1.0, "measured {f} Hz, want 440 ±1");
}

/// The `synth_basic` preset (saw through the env-modulated filter)
/// keeps its pitch: 440 Hz ±1 by autocorrelation.
#[test]
fn synth_basic_saw_a4_is_440_hz() {
    let project = synth_project("synth_basic", &[], &[(69, 0, BAR_TICKS * 2)], BAR_TICKS * 2);
    let ep = compile(&project, SR);
    let audio = render_offline(&ep, SR, SR as usize * 4, 333);
    let x = mono(&audio);
    let f = freq_from_autocorr(&x[SR as usize..SR as usize * 2], SR, 100.0, 1_200.0);
    assert!((f - 440.0).abs() <= 1.0, "measured {f} Hz, want 440 ±1");
}

/// After `off_frame` plus the amp release time the voice frees and the
/// output is silence (< −80 dBFS → amplitude < 1e-4).
#[test]
fn synth_note_off_releases_to_silence() {
    // One-beat note (960 ticks = 0.5 s → off_frame 24 000); default
    // release 200 ms = 9 600 frames. 20 ms of margin past that.
    let project = sine_project(&[(69, 0, 960)], BAR_TICKS);
    let ep = compile(&project, SR);
    let audio = render_offline(&ep, SR, SR as usize * 2, 333);
    let x = mono(&audio);
    let tail = peak_from(&x, 24_000 + 9_600 + 960);
    assert!(tail < 1e-4, "tail peak {tail} should be < 1e-4 (−80 dBFS)");
    // …and the note itself did sound.
    assert!(
        x[..24_000].iter().any(|&s| s.abs() > 0.5),
        "the note never sounded"
    );
}

/// Two simultaneous notes are both present in the mix: A4 (440 Hz) and
/// E5 (659.26 Hz) each show strong spectral energy.
#[test]
fn synth_polyphony_two_notes() {
    let project = sine_project(&[(69, 0, BAR_TICKS), (76, 0, BAR_TICKS)], BAR_TICKS);
    let ep = compile(&project, SR);
    assert_eq!(ep.synth_events.len(), 2);
    let audio = render_offline(&ep, SR, SR as usize * 2, 333);
    let x = mono(&audio);
    let window = &x[SR as usize / 2..SR as usize]; // steady sustain
    let a4 = magnitude_at(window, SR, 440.0);
    let e5 = magnitude_at(window, SR, 659.255);
    let mid = magnitude_at(window, SR, 550.0);
    assert!(a4 > 0.15, "A4 magnitude {a4} too small");
    assert!(e5 > 0.15, "E5 magnitude {e5} too small");
    assert!(a4 > 4.0 * mid, "A4 {a4} vs mid-band {mid}");
    assert!(e5 > 4.0 * mid, "E5 {e5} vs mid-band {mid}");
}

/// Offline render is deterministic: two renders are bit-identical.
#[test]
fn synth_render_is_deterministic() {
    let project = synth_project(
        "synth_basic",
        &[],
        &[(69, 0, BAR_TICKS), (76, 240, BAR_TICKS)],
        BAR_TICKS,
    );
    let ep = compile(&project, SR);
    let a = render_offline(&ep, SR, SR as usize * 2, 333);
    let b = render_offline(&ep, SR, SR as usize * 2, 333);
    assert_eq!(a, b, "two offline renders must be bit-identical");
}

// ---- C-85: mono legato + glide (the 808 preset) ----

/// Instantaneous pitch track: one estimate per upward-zero-crossing
/// period — (time in seconds at the interval's midpoint, Hz). Per
/// period so it can follow an 80 ms glide at 55 Hz, where a fixed 20 ms
/// measurement window is barely one period (autocorr can't see in).
fn freq_track(x: &[f32], sr: u32) -> Vec<(f64, f64)> {
    let mut crossings: Vec<f64> = Vec::new();
    for i in 1..x.len() {
        if x[i - 1] < 0.0 && x[i] >= 0.0 {
            let t = -f64::from(x[i - 1]) / (f64::from(x[i]) - f64::from(x[i - 1]));
            crossings.push(i as f64 - 1.0 + t);
        }
    }
    crossings
        .windows(2)
        .map(|w| {
            (
                (w[0] + w[1]) * 0.5 / f64::from(sr),
                f64::from(sr) / (w[1] - w[0]),
            )
        })
        .collect()
}

/// RMS of `x` in dBFS (silence floored at −120 dB).
fn rms_db(x: &[f32]) -> f64 {
    let mean = x.iter().map(|&s| f64::from(s) * f64::from(s)).sum::<f64>() / x.len().max(1) as f64;
    10.0 * mean.max(1e-12).log10()
}

/// The overlapping-note render the C-85 assertions share — the real
/// `808` preset via `add_track`'s preset table (sine, mono, 80 ms
/// glide, +12-semi/40 ms pitch env): A1 (key 33, 55 Hz) held
/// 0–1.0 s, A2 (key 45, 110 Hz) in at 0.5 s and held to 1.5 s. At
/// 120 BPM/48 kHz a second is 1920 ticks.
fn bass808_overlap() -> Vec<f32> {
    let project = synth_project("808", &[], &[(33, 0, 1920), (45, 960, 1920)], BAR_TICKS);
    let ep = compile(&project, SR);
    assert_eq!(ep.synth_events.len(), 2);
    mono(&render_offline(&ep, SR, SR as usize * 2, 333))
}

/// M4 done-when: the overlapping A2 glides up from A1 — 55 Hz before
/// the handoff, a monotone slide through the middle, 110 Hz after.
#[test]
fn bass_808_glides_on_overlap() {
    let x = bass808_overlap();
    let track = freq_track(&x, SR);
    let pitches = |lo: f64, hi: f64| -> Vec<f64> {
        track
            .iter()
            .filter(|(t, _)| (lo..hi).contains(t))
            .map(|&(_, f)| f)
            .collect()
    };

    // Settled A1 before the overlap (the 40 ms pitch env is long over).
    for f in pitches(0.15, 0.48) {
        assert!(
            (f - 55.0).abs() <= 1.1,
            "pre-onset pitch {f} Hz, want 55 ±2%"
        );
    }

    // Inside the 80 ms glide the slide passes through the middle:
    // several estimates strictly between 60 and 100 Hz, all
    // non-decreasing — a continuous slide, not a jump.
    let glide = pitches(0.50, 0.585);
    assert!(
        glide.len() >= 3,
        "only {} pitch estimates inside the glide",
        glide.len()
    );
    let mid = glide.iter().filter(|&&f| f > 60.0 && f < 100.0).count();
    assert!(
        mid >= 2,
        "only {mid} mid-glide estimates in 60–100 Hz: {glide:?}"
    );
    for w in glide.windows(2) {
        assert!(w[1] >= w[0] - 0.01, "glide pitch fell {} → {}", w[0], w[1]);
    }

    // After the glide plus margin the pitch sits on A2.
    let post = pitches(0.62, 1.45);
    assert!(!post.is_empty(), "no pitch estimates after the glide");
    for f in post {
        assert!(
            (f - 110.0).abs() <= 2.2,
            "post-glide pitch {f} Hz, want 110 ±2%"
        );
    }
}

/// The handoff is a handoff: no re-attack, no pitch-env re-fire.
#[test]
fn bass_808_overlap_has_no_retrigger_onset() {
    let x = bass808_overlap();
    // Envelope RMS: the window must span a full 55 Hz period (~18 ms)
    // to measure loudness rather than waveform phase — 20 ms windows
    // on a 5 ms hop across the handoff.
    let win = (SR as f64 * 0.020) as usize;
    let hop = (SR as f64 * 0.005) as usize;
    let (a, b) = ((SR as f64 * 0.45) as usize, (SR as f64 * 0.65) as usize);
    let mut prev: Option<f64> = None;
    let mut s = a;
    while s + win <= b {
        let db = rms_db(&x[s..s + win]);
        if let Some(p) = prev {
            assert!(
                db - p <= 1.5,
                "envelope rose {:.2} dB in 5 ms at {:.3} s — a retrigger onset",
                db - p,
                s as f64 / f64::from(SR)
            );
        }
        prev = Some(db);
        s += hop;
    }
    // No +12-semitone pitch-env spike after the handoff.
    for &(t, f) in &freq_track(&x, SR) {
        if t > 0.5 {
            assert!(
                f <= 115.0,
                "pitch spiked to {f} Hz at {t:.3} s — the pitch env re-fired"
            );
        }
    }
}

/// Notes that don't overlap still retrigger the one voice: A1 ends at
/// 0.4 s, A2 starts at 0.6 s → fresh attack and a fresh pitch-env
/// sweep (which a legato handoff could never produce).
#[test]
fn bass_808_non_overlapping_retriggers() {
    let project = synth_project("808", &[], &[(33, 0, 768), (45, 1152, 768)], BAR_TICKS);
    let ep = compile(&project, SR);
    let x = mono(&render_offline(&ep, SR, SR as usize * 3 / 2, 333));

    // Fresh onset: the gap (release ended ~0.55 s) is silent, then the
    // second note comes up loud.
    let gap = rms_db(&x[(SR as f64 * 0.56) as usize..(SR as f64 * 0.59) as usize]);
    let onset = rms_db(&x[(SR as f64 * 0.62) as usize..(SR as f64 * 0.65) as usize]);
    assert!(
        onset - gap > 20.0,
        "onset rise {:.1} dB — expected a fresh attack",
        onset - gap
    );

    // The pitch env re-fires: +12 semis sweeps the onset briefly above
    // the 110 Hz target, then settles on A2.
    let track = freq_track(&x, SR);
    let spike = track
        .iter()
        .filter(|(t, _)| (0.60..0.66).contains(t))
        .map(|&(_, f)| f)
        .fold(0.0f64, f64::max);
    assert!(
        spike > 115.0,
        "no pitch-env spike after retrigger (max {spike} Hz)"
    );
    for &(t, f) in &track {
        if (0.80..0.95).contains(&t) {
            assert!(
                (f - 110.0).abs() <= 2.2,
                "settled pitch {f} Hz, want 110 ±2%"
            );
        }
    }
}

/// A poly patch (`mono` = 0) keeps both notes of an overlap — the
/// legato routing must not leak into poly tracks.
#[test]
fn poly_synth_overlap_still_two_voices() {
    let project = sine_project(&[(69, 0, 1920), (76, 960, 1920)], BAR_TICKS);
    let ep = compile(&project, SR);
    let x = mono(&render_offline(&ep, SR, SR as usize * 2, 333));
    let overlap = &x[(SR as f64 * 0.7) as usize..(SR as f64 * 0.9) as usize];
    let a4 = magnitude_at(overlap, SR, 440.0);
    let e5 = magnitude_at(overlap, SR, 659.255);
    assert!(a4 > 0.15, "overlap lost the held note: A4 {a4}");
    assert!(e5 > 0.15, "overlap lost the new note: E5 {e5}");
}

/// Index of the Osmium synth track in a `synth_project` project — the
/// default project already owns tracks, so it is not necessarily 0.
fn osmium_track_index(project: &Project) -> usize {
    project
        .tracks
        .iter()
        .position(|t| {
            matches!(
                &t.kind,
                TrackKind::Instrument {
                    instrument: Instrument::Synth { params }
                } if params.get("synth_model") == Some(&1.0)
            )
        })
        .expect("osmium synth track")
}

/// DVN-1 Osmium in its cleanest single-sine configuration keeps the
/// same tuning contract as the basic synth: A4 is 440 Hz ±1. This
/// specifically exercises the shared key/glide pitch path feeding the
/// multi-oscillator voice.
#[test]
fn osmium_sine_a4_is_440_hz() {
    let project = synth_project(
        "osmium",
        &[
            ("gain_db", 0.0),
            ("wave", 0.0),
            ("cutoff_hz", 20_000.0),
            ("resonance", 0.0),
            ("filter_env_oct", 0.0),
            ("pitch_env_semis", 0.0),
            ("drive", 0.0),
            ("os_osc1_level", 1.0),
            ("os_osc2_level", 0.0),
            ("os_sub_level", 0.0),
            ("os_noise_level", 0.0),
            ("os_mod1_amt", 0.0),
            ("os_mod2_amt", 0.0),
            ("os_mod3_amt", 0.0),
            ("os_spread", 0.0),
        ],
        &[(69, 0, BAR_TICKS * 2)],
        BAR_TICKS * 2,
    );
    let ep = compile(&project, SR);
    assert_eq!(ep.synth_patches[0].model, 1);
    let audio = render_offline(&ep, SR, SR as usize * 4, 333);
    let x = mono(&audio);
    let f = freq_from_zero_crossings(&x[SR as usize..SR as usize * 2], SR);
    assert!((f - 440.0).abs() <= 1.0, "measured {f} Hz, want 440 ±1");
}

/// Osmium voices obey the same gate/release contract as the basic
/// engine even though the ladder, noise and modulation state is richer.
#[test]
fn osmium_note_off_releases_to_silence() {
    let project = synth_project(
        "osmium",
        &[
            ("gain_db", 0.0),
            ("amp_release_ms", 200.0),
            ("os_mod1_amt", 0.0),
            ("os_mod2_amt", 0.0),
            ("os_mod3_amt", 0.0),
        ],
        &[(69, 0, 960)],
        BAR_TICKS,
    );
    let ep = compile(&project, SR);
    let audio = render_offline(&ep, SR, SR as usize * 2, 333);
    let x = mono(&audio);
    let tail = peak_from(&x, 24_000 + 9_600 + 960);
    assert!(tail < 1e-4, "tail peak {tail} should be < 1e-4 (−80 dBFS)");
    assert!(
        x[..24_000].iter().any(|&s| s.abs() > 0.1),
        "the Osmium note never sounded"
    );
}

/// The zero-delay-feedback ladder stays finite and bounded through a
/// hostile hot patch: maximum resonance, wide-open cutoff, heavy drive,
/// noise and fast audio-rate modulation. This is the stability case
/// the old one-sample-delay Moog approximations usually fail first.
#[test]
fn osmium_ladder_extremes_stay_finite() {
    let project = synth_project(
        "osmium",
        &[
            ("gain_db", -6.0),
            ("cutoff_hz", 18_000.0),
            ("resonance", 1.0),
            ("filter_env_oct", 4.0),
            ("drive", 1.0),
            ("os_noise_level", 0.5),
            ("os_lfo1_rate_hz", 30.0),
            ("os_mod1_amt", 1.0),
            ("os_mod2_amt", 1.0),
            ("os_mod3_amt", 1.0),
        ],
        &[(69, 0, BAR_TICKS)],
        BAR_TICKS,
    );
    let ep = compile(&project, SR);
    let audio = render_offline(&ep, SR, SR as usize, 333);
    assert!(
        audio.iter().all(|s| s.is_finite()),
        "Osmium rendered a non-finite sample"
    );
    let peak = audio.iter().fold(0.0f32, |a, b| a.max(b.abs()));
    assert!(peak < 8.0, "hot Osmium patch peak {peak} is unreasonable");
}

/// Deterministic per-voice spread is real stereo, not a cosmetic
/// control: one polyphonic Osmium chord places different voices at
/// different pans, so the channels are not sample-identical.
#[test]
fn osmium_poly_spread_is_stereo() {
    let project = synth_project(
        "osmium",
        &[
            ("gain_db", -6.0),
            ("os_spread", 1.0),
            ("os_mod1_amt", 0.0),
            ("os_mod2_amt", 0.0),
            ("os_mod3_amt", 0.0),
        ],
        &[(57, 0, BAR_TICKS), (64, 0, BAR_TICKS), (69, 0, BAR_TICKS)],
        BAR_TICKS,
    );
    let ep = compile(&project, SR);
    let audio = render_offline(&ep, SR, SR as usize, 333);
    let diff = audio
        .chunks_exact(2)
        .fold(0.0f32, |a, frame| a.max((frame[0] - frame[1]).abs()));
    assert!(diff > 1e-3, "stereo spread difference only {diff}");
}

/// Osmium's noise, random LFOs and per-voice drift come from seeded
/// hashes, never OS randomness: the pad (noise + random LFO + spread)
/// renders the exact same samples twice, and with another block size.
#[test]
fn osmium_render_is_deterministic() {
    let project = synth_project(
        "osmium_pad",
        &[("os_lfo1_shape", 4.0), ("os_noise_level", 0.2)],
        &[(57, 0, BAR_TICKS), (64, 0, BAR_TICKS), (69, 0, BAR_TICKS)],
        BAR_TICKS,
    );
    let a = render_offline(&compile(&project, SR), SR, SR as usize, 333);
    let b = render_offline(&compile(&project, SR), SR, SR as usize, 333);
    let c = render_offline(&compile(&project, SR), SR, SR as usize, 512);
    assert!(a.iter().any(|&s| s.abs() > 1e-3), "the pad never sounded");
    assert!(a == b, "two identical renders differ");
    assert!(a == c, "block size changed the samples");
}

/// Osmium-only params compile into instrument-param automation lanes
/// like every other synth control. The lane target must resolve to the
/// patch + field indices, not stay as a string lookup.
#[test]
fn osmium_params_compile_as_automation_targets() {
    let mut project = synth_project(
        "osmium",
        &[("os_mod1_amt", 0.0)],
        &[(69, 0, BAR_TICKS)],
        BAR_TICKS,
    );
    let track_index = osmium_track_index(&project);
    project.tracks[track_index].automation.push(AutomationLane {
        id: "lane-os".to_string(),
        target: AutomationTarget::InstrumentParam {
            param: "os_mod1_amt".to_string(),
        },
        points: vec![AutomationPoint {
            ticks: 0,
            value: 0.2,
        }],
    });
    let ep = compile(&project, SR);
    let lanes = &ep.mixer.buses[track_index].lanes;
    assert_eq!(lanes.len(), 1, "the Osmium lane must resolve at compile");
    assert!(matches!(
        lanes[0].target,
        rdaw_engine::AutoTarget::SynthParam {
            field: rdaw_engine::SynthField::Osmium(_),
            ..
        }
    ));
}

/// A lane reaches voices already on the clock: osc 2 starts at level
/// zero, then the lane opens it over the first bar. This is the
/// sounding-voice half of automation, not just new-note patch reads.
#[test]
fn osmium_automation_moves_a_sounding_voice() {
    let mut project = synth_project(
        "osmium",
        &[
            ("gain_db", 0.0),
            ("wave", 0.0),
            ("cutoff_hz", 20_000.0),
            ("resonance", 0.0),
            ("filter_env_oct", 0.0),
            ("drive", 0.0),
            ("os_osc1_level", 0.0),
            ("os_osc2_wave", 0.0),
            ("os_osc2_level", 0.0),
            ("os_sub_level", 0.0),
            ("os_noise_level", 0.0),
            ("os_mod1_amt", 0.0),
            ("os_mod2_amt", 0.0),
            ("os_mod3_amt", 0.0),
            ("os_spread", 0.0),
        ],
        &[(69, 0, BAR_TICKS * 2)],
        BAR_TICKS * 2,
    );
    let track_index = osmium_track_index(&project);
    project.tracks[track_index].automation.push(AutomationLane {
        id: "lane-os2".to_string(),
        target: AutomationTarget::InstrumentParam {
            param: "os_osc2_level".to_string(),
        },
        points: vec![
            AutomationPoint {
                ticks: 0,
                value: 0.0,
            },
            AutomationPoint {
                ticks: BAR_TICKS,
                value: 1.0,
            },
        ],
    });
    let ep = compile(&project, SR);
    let audio = render_offline(&ep, SR, SR as usize * 4, 333);
    let x = mono(&audio);
    let early = rms_db(&x[SR as usize / 4..SR as usize / 2]);
    let late = rms_db(&x[SR as usize * 3..SR as usize * 7 / 2]);
    assert!(
        late - early > 12.0,
        "automation rise only {late:.1} - {early:.1} dB"
    );
}

/// Osmium presets must sit on zero: the pulse/sub oscillator once
/// carried a large DC offset that `hear` flagged and agents hid with EQ.
/// A narrow pulse through drive (tanh of an uneven wave) is the hard case.
#[test]
fn osmium_presets_have_no_dc_offset() {
    let narrow_driven: &[(&str, f64)] = &[
        ("wave", 2.0),
        ("os_osc1_pw", 0.1),
        ("drive", 1.0),
        ("os_osc2_level", 0.0),
        ("os_sub_level", 0.0),
    ];
    for (preset, extra) in [
        ("osmium", &[][..]),
        ("osmium_bass", &[]),
        ("osmium_pad", &[]),
        ("osmium", narrow_driven),
    ] {
        for key in [36u8, 48, 69] {
            let project = synth_project(preset, extra, &[(key, 0, BAR_TICKS * 2)], BAR_TICKS * 2);
            let ep = compile(&project, SR);
            let x = mono(&render_offline(&ep, SR, SR as usize * 2, 333));
            let w = &x[(SR as usize / 2)..(SR as usize * 3 / 2)];
            let mean = w.iter().map(|&s| f64::from(s)).sum::<f64>() / w.len() as f64;
            assert!(mean.abs() < 0.005, "{preset} key {key}: DC {mean}");
        }
    }
}
