//! Phase 4: fit DVN-1 Osmium (`synth_model = 1`) parameters to match a target
//! single-note audio buffer.
//!
//! 1. Estimate an initial patch from `rdaw_analysis::analyze_note` measurements
//!    (spectral brightness → `cutoff_hz`, decay → `amp_decay_ms`/`amp_sustain`/
//!    `filt_decay_ms`, partial stretch → `os_osc2_detune`/`os_osc2_level`/
//!    `drive`, residual noise → `os_noise_level`).
//! 2. Run a deterministic, seeded evolution-style search scored by
//!    `rdaw_analysis::ruler`, strictly bounded by `max_renders`.

use std::collections::BTreeMap;

use rdaw_analysis::{analyze_note, ruler, NoteModel, Ruler};
use rdaw_core::{
    Clip, Instrument, Note, Pattern, PatternOrigin, Project, Slot, Strip, Track, TrackKind,
    TrackRole, BAR_TICKS,
};
use rdaw_engine::{compile_with_audio, render_offline, AudioBuffers};

/// Result of fitting Osmium parameters to a target note.
#[derive(Debug, Clone)]
pub struct MatchSynthResult {
    pub f0_hz: f32,
    pub midi_key: u8,
    pub renders: u32,
    pub distance_before: f32,
    pub distance_after: f32,
    pub ruler_passed: bool,
    pub params: BTreeMap<String, f64>,
}

/// Deterministic splitmix64 PRNG for the evolutionary search.
struct Rng {
    state: u64,
}

impl Rng {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `(0, 1)`.
    fn next_f64(&mut self) -> f64 {
        let u = ((self.next_u64() >> 11) as f64) * (1.0 / ((1u64 << 53) as f64));
        u.clamp(1e-12, 1.0 - 1e-12)
    }

    /// Approximate standard normal via Box-Muller.
    fn next_normal(&mut self) -> f64 {
        let u1 = self.next_f64();
        let u2 = self.next_f64();
        (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
    }
}

/// Render a single note from an Osmium param map at `(midi_key, detune_semis)`.
pub fn render_osmium_note(
    params: &BTreeMap<String, f64>,
    midi_key: u8,
    detune_semis: f32,
    frames: usize,
    rate: u32,
) -> Vec<f32> {
    let dur_sec = frames as f64 / f64::from(rate.max(1));
    // At 120 BPM, 1 beat = 0.5 s = 960 ticks -> 1920 ticks/sec.
    let note_len = ((dur_sec * 0.85) * 1920.0).round().max(120.0) as u64;
    let pat_len = (note_len + 960).max(BAR_TICKS);

    let mut patterns = BTreeMap::new();
    patterns.insert(
        "p1".to_string(),
        Pattern {
            id: "p1".to_string(),
            name: "P1".to_string(),
            length_ticks: pat_len,
            swing: 0.0,
            row_lengths: BTreeMap::new(),
            notes: vec![Note {
                id: "n1".to_string(),
                key: midi_key,
                start: 0,
                len: note_len,
                vel: 0.9,
                detune: detune_semis,
            }],
            origin: PatternOrigin::Manual,
            performance: Default::default(),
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
            name: "Osmium".to_string(),
            color: 0,
            role: TrackRole::Lead,
            kind: TrackKind::Instrument {
                instrument: Instrument::Synth {
                    params: params.clone(),
                },
            },
            clips: vec![Clip::PatternClip {
                id: "c1".to_string(),
                slot: "s1".to_string(),
                start: 0,
                len: pat_len,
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

    let ep = compile_with_audio(&project, rate, &AudioBuffers::default());
    let stereo = render_offline(&ep, rate, frames, 256);
    stereo
        .chunks_exact(2)
        .map(|c| 0.5 * (c[0] + c[1]))
        .collect()
}

/// First guess of Osmium parameters from `analyze_note` measurements:
/// brightness → cutoff, decay → amp/filter envelopes, stretch → osc2 detune/drive,
/// residual noise → `os_noise_level`.
fn initial_guess(
    base: &BTreeMap<String, f64>,
    model: &NoteModel,
    target: &[f32],
) -> BTreeMap<String, f64> {
    let mut p = base.clone();
    p.insert("synth_model".to_string(), 1.0);
    p.insert("os_osc1_octave".to_string(), 0.0);
    p.insert("os_osc1_detune".to_string(), 0.0);
    p.insert("os_osc1_level".to_string(), 1.0);
    p.insert("os_drift".to_string(), 0.0);
    p.insert("os_spread".to_string(), 0.0);

    // 1. Spectral brightness (amplitude-weighted centroid) -> cutoff_hz.
    let mut num = 0.0f64;
    let mut den = 0.0f64;
    for part in &model.partials {
        let pk = part.amp.iter().copied().fold(0.0f32, f32::max) as f64;
        num += pk * f64::from(part.mean_freq_hz);
        den += pk;
    }
    let centroid = if den > 0.0 {
        num / den
    } else {
        f64::from(model.f0_hz) * 2.0
    };
    let cutoff = (centroid * 1.4).clamp(120.0, 14_000.0);
    p.insert("cutoff_hz".to_string(), cutoff);

    // 2. Envelope decay (early vs late RMS) -> amp_decay_ms, amp_sustain, filt_decay_ms.
    let n = target.len();
    let rms_slice = |s: &[f32]| -> f64 {
        if s.is_empty() {
            return 0.0;
        }
        (s.iter().map(|&x| f64::from(x) * f64::from(x)).sum::<f64>() / s.len() as f64).sqrt()
    };
    let early = rms_slice(&target[..(n / 4).max(1)]).max(1e-6);
    let late = rms_slice(&target[(n / 2)..(n * 9 / 10).max(n / 2 + 1)]);
    let ratio = (late / early).clamp(0.02, 1.0);
    let dur_ms = f64::from(model.duration_sec) * 1000.0;
    let est_decay_ms = if ratio < 0.8 {
        ((-0.5 * dur_ms) / ratio.ln()).clamp(30.0, 2500.0)
    } else {
        500.0
    };
    p.insert("amp_attack_ms".to_string(), 3.0);
    p.insert("amp_decay_ms".to_string(), est_decay_ms);
    p.insert("amp_sustain".to_string(), (ratio * 0.85).clamp(0.0, 1.0));
    p.insert("filt_attack_ms".to_string(), 3.0);
    p.insert("filt_decay_ms".to_string(), est_decay_ms);
    p.insert("filt_sustain".to_string(), (ratio * 0.6).clamp(0.0, 1.0));
    p.insert(
        "filter_env_oct".to_string(),
        if ratio < 0.7 { 1.5 } else { 0.5 },
    );

    // 3. Partial stretch (inharmonicity) -> osc2 detune & level + drive.
    let f0 = f64::from(model.f0_hz).max(20.0);
    let mut stretch_sum = 0.0f64;
    let mut stretch_cnt = 0usize;
    for (idx, part) in model.partials.iter().enumerate().skip(1).take(10) {
        let expected = (idx + 1) as f64 * f0;
        let dev = (f64::from(part.mean_freq_hz) - expected).abs() / expected;
        stretch_sum += dev;
        stretch_cnt += 1;
    }
    let stretch = if stretch_cnt > 0 {
        stretch_sum / stretch_cnt as f64
    } else {
        0.0
    };
    if stretch > 0.01 {
        p.insert(
            "os_osc2_level".to_string(),
            (stretch * 12.0).clamp(0.15, 0.8),
        );
        p.insert(
            "os_osc2_detune".to_string(),
            (stretch * 400.0).clamp(5.0, 50.0),
        );
        p.insert("drive".to_string(), (stretch * 6.0).clamp(0.05, 0.5));
    } else {
        p.insert("os_osc2_level".to_string(), 0.0);
        p.insert("os_osc2_detune".to_string(), 0.0);
        p.insert("drive".to_string(), 0.05);
    }

    // 4. Residual noise energy -> os_noise_level.
    let mut noise_sq = 0.0f64;
    let mut noise_cnt = 0usize;
    for row in &model.noise_bands {
        let mut s = 0.0f64;
        for &b in row {
            s += f64::from(b) * f64::from(b);
        }
        noise_sq += s;
        noise_cnt += 1;
    }
    let noise_rms = if noise_cnt > 0 {
        (noise_sq / noise_cnt as f64).sqrt()
    } else {
        0.0
    };
    let noise_ratio = (noise_rms / early).clamp(0.0, 0.5);
    p.insert("os_noise_level".to_string(), noise_ratio);
    p.insert("resonance".to_string(), 0.15);
    p.insert("wave".to_string(), 1.0); // saw default
    p
}

/// Parameter descriptor for sparse evolutionary mutation.
enum ParamSpec {
    Log(&'static str, f64, f64),
    Lin(&'static str, f64, f64),
    Wave(&'static str),
}

const SEARCH_PARAMS: &[ParamSpec] = &[
    ParamSpec::Wave("wave"),
    ParamSpec::Log("cutoff_hz", 60.0, 18_000.0),
    ParamSpec::Lin("resonance", 0.0, 0.92),
    ParamSpec::Lin("filter_env_oct", 0.0, 6.0),
    ParamSpec::Log("filt_decay_ms", 15.0, 2500.0),
    ParamSpec::Lin("filt_sustain", 0.0, 1.0),
    ParamSpec::Log("amp_attack_ms", 0.5, 250.0),
    ParamSpec::Log("amp_decay_ms", 20.0, 3000.0),
    ParamSpec::Lin("amp_sustain", 0.0, 1.0),
    ParamSpec::Lin("drive", 0.0, 0.9),
    ParamSpec::Lin("os_osc2_level", 0.0, 1.0),
    ParamSpec::Lin("os_osc2_detune", -50.0, 50.0),
    ParamSpec::Wave("os_osc2_wave"),
    ParamSpec::Lin("os_sub_level", 0.0, 1.0),
    ParamSpec::Lin("os_noise_level", 0.0, 0.6),
];

/// Sparse mutation: perturbs 1 or 2 parameters at a time so good coordinates
/// aren't ruined by simultaneous noise in 10 other dimensions.
fn mutate(base: &BTreeMap<String, f64>, rng: &mut Rng, sigma: f64) -> BTreeMap<String, f64> {
    let mut c = base.clone();
    let count = if rng.next_f64() < 0.65 { 1 } else { 2 };
    for _ in 0..count {
        let idx = (rng.next_u64() as usize) % SEARCH_PARAMS.len();
        match SEARCH_PARAMS[idx] {
            ParamSpec::Log(key, lo, hi) => {
                let cur = c
                    .get(key)
                    .copied()
                    .unwrap_or((lo * hi).sqrt())
                    .clamp(lo, hi);
                let next = (cur * (rng.next_normal() * sigma * 1.8).exp()).clamp(lo, hi);
                c.insert(key.to_string(), next);
            }
            ParamSpec::Lin(key, lo, hi) => {
                let cur = c.get(key).copied().unwrap_or(0.5 * (lo + hi)).clamp(lo, hi);
                let span = hi - lo;
                let next = (cur + rng.next_normal() * sigma * span * 0.55).clamp(lo, hi);
                c.insert(key.to_string(), next);
            }
            ParamSpec::Wave(key) => {
                let w = (rng.next_u64() % 4) as f64;
                c.insert(key.to_string(), w);
            }
        }
    }
    c
}

/// Fit Osmium parameters to `target` mono audio at `rate` Hz within `max_renders`.
pub fn fit_osmium(
    current_params: &BTreeMap<String, f64>,
    target: &[f32],
    rate: u32,
    max_renders: u32,
    seed: u64,
) -> Result<MatchSynthResult, String> {
    let cap = max_renders.clamp(8, 120);
    // Cap evaluation window to <= 0.6 s so 48 renders complete in < 0.3 s.
    let eval_len = target.len().min((f64::from(rate) * 0.6).round() as usize);
    let eval_target = &target[..eval_len];

    let model = analyze_note(eval_target, rate)?;
    let midi_f = 69.0 + 12.0 * (f64::from(model.f0_hz) / 440.0).log2();
    let midi_key = midi_f.round().clamp(0.0, 127.0) as u8;
    let detune_semis = (midi_f - f64::from(midi_key)) as f32;

    let first_guess = initial_guess(current_params, &model, eval_target);
    let mut renders = 0u32;

    let score_patch = |p: &BTreeMap<String, f64>, r_cnt: &mut u32| -> Ruler {
        *r_cnt += 1;
        let cand = render_osmium_note(p, midi_key, detune_semis, eval_len, rate);
        ruler(eval_target, &cand, rate)
    };

    let first_score = score_patch(&first_guess, &mut renders);
    let distance_before = first_score.distance;

    let mut best_params = first_guess.clone();
    let mut best_score = first_score;

    // Quickly test the other 3 base waveforms around the first guess.
    for w in [0.0, 2.0, 3.0] {
        if renders >= cap {
            break;
        }
        let mut cand = first_guess.clone();
        cand.insert("wave".to_string(), w);
        let s = score_patch(&cand, &mut renders);
        if s.passed && (!best_score.passed || s.distance < best_score.distance) {
            best_score = s;
            best_params = cand;
        }
    }

    // Quick coordinate probe on the 7 highest-impact timbral/envelope params
    // so the evolutionary search starts in the right basin.
    const CORE_PROBES: &[(&str, f64, f64, bool)] = &[
        ("cutoff_hz", 60.0, 18_000.0, true),
        ("resonance", 0.0, 0.92, false),
        ("filter_env_oct", 0.0, 6.0, false),
        ("filt_decay_ms", 15.0, 2500.0, true),
        ("amp_decay_ms", 20.0, 3000.0, true),
        ("amp_sustain", 0.0, 1.0, false),
        ("os_sub_level", 0.0, 1.0, false),
    ];
    for &(key, lo, hi, is_log) in CORE_PROBES {
        for &dir in &[1.0f64, -1.0f64] {
            if renders >= cap {
                break;
            }
            let cur = best_params
                .get(key)
                .copied()
                .unwrap_or(0.5 * (lo + hi))
                .clamp(lo, hi);
            let next = if is_log {
                (cur * (dir * 0.75).exp()).clamp(lo, hi)
            } else {
                (cur + dir * 0.25 * (hi - lo)).clamp(lo, hi)
            };
            if (next - cur).abs() < 1e-6 {
                continue;
            }
            let mut cand = best_params.clone();
            cand.insert(key.to_string(), next);
            let s = score_patch(&cand, &mut renders);
            if s.passed && (!best_score.passed || s.distance < best_score.distance) {
                best_score = s;
                best_params = cand;
            }
        }
    }

    // Seeded adaptive (1+1) sparse evolution search up to `cap`.
    let mut rng = Rng::new(seed);
    while renders < cap {
        let progress = renders as f64 / f64::from(cap);
        let sigma = 0.50 * (1.0 - 0.75 * progress).max(0.10);
        let cand = mutate(&best_params, &mut rng, sigma);
        let s = score_patch(&cand, &mut renders);
        if s.passed && (!best_score.passed || s.distance < best_score.distance) {
            best_score = s;
            best_params = cand;
        }
    }

    Ok(MatchSynthResult {
        f0_hz: model.f0_hz,
        midi_key,
        renders,
        distance_before,
        distance_after: best_score.distance,
        ruler_passed: best_score.passed,
        params: best_params,
    })
}
