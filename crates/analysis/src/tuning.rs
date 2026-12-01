//! Ground-truth pitch, tuning, and cross-track unison beating analysis.
//!
//! Measures per-note fundamental frequency against the DAW's MIDI ground truth
//! using Hann-windowed zero-padded FFT harmonic search with polyphonic
//! collision masking and log-parabolic sub-cent refinement, skipping initial
//! attack / pitch-envelope transients.
//!
//! Deviations are reported in physical cents alongside human-calibrated JND
//! ratios (Wier, Jesteadt & Green 1977; Vurma & Ross 2006):
//! - Musical track tuning JND: [`TUNING_JND_CENTS`] (10.0 cents).
//! - Sustained cross-track unison/octave beating JND:
//!   [`UNISON_BEATING_JND_CENTS`] (5.0 cents).

use std::f64::consts::PI;

use rustfft::num_complex::Complex;
use rustfft::FftPlanner;

use crate::pitch::pitch_track;
use crate::timing::{ratio_to_d_prime, AudibilityTier};

/// Musical tuning JND in cents vs. 12-TET A4=440 Hz (Vurma & Ross 2006).
/// Below 5 cents (`ratio < 0.5`): imperceptible; 10+ cents: clearly out of tune.
pub const TUNING_JND_CENTS: f64 = 10.0;
/// A note read further than this from its intended pitch is a misdetection.
const MISDETECT_CENTS: f64 = 50.0;

/// Sustained cross-track unison/octave beating JND in cents
/// (Wier, Jesteadt & Green 1977: beating audible from ~3–5 cents).
pub const UNISON_BEATING_JND_CENTS: f64 = 5.0;

/// Minimum note duration (seconds) needed for a reliable steady-state pitch estimate.
const MIN_NOTE_DUR_SEC: f64 = 0.045;
/// Minimum analysis window duration (seconds).
const MIN_WIN_SEC: f64 = 0.030;
/// RMS gate below which a note window is treated as silent (−55 dBFS).
const RMS_GATE_DB: f64 = -55.0;
/// Minimum harmonic peak prominence above local spectral floor (dB) to accept as pitched.
const MIN_TONALITY_DB: f64 = 6.0;
/// Minimum peak prominence (dB) required when widening search beyond ±250 cents.
const WIDE_TONALITY_DB: f64 = 12.0;
/// Maximum number of harmonics combined in coarse search.
const MAX_SEARCH_HARMONICS: usize = 6;
/// Maximum number of low-order harmonics combined in fine sub-cent refinement.
const MAX_REFINE_HARMONICS: usize = 4;
/// Minimum simultaneous overlap (seconds) to flag cross-track unison beating.
const MIN_BEAT_OVERLAP_SEC: f64 = 0.150;
/// Maximum RMS level difference (dB) between two tracks for audible beating.
const MAX_BEAT_LEVEL_DIFF_DB: f64 = 24.0;
/// Frequency range limits for audio-clip fallback refinement (Hz).
const AUDIO_F0_LO_HZ: f64 = 32.0;
const AUDIO_F0_HI_HZ: f64 = 3500.0;

/// Convert a fractional MIDI note number (`69.0 = A4 = 440 Hz`) to Hz.
pub fn midi_to_hz(midi: f64) -> f64 {
    440.0 * ((midi - 69.0) / 12.0).exp2()
}

/// Convert a positive frequency in Hz to fractional MIDI (`69.0 = A4 = 440 Hz`).
pub fn hz_to_midi(hz: f64) -> f64 {
    69.0 + 12.0 * (hz / 440.0).log2()
}

/// Canonical sharp note name with C4 = 60.
pub fn midi_note_name(key: u8) -> String {
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    let pc = (key % 12) as usize;
    let oct = (i32::from(key) / 12) - 1;
    format!("{}{oct}", NAMES[pc])
}

/// Expected pitched note from the DAW's MIDI schedule.
#[derive(Debug, Clone, Copy)]
pub struct ExpectedNote {
    /// Compiled note start time in seconds from the render start.
    pub start_sec: f64,
    /// Compiled note end time in seconds from the render start.
    pub end_sec: f64,
    /// Absolute musical tick of note onset.
    pub tick: u64,
    /// MIDI note number `0..=127`.
    pub key: u8,
    /// Per-note detune in semitones (may include integer semitone step offsets).
    pub detune_semis: f64,
}

/// Measured pitch and tuning deviation for a single note.
#[derive(Debug, Clone, Copy)]
pub struct NoteTuning {
    pub tick: u64,
    pub start_sec: f64,
    pub end_sec: f64,
    /// Nearest 12-TET MIDI key of `key + detune_semis` (handles whole-semitone
    /// step-sequencer pitch offsets without flagging them as detuned).
    pub expected_midi: u8,
    /// Expected 12-TET frequency (Hz) for `expected_midi`.
    pub expected_hz: f64,
    /// Measured steady-state fundamental frequency (Hz).
    pub measured_hz: f64,
    /// Total signed deviation from 12-TET `expected_midi`, in cents.
    pub total_cents: f64,
    /// Fractional MIDI `detune` contribution (`[-50, +50]` cents).
    pub midi_detune_cents: f64,
    /// Instrument/sample/FX tuning deviation from exact `key + detune_semis`, in cents.
    pub instrument_cents: f64,
    /// Steady-body RMS level in dBFS (used for cross-track beating audibility).
    pub rms_db: f64,
}

/// Per-track tuning report calibrated against [`TUNING_JND_CENTS`].
#[derive(Debug, Clone)]
pub struct TuningReport {
    pub notes: Vec<NoteTuning>,
    /// Notes skipped because they were too short, silent, or unpitched/noisy.
    pub unpitched_notes: usize,
    /// Mean signed cents deviation from 12-TET across measured notes.
    pub mean_cents: f64,
    /// Standard deviation of cents across measured notes.
    pub std_cents: f64,
    /// Mean fractional MIDI detune contribution (cents).
    pub mean_midi_detune_cents: f64,
    /// Mean instrument/sample/FX tuning deviation (cents).
    pub mean_instrument_cents: f64,
    /// Worst single-note absolute cents deviation.
    pub max_abs_cents: f64,
    /// Human tuning JND (cents).
    pub jnd_cents: f64,
    /// `rms_cents / jnd_cents`.
    pub audibility_ratio: f64,
    /// Estimated 2AFC d′.
    pub d_prime: f64,
    /// Four-tier perceptual classification.
    pub tier: AudibilityTier,
}

/// Relationship between two beating voices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BeatingRelation {
    Unison,
    Octave,
}

impl BeatingRelation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unison => "unison",
            Self::Octave => "octave",
        }
    }
}

/// Cross-track sustained unison or octave beating clash.
#[derive(Debug, Clone)]
pub struct UnisonBeatingEvent {
    pub tick: u64,
    pub label_a: String,
    pub label_b: String,
    pub relation: BeatingRelation,
    pub delta_cents: f64,
    pub beat_rate_hz: f64,
    pub overlap_ms: f64,
    pub jnd_cents: f64,
    pub audibility_ratio: f64,
    pub d_prime: f64,
    pub tier: AudibilityTier,
}

/// Analyze tuning of a mono stem against its ground-truth MIDI note list.
///
/// Total function: never panics on empty, tiny, or non-finite inputs.
pub fn analyze_stem_tuning(mono: &[f32], rate: u32, expected: &[ExpectedNote]) -> TuningReport {
    if rate == 0 || mono.is_empty() || expected.is_empty() {
        return empty_tuning_report();
    }

    let rate_f = f64::from(rate);
    let total_sec = mono.len() as f64 / rate_f;
    let rms_gate = 10.0_f64.powf(RMS_GATE_DB / 20.0);
    let mut planner = FftPlanner::<f64>::new();

    let mut notes = Vec::new();
    let mut unpitched_notes = 0usize;

    for (idx, exp) in expected.iter().enumerate() {
        if !exp.start_sec.is_finite() || !exp.end_sec.is_finite() || !exp.detune_semis.is_finite() {
            unpitched_notes += 1;
            continue;
        }
        let start = exp.start_sec.clamp(0.0, total_sec);
        let end = exp.end_sec.clamp(start, total_sec);
        let dur = end - start;
        if dur < MIN_NOTE_DUR_SEC {
            unpitched_notes += 1;
            continue;
        }

        let intended_midi = f64::from(exp.key) + exp.detune_semis;
        if !intended_midi.is_finite() || !(12.0..=115.0).contains(&intended_midi) {
            unpitched_notes += 1;
            continue;
        }
        let intended_hz = midi_to_hz(intended_midi);
        if intended_hz < 25.0 || intended_hz > 0.42 * rate_f {
            unpitched_notes += 1;
            continue;
        }

        let nearest_12tet = intended_midi.round().clamp(0.0, 127.0);
        let expected_midi = nearest_12tet as u8;
        let expected_hz = midi_to_hz(nearest_12tet);
        let midi_detune_cents = (intended_midi - nearest_12tet) * 100.0;

        // Collect simultaneously sounding notes on the same stem for collision masking.
        let mut other_hzs: Vec<f64> = Vec::new();
        let mut min_neighbor_semis = f64::INFINITY;
        for (j, other) in expected.iter().enumerate() {
            if j == idx || !other.start_sec.is_finite() || !other.end_sec.is_finite() {
                continue;
            }
            let ov_start = start.max(other.start_sec);
            let ov_end = end.min(other.end_sec);
            if ov_end - ov_start < 0.020 {
                continue;
            }
            let om = f64::from(other.key) + other.detune_semis;
            let diff = (om - intended_midi).abs();
            if diff >= 0.45 {
                other_hzs.push(midi_to_hz(om));
                if diff < min_neighbor_semis {
                    min_neighbor_semis = diff;
                }
            }
        }

        // Skip initial attack / 808 pitch-envelope droop and release tail.
        let skip_head = (0.25 * dur).min(0.070);
        let skip_tail = (0.10 * dur).min(0.030);
        let body_start = ((start + skip_head) * rate_f).round() as usize;
        let body_end = ((end - skip_tail) * rate_f).round() as usize;
        let body_start = body_start.min(mono.len());
        let body_end = body_end.clamp(body_start, mono.len());
        let body_len = body_end - body_start;
        let min_win = ((MIN_WIN_SEC * rate_f).round() as usize).max(256);
        if body_len < min_win {
            unpitched_notes += 1;
            continue;
        }

        // Low bass notes benefit from a longer window (~170 ms) when available so
        // several fundamental periods fit cleanly inside the Hann window.
        let target_win = if intended_hz < 75.0 {
            ((rate as usize) * 8192 / 48_000).max(min_win)
        } else {
            ((rate as usize) * 4096 / 48_000).max(min_win)
        };
        let win = target_win.min(body_len);
        let max_off = body_len - win;

        // Sample up to 3 evenly spaced windows across the steady body and take
        // the median f0 so vibrato or residual pitch-envelope decay cancels out.
        let offsets: Vec<usize> = if max_off >= win / 2 {
            vec![0, max_off / 2, max_off]
        } else if max_off >= win / 6 {
            vec![0, max_off]
        } else {
            vec![max_off / 2]
        };

        let search_cents = if min_neighbor_semis < 3.5 {
            140.0
        } else {
            250.0
        };
        let allow_wide = other_hzs.is_empty();

        let mut f0_estimates: Vec<(f64, f64)> = Vec::with_capacity(offsets.len());
        for off in offsets {
            let seg = &mono[body_start + off..body_start + off + win];
            let rms = slice_rms(seg);
            if rms < rms_gate {
                continue;
            }
            if let Some(hz) = estimate_segment_f0(
                seg,
                rate_f,
                intended_hz,
                search_cents,
                allow_wide,
                &other_hzs,
                &mut planner,
            ) {
                let rms_db = 20.0 * rms.max(1e-12).log10();
                f0_estimates.push((hz, rms_db));
            }
        }

        if f0_estimates.is_empty() {
            unpitched_notes += 1;
            continue;
        }

        f0_estimates.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (measured_hz, rms_db) = f0_estimates[f0_estimates.len() / 2];
        let instrument_cents = 1200.0 * (measured_hz / intended_hz).log2();
        let total_cents = 1200.0 * (measured_hz / expected_hz).log2();
        if !instrument_cents.is_finite() || !total_cents.is_finite() {
            unpitched_notes += 1;
            continue;
        }

        notes.push(NoteTuning {
            tick: exp.tick,
            start_sec: start,
            end_sec: end,
            expected_midi,
            expected_hz,
            measured_hz,
            total_cents,
            midi_detune_cents,
            instrument_cents,
            rms_db,
        });
    }

    summarize_tuning(notes, unpitched_notes)
}

/// Analyze tuning of a mono audio clip (no MIDI ground truth) against 12-TET
/// A4=440 Hz using YIN voiced frames refined via Hann FFT log-parabolic peak
/// interpolation and circular cents aggregation in `[-50, +50]`.
pub fn analyze_audio_clip_tuning(mono: &[f32], rate: u32) -> TuningReport {
    if rate == 0 || mono.len() < 512 {
        return empty_tuning_report();
    }
    let track = pitch_track(mono, rate);
    if track.len() < 3 {
        return empty_tuning_report();
    }

    let rate_f = f64::from(rate);
    let win = ((rate as usize) * 4096 / 48_000).clamp(512, mono.len());
    let mut planner = FftPlanner::<f64>::new();
    let mut frame_cents: Vec<(f64, f64, f64)> = Vec::with_capacity(track.len()); // (t, hz, cents)

    for (t, yin_hz) in track {
        if !(AUDIO_F0_LO_HZ..=AUDIO_F0_HI_HZ).contains(&yin_hz) {
            continue;
        }
        let center = (t * rate_f).round() as usize;
        let half = win / 2;
        let start = center.saturating_sub(half).min(mono.len() - win);
        let seg = &mono[start..start + win];
        let hz = estimate_segment_f0(seg, rate_f, yin_hz, 80.0, false, &[], &mut planner)
            .unwrap_or(yin_hz);
        let midi = hz_to_midi(hz);
        if !midi.is_finite() {
            continue;
        }
        let nearest = midi.round();
        let cents = 100.0 * (midi - nearest);
        if cents.is_finite() {
            frame_cents.push((t, hz, cents));
        }
    }

    if frame_cents.len() < 3 {
        return empty_tuning_report();
    }

    // Circular mean on [-50, +50] cents avoids wrap-around bias near ±50 cents.
    let mut sin_sum = 0.0_f64;
    let mut cos_sum = 0.0_f64;
    for &(_, _, c) in &frame_cents {
        let ang = 2.0 * PI * c / 100.0;
        sin_sum += ang.sin();
        cos_sum += ang.cos();
    }
    let mean_cents = sin_sum.atan2(cos_sum) * 100.0 / (2.0 * PI);

    let mut var_sum = 0.0_f64;
    let mut max_abs_cents = 0.0_f64;
    for &(_, _, c) in &frame_cents {
        let mut diff = c - mean_cents;
        if diff > 50.0 {
            diff -= 100.0;
        } else if diff < -50.0 {
            diff += 100.0;
        }
        var_sum += diff * diff;
        if c.abs() > max_abs_cents {
            max_abs_cents = c.abs();
        }
    }
    let std_cents = (var_sum / frame_cents.len() as f64).sqrt();
    let rms_cents = (mean_cents * mean_cents + var_sum / frame_cents.len() as f64).sqrt();
    let audibility_ratio = rms_cents / TUNING_JND_CENTS;
    let d_prime = ratio_to_d_prime(audibility_ratio);
    let tier = AudibilityTier::from_ratio(audibility_ratio);

    // Emit compact representative note entries (one per ~0.25 s voiced segment)
    // so audio tracks can participate in cross-track beating detection too.
    let mut notes = Vec::new();
    let step = (frame_cents.len() / 32).max(1);
    for &(t, hz, c) in frame_cents.iter().step_by(step).take(32) {
        let nearest = hz_to_midi(hz).round().clamp(0.0, 127.0) as u8;
        notes.push(NoteTuning {
            tick: 0,
            start_sec: t,
            end_sec: t + 0.10,
            expected_midi: nearest,
            expected_hz: midi_to_hz(f64::from(nearest)),
            measured_hz: hz,
            total_cents: c,
            midi_detune_cents: 0.0,
            instrument_cents: c,
            rms_db: -18.0,
        });
    }

    TuningReport {
        notes,
        unpitched_notes: 0,
        mean_cents,
        std_cents,
        mean_midi_detune_cents: 0.0,
        mean_instrument_cents: mean_cents,
        max_abs_cents,
        jnd_cents: TUNING_JND_CENTS,
        audibility_ratio,
        d_prime,
        tier,
    }
}

/// Detect sustained cross-track unison or octave beating between simultaneous
/// notes on different pitched tracks.
pub fn detect_unison_beating(tracks: &[(&str, &[NoteTuning])]) -> Vec<UnisonBeatingEvent> {
    let mut events: Vec<UnisonBeatingEvent> = Vec::new();

    for i in 0..tracks.len() {
        let (label_a, notes_a) = tracks[i];
        for &(label_b, notes_b) in tracks.iter().skip(i + 1) {
            for na in notes_a {
                for nb in notes_b {
                    let ov_start = na.start_sec.max(nb.start_sec);
                    let ov_end = na.end_sec.min(nb.end_sec);
                    let overlap = ov_end - ov_start;
                    if overlap < MIN_BEAT_OVERLAP_SEC {
                        continue;
                    }
                    if (na.rms_db - nb.rms_db).abs() > MAX_BEAT_LEVEL_DIFF_DB {
                        continue;
                    }
                    let lo = na.measured_hz.min(nb.measured_hz);
                    let hi = na.measured_hz.max(nb.measured_hz);
                    if lo <= 0.0 || !lo.is_finite() || !hi.is_finite() {
                        continue;
                    }
                    let interval_cents = 1200.0 * (hi / lo).log2();
                    let (relation, delta_cents, beat_rate_hz) = if interval_cents <= 60.0 {
                        (BeatingRelation::Unison, interval_cents, hi - lo)
                    } else if (interval_cents - 1200.0).abs() <= 60.0 {
                        (
                            BeatingRelation::Octave,
                            (interval_cents - 1200.0).abs(),
                            (hi - 2.0 * lo).abs(),
                        )
                    } else {
                        continue;
                    };

                    // Below 2 cents or < 0.25 Hz beating is inaudible; > 25 Hz is
                    // roughness/distinct interval rather than slow beating.
                    if delta_cents < 2.0 || !(0.25..=25.0).contains(&beat_rate_hz) {
                        continue;
                    }
                    // Require at least ~0.20 beat cycles during the overlap so a
                    // brief chord touch doesn't trigger on 0.4 Hz drift.
                    if beat_rate_hz * overlap < 0.20 {
                        continue;
                    }

                    let audibility_ratio = delta_cents / UNISON_BEATING_JND_CENTS;
                    let d_prime = ratio_to_d_prime(audibility_ratio);
                    let tier = AudibilityTier::from_ratio(audibility_ratio);
                    let tick = na.tick.max(nb.tick);

                    events.push(UnisonBeatingEvent {
                        tick,
                        label_a: label_a.to_string(),
                        label_b: label_b.to_string(),
                        relation,
                        delta_cents,
                        beat_rate_hz,
                        overlap_ms: overlap * 1000.0,
                        jnd_cents: UNISON_BEATING_JND_CENTS,
                        audibility_ratio,
                        d_prime,
                        tier,
                    });
                }
            }
        }
    }

    events.sort_by(|a, b| {
        b.audibility_ratio
            .total_cmp(&a.audibility_ratio)
            .then_with(|| a.tick.cmp(&b.tick))
    });
    events
}

fn empty_tuning_report() -> TuningReport {
    TuningReport {
        notes: Vec::new(),
        unpitched_notes: 0,
        mean_cents: 0.0,
        std_cents: 0.0,
        mean_midi_detune_cents: 0.0,
        mean_instrument_cents: 0.0,
        max_abs_cents: 0.0,
        jnd_cents: TUNING_JND_CENTS,
        audibility_ratio: 0.0,
        d_prime: 0.0,
        tier: AudibilityTier::Imperceptible,
    }
}

fn summarize_tuning(notes: Vec<NoteTuning>, unpitched_notes: usize) -> TuningReport {
    // Over half a semitone from the intended pitch means the tracker locked
    // onto another chord tone or partial, not that the note is that far off.
    let before = notes.len();
    let notes: Vec<NoteTuning> = notes
        .into_iter()
        .filter(|x| x.instrument_cents.abs() <= MISDETECT_CENTS)
        .collect();
    let unpitched_notes = unpitched_notes + (before - notes.len());
    if notes.is_empty() {
        return TuningReport {
            unpitched_notes,
            ..empty_tuning_report()
        };
    }
    let n = notes.len() as f64;
    let mean_cents = notes.iter().map(|x| x.total_cents).sum::<f64>() / n;
    let mean_midi_detune_cents = notes.iter().map(|x| x.midi_detune_cents).sum::<f64>() / n;
    let mean_instrument_cents = notes.iter().map(|x| x.instrument_cents).sum::<f64>() / n;
    let var = notes
        .iter()
        .map(|x| (x.total_cents - mean_cents).powi(2))
        .sum::<f64>()
        / n;
    let std_cents = var.sqrt();
    let max_abs_cents = notes
        .iter()
        .map(|x| x.total_cents.abs())
        .fold(0.0_f64, f64::max);
    let rms_cents = (mean_cents * mean_cents + var).sqrt();
    let audibility_ratio = rms_cents / TUNING_JND_CENTS;
    let d_prime = ratio_to_d_prime(audibility_ratio);
    let tier = AudibilityTier::from_ratio(audibility_ratio);

    TuningReport {
        notes,
        unpitched_notes,
        mean_cents,
        std_cents,
        mean_midi_detune_cents,
        mean_instrument_cents,
        max_abs_cents,
        jnd_cents: TUNING_JND_CENTS,
        audibility_ratio,
        d_prime,
        tier,
    }
}

fn slice_rms(seg: &[f32]) -> f64 {
    if seg.is_empty() {
        return 0.0;
    }
    let mut sum = 0.0_f64;
    for &s in seg {
        if s.is_finite() {
            let v = f64::from(s);
            sum += v * v;
        }
    }
    (sum / seg.len() as f64).sqrt()
}

/// Hann-windowed 4× zero-padded FFT + harmonic-locked coarse search +
/// collision-masked log-parabolic sub-cent refinement.
fn estimate_segment_f0(
    seg: &[f32],
    rate: f64,
    expected_hz: f64,
    search_cents: f64,
    allow_wide: bool,
    other_hzs: &[f64],
    planner: &mut FftPlanner<f64>,
) -> Option<f64> {
    let win = seg.len();
    if win < 256 {
        return None;
    }
    let n_fft = (win * 4).next_power_of_two().clamp(8192, 32_768);
    let mut buf = vec![Complex::new(0.0_f64, 0.0_f64); n_fft];
    let denom = (win - 1).max(1) as f64;
    for (i, &s) in seg.iter().enumerate() {
        let v = if s.is_finite() { f64::from(s) } else { 0.0 };
        let w = 0.5 * (1.0 - (2.0 * PI * i as f64 / denom).cos());
        buf[i].re = v * w;
    }
    planner.plan_fft_forward(n_fft).process(&mut buf);

    let half = n_fft / 2;
    let mut mag2 = vec![0.0_f64; half + 1];
    for (m, c) in mag2.iter_mut().zip(buf.iter()) {
        *m = c.norm_sqr();
    }
    let df = rate / n_fft as f64;

    // Step 1: local harmonic-locked search around expected_hz.
    let (mut f_coarse, mut tonality_db) =
        search_harmonic_grid(&mag2, df, rate, expected_hz, search_cents, 4.0, other_hzs);

    // Step 2: if local peak fails tonality on a monophonic stem, try a wider
    // ±1-octave scan (catches wrong sampler root / severe detune).
    if tonality_db < MIN_TONALITY_DB {
        if !allow_wide {
            return None;
        }
        let (wf, w_ton) = search_harmonic_grid(&mag2, df, rate, expected_hz, 1200.0, 10.0, &[]);
        if w_ton < WIDE_TONALITY_DB {
            return None;
        }
        f_coarse = wf;
        tonality_db = w_ton;
    }
    if tonality_db < MIN_TONALITY_DB || f_coarse <= 0.0 {
        return None;
    }

    // Step 3: refine f0 from uncollided low-order harmonics via log-parabolic
    // peak interpolation on the 4× zero-padded Hann spectrum.
    let mut candidates: Vec<(f64, f64)> = Vec::with_capacity(MAX_REFINE_HARMONICS);
    let mut peak_max = 0.0_f64;

    for k in 1..=MAX_REFINE_HARMONICS {
        let fk = f_coarse * k as f64;
        if fk >= 0.45 * rate {
            break;
        }
        if k > 1 && harmonic_collides(fk, other_hzs) {
            continue;
        }
        let lo_hz = fk * (-40.0_f64 / 1200.0).exp2();
        let hi_hz = fk * (40.0_f64 / 1200.0).exp2();
        let b_lo = ((lo_hz / df).floor() as usize).clamp(1, half - 1);
        let b_hi = ((hi_hz / df).ceil() as usize).clamp(b_lo, half - 1);

        let mut best_b = b_lo;
        let mut best_v = -1.0_f64;
        for (b, &v) in mag2.iter().enumerate().take(b_hi + 1).skip(b_lo) {
            if v > best_v {
                best_v = v;
                best_b = b;
            }
        }
        if best_v <= 0.0 || best_b == 0 || best_b >= half {
            continue;
        }
        // Require a genuine interior local peak.
        if mag2[best_b] < mag2[best_b - 1] || mag2[best_b] < mag2[best_b + 1] {
            continue;
        }
        let a = mag2[best_b - 1].max(1e-30).ln();
        let b = mag2[best_b].max(1e-30).ln();
        let c = mag2[best_b + 1].max(1e-30).ln();
        let den = a - 2.0 * b + c;
        let delta = if den < -1e-12 {
            (0.5 * (a - c) / den).clamp(-0.5, 0.5)
        } else {
            0.0
        };
        let f_refined = (best_b as f64 + delta) * df;
        let f0_k = f_refined / k as f64;
        if best_v > peak_max {
            peak_max = best_v;
        }
        candidates.push((f0_k, best_v / k as f64));
    }

    if candidates.is_empty() || peak_max <= 0.0 {
        return Some(f_coarse);
    }

    // Drop very weak harmonics (> 24 dB below strongest).
    let floor = peak_max * 10.0_f64.powf(-24.0 / 10.0);
    candidates.retain(|&(_, w)| w >= floor / MAX_REFINE_HARMONICS as f64);
    if candidates.is_empty() {
        return Some(f_coarse);
    }

    // Anchor on the highest-weighted harmonic (usually k=1) and average all
    // harmonics agreeing within ±15 cents (rejects stretched/colliding partials).
    candidates.sort_by(|a, b| b.1.total_cmp(&a.1));
    let anchor = candidates[0].0;
    let mut num = 0.0_f64;
    let mut den = 0.0_f64;
    for &(f0_k, w) in &candidates {
        let diff_cents = (1200.0 * (f0_k / anchor).log2()).abs();
        if diff_cents <= 15.0 {
            num += f0_k * w;
            den += w;
        }
    }
    if den > 0.0 {
        Some(num / den)
    } else {
        Some(anchor)
    }
}

fn search_harmonic_grid(
    mag2: &[f64],
    df: f64,
    rate: f64,
    center_hz: f64,
    radius_cents: f64,
    step_cents: f64,
    other_hzs: &[f64],
) -> (f64, f64) {
    let n_steps = (radius_cents / step_cents).ceil() as i32;
    let half = mag2.len().saturating_sub(1);
    let mut best_f = center_hz;
    let mut best_score = 0.0_f64;

    for s in -n_steps..=n_steps {
        let cents = f64::from(s) * step_cents;
        let f = center_hz * (cents / 1200.0).exp2();
        if f < 25.0 || f >= 0.45 * rate {
            continue;
        }
        let mut score = 0.0_f64;
        let mut w_sum = 0.0_f64;
        for k in 1..=MAX_SEARCH_HARMONICS {
            let fk = f * k as f64;
            if fk >= 0.45 * rate {
                break;
            }
            if k > 1 && harmonic_collides(fk, other_hzs) {
                continue;
            }
            let bin = fk / df;
            let b0 = (bin.floor() as usize).min(half);
            let b1 = (b0 + 1).min(half);
            let frac = bin - b0 as f64;
            let p = mag2[b0] * (1.0 - frac) + mag2[b1] * frac;
            let w = 1.0 / (k as f64).sqrt();
            score += w * p;
            w_sum += w;
        }
        if w_sum > 0.0 {
            score /= w_sum;
        }
        if score > best_score {
            best_score = score;
            best_f = f;
        }
    }

    if best_score <= 0.0 {
        return (center_hz, 0.0);
    }

    // Measure local spectral prominence around the strongest active harmonic of
    // best_f to reject broadband noise / unpitched transients.
    let mut best_prom_db = 0.0_f64;
    for k in 1..=MAX_REFINE_HARMONICS {
        let fk = best_f * k as f64;
        if fk >= 0.45 * rate {
            break;
        }
        if k > 1 && harmonic_collides(fk, other_hzs) {
            continue;
        }
        let b = (fk / df).round() as usize;
        if b < 2 || b + 2 > half {
            continue;
        }
        let peak = mag2[b - 1].max(mag2[b]).max(mag2[b + 1]);
        // Sample background bins outside the Hann mainlobe (±10..±40 bins).
        let bg_lo = b.saturating_sub(40);
        let bg_hi = (b + 40).min(half);
        let mut bg_vals: Vec<f64> = Vec::with_capacity(64);
        for (j, &v) in mag2.iter().enumerate().take(bg_hi + 1).skip(bg_lo) {
            if j.abs_diff(b) >= 10 {
                bg_vals.push(v);
            }
        }
        if bg_vals.is_empty() {
            continue;
        }
        bg_vals.sort_by(f64::total_cmp);
        let median_bg = bg_vals[bg_vals.len() / 2].max(1e-30);
        let prom_db = 10.0 * (peak.max(1e-30) / median_bg).log10();
        if prom_db > best_prom_db {
            best_prom_db = prom_db;
        }
    }

    (best_f, best_prom_db)
}

fn harmonic_collides(freq_hz: f64, other_hzs: &[f64]) -> bool {
    for &of in other_hzs {
        for m in 1..=4 {
            let other_h = of * m as f64;
            if other_h <= 0.0 {
                continue;
            }
            let diff_cents = (1200.0 * (freq_hz / other_h).log2()).abs();
            if diff_cents <= 35.0 {
                return true;
            }
        }
    }
    false
}
