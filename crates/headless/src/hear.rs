//! Perceptually calibrated machine "hearing" query (`hear`).
//!
//! Renders the requested span in a single stem-tapped offline pass (plus
//! per-pad isolation on multi-voice drum kits), then evaluates:
//! - Microtiming & Perceptual Attack Time (P-center) via Gammatone bank vs.
//!   ground-truth MIDI grid + intentional swing, plus cross-voice flams
//! - Stereo BS.1770-4 loudness, EBU LRA, true peak, master limiter pumping
//! - ISO 532-2 / Moore–Glasberg ERB time-varying loudness & exact ground-truth
//!   partial-loudness masking with per-stem/return culprit attribution
//! - Tonal balance, low-mid mud (150–500 Hz), and presence harshness (2–6 kHz)
//! - Pitch & tuning vs. MIDI ground truth (plus audio-clip 12-TET tuning and
//!   cross-track sustained unison/octave beating)
//! - Stereo image, mono phase compatibility (< 150 Hz low-end check), and
//!   technical artifacts (clipping, DC offset, clicks/discontinuities)

use std::collections::{BTreeMap, BTreeSet, HashMap};

use rdaw_analysis::{
    analyze_artifacts_except, analyze_audio_clip_tuning, analyze_audio_diff, analyze_masking,
    analyze_pumping, analyze_stem_timing, analyze_stem_tuning, analyze_stereo,
    analyze_tonal_balance, detect_flams, detect_unison_beating, lra_stereo, lufs_integrated_stereo,
    midi_note_name, onsets, ratio_to_d_prime, timing_jnd_ms, true_peak_db_stereo, ArtifactReport,
    AudibilityTier, AudioDiffReport, AuditoryConfig, AuditoryModel, AuditoryRepresentation,
    ExpectedHit, ExpectedNote, FreqRegion, GammatoneBank, HitTiming, MaskingCulprit, NoteTuning,
    PumpingReport, StemAuditory, StereoReport, TimingReport, TrackMasking, TuningReport,
    UnisonBeatingEvent, BURIED_DB, CLICK_JND_AMP, DB_FLOOR, DC_OFFSET_JND, LEVEL_DIFF_JND_DB,
    LOW_END_MONO_JND_DB, MASKING_JND_DB, NOMINAL_SPL_AT_0DBFS, PHASE_CANCEL_JND_DB, PUMPING_JND_DB,
    SPECTRAL_DIFF_JND_DB, STEREO_BALANCE_JND_DB, TONAL_EXCESS_JND_DB, TUNING_JND_CENTS,
    UNISON_BEATING_JND_CENTS,
};
use rdaw_core::model::swing_warp;
use rdaw_core::{
    Clip, CoreError, Instrument, Project, SamplerMode, TickRange, Track, TrackKind, BAR_TICKS, PPQ,
    STEP_TICKS,
};
use rdaw_engine::{
    compile_with_audio, render_offline_stems, AudioBuffers, EngineProject, OfflineStems,
};
use serde_json::{json, Value};

/// Standard sample rate for offline hearing renders.
pub const HEAR_RATE: u32 = 48_000;
/// Render cap (10 min), matching `render_and_analyze`.
const MAX_SECS: f64 = 600.0;
const BLOCK_FRAMES: usize = 512;
/// Budget for the stem buffers one hear render holds (taps × frames × 8 B).
/// shortcut: whole-span buffers, so long songs with many tracks must be heard
/// in ranges; stream the analysis if that becomes a real limit.
const MAX_STEM_BYTES: f64 = 1.0e9;
const HITS_CAP: usize = 200;
const WORST_HITS_CAP: usize = 5;
const FLAMS_CAP: usize = 20;
const BEATING_CAP: usize = 20;
const ARTIFACT_CULPRITS_CAP: usize = 3;

/// Options for [`hear_project`].
pub struct HearOpts<'a> {
    pub range: Option<TickRange>,
    pub tracks: Option<Vec<String>>,
    pub include_hits: bool,
    pub audio: &'a AudioBuffers,
}

/// Baseline project snapshot for before/after perceptual diffing in [`hear_project_diff`].
pub struct CompareTarget<'a> {
    pub project: &'a Project,
    pub audio: &'a AudioBuffers,
    pub moment: Option<&'a str>,
    pub branch: Option<&'a str>,
}

/// Structured per-track snapshot retained for before/after diffing.
struct TrackSnapshot {
    name: String,
    lufs: Option<f64>,
    sones: f64,
    survival_pct: Option<f64>,
    masking_attenuation_db: Option<f64>,
    top_culprit: Option<String>,
    timing_offset_ms: Option<f64>,
    tuning_cents: Option<f64>,
}

/// Internal bundle returned by [`hear_snapshot`] so [`hear_project_diff`] can
/// compare two renders without duplicating the render pipeline.
struct HearSnapshot {
    report: Value,
    range: TickRange,
    tempo_bpm: f64,
    master: Vec<f32>,
    mix_sones: f64,
    mix_lra_lu: Option<f64>,
    pumping: PumpingReport,
    stereo: StereoReport,
    artifacts: ArtifactReport,
    tracks: BTreeMap<String, TrackSnapshot>,
}

/// Run the perceptual hearing pipeline on `project` without touching any live
/// document, transport, or audio thread.
pub fn hear_project<F>(
    project: &Project,
    opts: HearOpts<'_>,
    mut attach_plugins: F,
) -> Result<Value, CoreError>
where
    F: FnMut(&Project, &mut EngineProject),
{
    Ok(hear_snapshot(project, opts, &mut attach_plugins)?.report)
}

/// Run the perceptual hearing pipeline on `project` (`after`) and diff it
/// against `baseline` (`before`, from `compare_moment` or `compare_branch`).
///
/// Attaches a `"diff"` object (loudness-matched spectral & residual diff,
/// per-track deltas, and collateral-damage flags) and prepends a concise
/// verdict to `"summary"`. Strictly read-only.
pub fn hear_project_diff<F>(
    project: &Project,
    opts: HearOpts<'_>,
    baseline: CompareTarget<'_>,
    mut attach_plugins: F,
) -> Result<Value, CoreError>
where
    F: FnMut(&Project, &mut EngineProject),
{
    let explicit_range = opts.range;
    let explicit_tracks = opts.tracks.clone();
    let mut after = hear_snapshot(project, opts, &mut attach_plugins)?;

    // Match the baseline's track filter to IDs that actually existed in the
    // baseline project (a newly added track simply appears as `status: "added"`).
    let baseline_tracks = explicit_tracks.map(|ids| {
        ids.into_iter()
            .filter(|id| baseline.project.tracks.iter().any(|t| t.id == *id))
            .collect::<Vec<_>>()
    });
    let baseline_opts = HearOpts {
        range: Some(explicit_range.unwrap_or(after.range)),
        tracks: baseline_tracks.filter(|v| !v.is_empty()),
        include_hits: false,
        audio: baseline.audio,
    };
    let before = hear_snapshot(baseline.project, baseline_opts, &mut attach_plugins)?;

    let auditory_model = AuditoryModel::new(HEAR_RATE, AuditoryConfig::default());
    let audio_diff = analyze_audio_diff(&auditory_model, &before.master, &after.master, HEAR_RATE);

    let (diff_json, diff_summary) = build_diff_report(&before, &after, &audio_diff, &baseline);

    if let Some(obj) = after.report.as_object_mut() {
        let existing_summary = obj
            .get("summary")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let combined = if existing_summary.is_empty() {
            diff_summary
        } else {
            format!("{diff_summary} | Current mix: {existing_summary}")
        };
        obj.insert("summary".to_string(), Value::String(combined));
        obj.insert("diff".to_string(), diff_json);
    }

    Ok(after.report)
}

fn hear_snapshot<F>(
    project: &Project,
    opts: HearOpts<'_>,
    attach_plugins: &mut F,
) -> Result<HearSnapshot, CoreError>
where
    F: FnMut(&Project, &mut EngineProject),
{
    let mut render = project.clone();
    let selected_ids: Vec<String> = match &opts.tracks {
        Some(ids) => {
            if ids.is_empty() {
                return Err(CoreError::new(
                    "invalid_args",
                    "tracks must list at least one track id — omit \"tracks\" to hear the whole mix",
                ));
            }
            let missing: Vec<&str> = ids
                .iter()
                .map(String::as_str)
                .filter(|id| !render.tracks.iter().any(|t| t.id == **id))
                .collect();
            if !missing.is_empty() {
                let known = render
                    .tracks
                    .iter()
                    .map(|t| format!("{} (\"{}\")", t.id, t.name))
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(CoreError::new(
                    "invalid_args",
                    format!("unknown track ids {missing:?}. Existing tracks: {known}"),
                ));
            }
            for t in &mut render.tracks {
                t.mute = !ids.contains(&t.id);
                t.solo = false;
            }
            ids.clone()
        }
        None => {
            let any_solo = render.tracks.iter().any(|t| t.solo);
            render
                .tracks
                .iter()
                .filter(|t| if any_solo { t.solo } else { !t.mute })
                .map(|t| t.id.clone())
                .collect()
        }
    };
    render.loop_region = None;

    let (start, end) = resolve_range(&render, opts.range)?;
    let tempo_bpm = render.tempo_bpm.max(1.0);
    let span_secs = (end - start) as f64 * 60.0 / (tempo_bpm * f64::from(PPQ));
    if span_secs > MAX_SECS {
        return Err(CoreError::new(
            "invalid_args",
            format!(
                "the range is {span_secs:.1} s — hear caps at {MAX_SECS:.0} s (10 min). Pass a narrower range"
            ),
        ));
    }

    let mut ep = compile_with_audio(&render, HEAR_RATE, opts.audio);
    attach_plugins(&render, &mut ep);
    let start_frame = ep.tick_to_frame(start);
    let end_frame = ep.tick_to_frame(end);
    if end_frame <= start_frame {
        return Err(CoreError::new(
            "invalid_args",
            format!("range {start}..{end} ticks is under one sample at {HEAR_RATE} Hz — widen it"),
        ));
    }
    let frames = (end_frame - start_frame) as usize;

    // Drum-hit onsets per track, in seconds into the render: a kit sample
    // that starts at full level is a hit, not a click.
    let mut kit_attacks: Vec<Vec<f64>> = vec![Vec::new(); render.tracks.len()];
    for e in &ep.events {
        let t = e.bus as usize;
        if (start_frame..end_frame).contains(&e.frame)
            && render.tracks.get(t).is_some_and(is_percussion_kit)
        {
            kit_attacks[t].push((e.frame - start_frame) as f64 / f64::from(HEAR_RATE));
        }
    }
    let all_attacks = kit_attacks.concat();

    // 1. Single-pass offline stem render (exact sidechain, sends, master FX).
    // Tap only what is analyzed: the selected tracks, every return (masking
    // culprits), the pre-master sum and the master. Refuse what won't fit.
    let n_tracks = render.tracks.len();
    let tapped: Vec<bool> = render
        .tracks
        .iter()
        .map(|t| selected_ids.contains(&t.id))
        .chain(std::iter::repeat(true))
        .take(n_tracks + render.returns.len())
        .collect();
    let taps = tapped.iter().filter(|&&t| t).count() + 2;
    let bytes = taps as f64 * frames as f64 * 8.0;
    if bytes > MAX_STEM_BYTES {
        let fit_secs = MAX_STEM_BYTES / (taps as f64 * 8.0) / f64::from(HEAR_RATE);
        let fit_ticks = (fit_secs * tempo_bpm * f64::from(PPQ) / 60.0) as u64 / 3840 * 3840;
        return Err(CoreError::new(
            "invalid_args",
            format!(
                "hear over {span_secs:.0} s with {} tracks and {} returns needs about {:.1} GB — at most {fit_secs:.0} s fits. Pass a shorter \"range\" (e.g. {{\"start\":{start},\"end\":{}}}) or fewer \"tracks\"",
                taps - 2 - render.returns.len(),
                render.returns.len(),
                bytes / 1e9,
                start + fit_ticks.max(3840),
            ),
        ));
    }
    let stems: OfflineStems = render_offline_stems(
        &ep,
        HEAR_RATE,
        start,
        frames,
        BLOCK_FRAMES,
        &|b| tapped.get(b).copied().unwrap_or(false),
        true,
    );

    // 2. Stereo loudness, LRA, true peak, and master-limiter pumping.
    let mix_lufs = opt_db(lufs_integrated_stereo(&stems.master, HEAR_RATE));
    let mix_lra = lra_stereo(&stems.master, HEAR_RATE).map(|v| round2(f64::from(v)));
    let mix_tp = opt_db(true_peak_db_stereo(&stems.master));
    let pre_tp = opt_db(true_peak_db_stereo(&stems.pre_master_fx));
    let limiter_gr_db = match (pre_tp, mix_tp) {
        (Some(pre), Some(post)) => Some(round2((pre - post).max(0.0))),
        _ => None,
    };
    let pumping = analyze_pumping(&stems.pre_master_fx, &stems.master, HEAR_RATE);

    // 3. Shared ERB / ISO 532-2 auditory representation for mix, every active
    //    track stem, and every active wet return bus.
    let auditory_model = AuditoryModel::new(HEAR_RATE, AuditoryConfig::default());

    let selected_set: BTreeSet<&str> = selected_ids.iter().map(String::as_str).collect();
    struct OwnedStemRep {
        id: String,
        label: String,
        is_return: bool,
        rep: AuditoryRepresentation,
    }
    // The ERB analysis dominates the CPU time and every buffer is independent.
    let track_bufs: Vec<(usize, &[f32])> = render
        .tracks
        .iter()
        .enumerate()
        .filter(|(_, t)| selected_set.contains(t.id.as_str()))
        .map(|(idx, _)| (idx, stems.tracks.get(idx).map(Vec::as_slice).unwrap_or(&[])))
        .collect();
    let return_bufs: Vec<(usize, &[f32])> = (0..render.returns.len())
        .map(|r| (r, stems.returns.get(r).map(Vec::as_slice).unwrap_or(&[])))
        .filter(|(_, b)| !b.is_empty())
        .collect();
    let mut reps = analyze_all(
        &auditory_model,
        &std::iter::once(stems.master.as_slice())
            .chain(track_bufs.iter().map(|(_, b)| *b))
            .chain(return_bufs.iter().map(|(_, b)| *b))
            .collect::<Vec<_>>(),
    )
    .into_iter();
    let mix_rep = reps.next().expect("mix rep");

    let mut stem_reps: Vec<OwnedStemRep> = Vec::new();
    let mut track_sones: HashMap<String, (f64, f64)> = HashMap::new();
    for ((idx, _), rep) in track_bufs.iter().zip(reps.by_ref()) {
        let track = &render.tracks[*idx];
        track_sones.insert(
            track.id.clone(),
            (rep.mean_active_sones, rep.mean_active_phons),
        );
        stem_reps.push(OwnedStemRep {
            id: track.id.clone(),
            label: track.name.clone(),
            is_return: false,
            rep,
        });
    }
    for ((r_idx, _), rep) in return_bufs.iter().zip(reps) {
        let ret = &render.returns[*r_idx];
        if rep.max_short_term_sones >= 0.05 {
            let label = if ret.name.is_empty() {
                format!("Return {}", r_idx + 1)
            } else {
                format!("Return:{}", ret.name)
            };
            stem_reps.push(OwnedStemRep {
                id: format!("return:{}", ret.id),
                label,
                is_return: true,
                rep,
            });
        }
    }

    let stem_views: Vec<StemAuditory<'_>> = stem_reps
        .iter()
        .map(|s| StemAuditory {
            id: s.id.clone(),
            label: s.label.clone(),
            is_return: s.is_return,
            rep: &s.rep,
        })
        .collect();

    // 4. Exact ground-truth partial-loudness masking & tonal balance (mud/harshness).
    let masking_reports = analyze_masking(&auditory_model, &stem_views);
    let tonal_report = analyze_tonal_balance(&auditory_model, &mix_rep, &stem_views);

    let survival_by_track: HashMap<&str, f64> = masking_reports
        .iter()
        .map(|m| (m.id.as_str(), m.survival))
        .collect();

    // Per-track loudness rows (BS.1770 LUFS + true peak + ISO 532-2 sones/phons/share).
    let total_track_sones: f64 = track_sones.values().map(|(s, _)| *s).sum();
    let mut per_track_loudness = Vec::new();
    for (idx, track) in render.tracks.iter().enumerate() {
        if !selected_set.contains(track.id.as_str()) {
            continue;
        }
        let stem = stems.tracks.get(idx).map(Vec::as_slice).unwrap_or(&[]);
        let lufs = opt_db(lufs_integrated_stereo(stem, HEAR_RATE));
        let tp = opt_db(true_peak_db_stereo(stem));
        let (sones, phons) = track_sones.get(&track.id).copied().unwrap_or((0.0, 0.0));
        let share_pct = if total_track_sones > 1e-6 {
            100.0 * sones / total_track_sones
        } else {
            0.0
        };
        per_track_loudness.push(json!({
            "track": track.id,
            "name": track.name,
            "role": format!("{:?}", track.role).to_lowercase(),
            "lufs": lufs.map(round2),
            "true_peak_db": tp.map(round2),
            "sones": round2(sones),
            "phons": round2(phons),
            "loudness_share_pct": round2(share_pct),
        }));
    }
    per_track_loudness.sort_by(|a, b| {
        let la = a["lufs"].as_f64().unwrap_or(f64::NEG_INFINITY);
        let lb = b["lufs"].as_f64().unwrap_or(f64::NEG_INFINITY);
        lb.total_cmp(&la)
    });

    // 5. Microtiming per track (and per drum pad for kit tracks).
    let ref_ioi_ms = infer_reference_ioi_ms(&render, &selected_set, start, end, tempo_bpm);
    let jnd_ms = timing_jnd_ms(ref_ioi_ms);

    let mut voice_results: Vec<VoiceTimingEntry> = Vec::new();
    let samples_per_tick = ep.samples_per_tick;
    let ms_per_tick = 60_000.0 / (tempo_bpm * f64::from(PPQ));

    for (idx, track) in render.tracks.iter().enumerate() {
        if !selected_set.contains(track.id.as_str()) {
            continue;
        }
        let stem_lr = stems.tracks.get(idx).map(Vec::as_slice).unwrap_or(&[]);
        let is_multi_perc = is_percussion_kit(track);

        if is_multi_perc {
            let by_key = extract_pattern_hits_by_key(
                &render,
                track,
                start,
                end,
                start_frame,
                samples_per_tick,
                ms_per_tick,
            );
            let n_keys = by_key.len();
            for (pad_key, expected) in by_key {
                if expected.is_empty() {
                    continue;
                }
                let mono = if n_keys <= 1 {
                    stereo_to_mono(stem_lr)
                } else {
                    render_isolated_pad_mono(
                        &render,
                        &track.id,
                        pad_key,
                        start,
                        frames,
                        opts.audio,
                        attach_plugins,
                    )
                };
                let pad_name = pad_display_name(track, pad_key);
                let report = analyze_stem_timing(&mono, HEAR_RATE, &expected, ref_ioi_ms);
                let label = format!("{}:{}", track.name, pad_name);
                voice_results.push(VoiceTimingEntry {
                    track_id: track.id.clone(),
                    track_name: track.name.clone(),
                    label,
                    pad_key: Some(pad_key),
                    pad_name: Some(pad_name),
                    ground_truth: "midi_grid",
                    report,
                });
            }
        } else {
            let expected = extract_melodic_hits(
                &render,
                track,
                start,
                end,
                start_frame,
                samples_per_tick,
                ms_per_tick,
            );
            if !expected.is_empty() {
                let mono = stereo_to_mono(stem_lr);
                let report = analyze_stem_timing(&mono, HEAR_RATE, &expected, ref_ioi_ms);
                voice_results.push(VoiceTimingEntry {
                    track_id: track.id.clone(),
                    track_name: track.name.clone(),
                    label: track.name.clone(),
                    pad_key: None,
                    pad_name: None,
                    ground_truth: "midi_grid",
                    report,
                });
            } else if has_audio_clips(track) {
                let mono = stereo_to_mono(stem_lr);
                let report = analyze_audio_clip_timing(&mono, HEAR_RATE, start, tempo_bpm, jnd_ms);
                if !report.hits.is_empty() {
                    voice_results.push(VoiceTimingEntry {
                        track_id: track.id.clone(),
                        track_name: track.name.clone(),
                        label: track.name.clone(),
                        pad_key: None,
                        pad_name: None,
                        ground_truth: "audio_only",
                        report,
                    });
                }
            }
        }
    }

    let mut active_means: Vec<f64> = voice_results
        .iter()
        .filter(|v| v.report.judged)
        .map(|v| v.report.mean_offset_ms)
        .collect();
    active_means.sort_by(f64::total_cmp);
    let pulse_anchor_ms = if active_means.is_empty() {
        0.0
    } else {
        active_means[active_means.len() / 2]
    };

    // 6. Cross-voice flam detection.
    let flam_inputs: Vec<(&str, &[HitTiming])> = voice_results
        .iter()
        .filter(|v| v.report.judged)
        .map(|v| (v.label.as_str(), v.report.hits.as_slice()))
        .collect();
    let flams = detect_flams(&flam_inputs);

    voice_results.sort_by(|a, b| {
        b.report
            .audibility_ratio
            .total_cmp(&a.report.audibility_ratio)
    });

    // 7. Pitch & tuning vs. MIDI ground truth (or audio-only 12-TET) + cross-track beating.
    let mut tuning_results: Vec<TrackTuningEntry> = Vec::new();
    for (idx, track) in render.tracks.iter().enumerate() {
        if !selected_set.contains(track.id.as_str()) || is_percussion_kit(track) {
            continue;
        }
        let stem_lr = stems.tracks.get(idx).map(Vec::as_slice).unwrap_or(&[]);
        let expected_notes = extract_expected_notes(
            &render,
            track,
            start,
            end,
            start_frame,
            frames,
            samples_per_tick,
        );
        if !expected_notes.is_empty() {
            let mono = stereo_to_mono(stem_lr);
            let report = analyze_stem_tuning(&mono, HEAR_RATE, &expected_notes);
            if !report.notes.is_empty() {
                tuning_results.push(TrackTuningEntry {
                    track_id: track.id.clone(),
                    track_name: track.name.clone(),
                    ground_truth: "midi_notes",
                    report,
                });
            }
        } else if has_audio_clips(track) {
            let mono = stereo_to_mono(stem_lr);
            let report = analyze_audio_clip_tuning(&mono, HEAR_RATE);
            if !report.notes.is_empty() {
                tuning_results.push(TrackTuningEntry {
                    track_id: track.id.clone(),
                    track_name: track.name.clone(),
                    ground_truth: "audio_only",
                    report,
                });
            }
        }
    }

    let beating_inputs: Vec<(&str, &[NoteTuning])> = tuning_results
        .iter()
        .filter(|t| !t.report.notes.is_empty())
        .map(|t| (t.track_name.as_str(), t.report.notes.as_slice()))
        .collect();
    // An Osmium patch that detunes its own oscillators beats by design: only
    // report beating wider than that chorus plus the beating JND.
    let self_detune = |name: &str| {
        render
            .tracks
            .iter()
            .filter(|t| t.name == name)
            .map(oscillator_detune_cents)
            .fold(0.0f64, f64::max)
    };
    let beating: Vec<_> = detect_unison_beating(&beating_inputs)
        .into_iter()
        .filter(|b| {
            b.delta_cents.abs()
                > self_detune(&b.label_a).max(self_detune(&b.label_b)) + UNISON_BEATING_JND_CENTS
        })
        .collect();

    tuning_results.sort_by(|a, b| {
        b.report
            .audibility_ratio
            .total_cmp(&a.report.audibility_ratio)
    });

    // 8. Stereo image, mono phase compatibility, and technical artifacts (mix + per-track).
    let mix_stereo = analyze_stereo(&stems.master, HEAR_RATE);
    let mix_artifacts = analyze_artifacts_except(&stems.master, HEAR_RATE, &all_attacks);

    let mut per_track_stereo: Vec<(String, String, StereoReport)> = Vec::new();
    let mut clip_culprits: Vec<(String, String, f64, usize, f64)> = Vec::new();
    let mut dc_culprits: Vec<(String, String, f64)> = Vec::new();
    let mut click_culprits: Vec<(String, String, usize, f64)> = Vec::new();

    for (idx, track) in render.tracks.iter().enumerate() {
        if !selected_set.contains(track.id.as_str()) {
            continue;
        }
        let stem_lr = stems.tracks.get(idx).map(Vec::as_slice).unwrap_or(&[]);
        let st = analyze_stereo(stem_lr, HEAR_RATE);
        per_track_stereo.push((track.id.clone(), track.name.clone(), st));

        let art = analyze_artifacts_except(stem_lr, HEAR_RATE, &kit_attacks[idx]);
        if art.clipping.clip_events > 0 || art.clipping.true_peak_overshoot_db > 0.0 {
            clip_culprits.push((
                track.id.clone(),
                track.name.clone(),
                art.clipping.audibility_ratio,
                art.clipping.clipped_samples,
                art.clipping.true_peak_overshoot_db,
            ));
        }
        if art.dc_offset.linear >= 0.5 * DC_OFFSET_JND {
            dc_culprits.push((track.id.clone(), track.name.clone(), art.dc_offset.linear));
        }
        if art.clicks.count > 0 {
            click_culprits.push((
                track.id.clone(),
                track.name.clone(),
                art.clicks.count,
                art.clicks.max_amp,
            ));
        }
    }

    per_track_stereo.sort_by(|a, b| {
        b.2.phase_audibility_ratio
            .total_cmp(&a.2.phase_audibility_ratio)
            .then_with(|| b.2.width.total_cmp(&a.2.width))
    });
    clip_culprits.sort_by(|a, b| b.2.total_cmp(&a.2));
    clip_culprits.truncate(ARTIFACT_CULPRITS_CAP);
    dc_culprits.sort_by(|a, b| b.2.total_cmp(&a.2));
    dc_culprits.truncate(ARTIFACT_CULPRITS_CAP);
    click_culprits.sort_by(|a, b| b.3.total_cmp(&a.3));
    click_culprits.truncate(ARTIFACT_CULPRITS_CAP);

    // 9. Build compact JSON & plain-English summary.
    let summary = build_summary(
        &voice_results,
        &flams,
        &masking_reports,
        &pumping,
        &tuning_results,
        &beating,
        &mix_stereo,
        &mix_artifacts,
        &survival_by_track,
        mix_lufs,
        limiter_gr_db,
    );

    let timing_json: Vec<Value> = voice_results
        .iter()
        .map(|v| {
            let r = &v.report;
            let rel_ms = r.mean_offset_ms - pulse_anchor_ms;
            let survival = survival_by_track
                .get(v.track_id.as_str())
                .copied()
                .unwrap_or(1.0);
            let masked_in_mix = survival < 0.35;
            let mix_ratio = r.audibility_ratio * survival.clamp(0.15, 1.0);
            let mix_tier = AudibilityTier::from_ratio(mix_ratio);

            let mut worst: Vec<&HitTiming> = r.hits.iter().collect();
            worst.sort_by(|a, b| b.total_offset_ms.abs().total_cmp(&a.total_offset_ms.abs()));
            let worst_json: Vec<Value> = worst
                .into_iter()
                .take(WORST_HITS_CAP)
                .map(|h| hit_to_json(h, tempo_bpm))
                .collect();

            let mut entry = json!({
                "track": v.track_id,
                "name": v.track_name,
                "label": v.label,
                "ground_truth": v.ground_truth,
                "hits_measured": r.hits.len(),
                "hits_missed": r.missed_hits,
                "mean_offset_ms": round2(r.mean_offset_ms),
                "relative_to_pulse_ms": round2(rel_ms),
                "std_ms": round2(r.std_ms),
                "max_abs_offset_ms": round2(r.max_abs_offset_ms),
                "decomposition": {
                    "midi_ms": round2(r.mean_midi_ms),
                    "swing_ms": round2(r.mean_swing_ms),
                    "physical_lag_ms": round2(r.mean_physical_lag_ms),
                    "acoustic_ms": round2(r.mean_acoustic_ms),
                },
                "jnd_ms": round2(r.jnd_ms),
                "audibility_ratio": round2(r.audibility_ratio),
                "d_prime": round2(r.d_prime),
                "tier": r.tier.as_str(),
                "mix_survival_pct": round2(survival * 100.0),
                "masked_in_mix": masked_in_mix,
                "mix_audibility_ratio": round2(mix_ratio),
                "mix_tier": mix_tier.as_str(),
                "pattern": r.pattern.as_str(),
                "judged": r.judged,
                "worst_hits": worst_json,
            });
            if !r.judged {
                entry["note"] = json!("not judged: under half the notes have a clear onset (slow attack, legato or silent), so there is no beat point to time");
            }
            if let Some(k) = v.pad_key {
                entry["pad_key"] = json!(k);
            }
            if let Some(pn) = &v.pad_name {
                entry["pad_name"] = json!(pn);
            }
            if opts.include_hits {
                let all_hits: Vec<Value> = r
                    .hits
                    .iter()
                    .take(HITS_CAP)
                    .map(|h| hit_to_json(h, tempo_bpm))
                    .collect();
                entry["hits"] = Value::Array(all_hits);
            }
            entry
        })
        .collect();

    let flams_json: Vec<Value> = flams
        .iter()
        .take(FLAMS_CAP)
        .map(|f| {
            json!({
                "bar_beat": format_bar_beat(f.tick),
                "tick": f.tick,
                "a": f.label_a,
                "b": f.label_b,
                "delta_ms": round2(f.delta_ms),
                "audibility_ratio": round2(f.audibility_ratio),
                "d_prime": round2(f.d_prime),
                "tier": f.tier.as_str(),
            })
        })
        .collect();

    let masking_json: Vec<Value> = masking_reports
        .iter()
        .map(|m| {
            json!({
                "track": m.id,
                "name": m.label,
                "survival_pct": round2(m.survival * 100.0),
                "masked_pct": round2(m.masked_pct),
                "effective_attenuation_db": round2(m.effective_attenuation_db),
                "unmasked_sones": round2(m.unmasked_sones),
                "partial_sones": round2(m.partial_sones),
                "top_masked_region": m.top_masked_region.map(|r| r.label()),
                "culprits": culprits_to_json(&m.culprits),
                "jnd_db": round2(m.jnd_db),
                "audibility_ratio": round2(m.audibility_ratio),
                "d_prime": round2(m.d_prime),
                "tier": m.tier.as_str(),
            })
        })
        .collect();

    let tonal_json = json!({
        "regions_vs_pink_db": {
            "sub": round2(tonal_report.region_offset_db[0]),
            "low_mid": round2(tonal_report.region_offset_db[1]),
            "mid": round2(tonal_report.region_offset_db[2]),
            "presence": round2(tonal_report.region_offset_db[3]),
            "air": round2(tonal_report.region_offset_db[4]),
        },
        "reference": "pink noise, not a genre target: hip-hop and electronic mixes sit well above it in sub and low-mid by design. Read these as context; judge a change with compare_moment/compare_branch.",
        "mud": {
            "band_hz": "150-500",
            "excess_db": round2(tonal_report.mud_excess_db),
            "crowding_stems": tonal_report.low_mid_crowding,
            "culprits": culprits_to_json(&tonal_report.mud_culprits),
        },
        "harshness": {
            "band_hz": "2000-6000",
            "excess_db": round2(tonal_report.harshness_excess_db),
            "culprits": culprits_to_json(&tonal_report.harshness_culprits),
        },
    });

    let pumping_json = json!({
        "max_gr_db": round2(pumping.max_gain_reduction_db),
        "mean_gr_db": round2(pumping.mean_gain_reduction_db),
        "pumping_depth_db": round2(pumping.pumping_depth_db),
        "dominant_rate_hz": pumping.dominant_rate_hz.map(round2),
        "jnd_db": round2(pumping.jnd_db),
        "audibility_ratio": round2(pumping.audibility_ratio),
        "d_prime": round2(pumping.d_prime),
        "tier": pumping.tier.as_str(),
    });

    let tuning_json: Vec<Value> = tuning_results
        .iter()
        .map(|t| {
            let r = &t.report;
            let survival = survival_by_track
                .get(t.track_id.as_str())
                .copied()
                .unwrap_or(1.0);
            let masked_in_mix = survival < 0.35;
            let mix_ratio = r.audibility_ratio * survival.clamp(0.15, 1.0);
            let mix_tier = AudibilityTier::from_ratio(mix_ratio);

            let mut worst: Vec<&NoteTuning> = r.notes.iter().collect();
            worst.sort_by(|a, b| b.total_cents.abs().total_cmp(&a.total_cents.abs()));
            let worst_json: Vec<Value> = worst
                .into_iter()
                .take(WORST_HITS_CAP)
                .map(note_tuning_to_json)
                .collect();

            let mut entry = json!({
                "track": t.track_id,
                "name": t.track_name,
                "ground_truth": t.ground_truth,
                "notes_measured": r.notes.len(),
                "notes_unpitched": r.unpitched_notes,
                "mean_cents": round2(r.mean_cents),
                "std_cents": round2(r.std_cents),
                "max_abs_cents": round2(r.max_abs_cents),
                "decomposition": {
                    "midi_detune_cents": round2(r.mean_midi_detune_cents),
                    "instrument_cents": round2(r.mean_instrument_cents),
                },
                "jnd_cents": round2(r.jnd_cents),
                "audibility_ratio": round2(r.audibility_ratio),
                "d_prime": round2(r.d_prime),
                "tier": r.tier.as_str(),
                "mix_survival_pct": round2(survival * 100.0),
                "masked_in_mix": masked_in_mix,
                "mix_audibility_ratio": round2(mix_ratio),
                "mix_tier": mix_tier.as_str(),
                "worst_notes": worst_json,
            });
            if opts.include_hits {
                let all_notes: Vec<Value> = r
                    .notes
                    .iter()
                    .take(HITS_CAP)
                    .map(note_tuning_to_json)
                    .collect();
                entry["notes"] = Value::Array(all_notes);
            }
            entry
        })
        .collect();

    let beating_json: Vec<Value> = beating
        .iter()
        .take(BEATING_CAP)
        .map(|b| {
            json!({
                "bar_beat": format_bar_beat(b.tick),
                "tick": b.tick,
                "a": b.label_a,
                "b": b.label_b,
                "relation": b.relation.as_str(),
                "delta_cents": round2(b.delta_cents),
                "beat_rate_hz": round2(b.beat_rate_hz),
                "overlap_ms": round2(b.overlap_ms),
                "jnd_cents": round2(b.jnd_cents),
                "audibility_ratio": round2(b.audibility_ratio),
                "d_prime": round2(b.d_prime),
                "tier": b.tier.as_str(),
            })
        })
        .collect();

    let per_track_stereo_json: Vec<Value> = per_track_stereo
        .iter()
        .map(|(id, name, st)| {
            json!({
                "track": id,
                "name": name,
                "correlation": round2(st.correlation),
                "width": round2(st.width),
                "lr_balance_db": round2(st.lr_balance_db),
                "mono_loss_db": round2(st.mono_loss_db),
                "phase_cancel_db": round2(st.phase_cancel_db),
                "audibility_ratio": round2(st.phase_audibility_ratio),
                "d_prime": round2(st.phase_d_prime),
                "tier": st.phase_tier.as_str(),
            })
        })
        .collect();

    let stereo_json = json!({
        "correlation": round2(mix_stereo.correlation),
        "width": round2(mix_stereo.width),
        "lr_balance_db": round2(mix_stereo.lr_balance_db),
        "mono_loss_db": round2(mix_stereo.mono_loss_db),
        "phase_cancel_db": round2(mix_stereo.phase_cancel_db),
        "phase_audibility_ratio": round2(mix_stereo.phase_audibility_ratio),
        "phase_d_prime": round2(mix_stereo.phase_d_prime),
        "phase_tier": mix_stereo.phase_tier.as_str(),
        "balance_audibility_ratio": round2(mix_stereo.balance_audibility_ratio),
        "balance_d_prime": round2(mix_stereo.balance_d_prime),
        "balance_tier": mix_stereo.balance_tier.as_str(),
        "low_end": {
            "cutoff_hz": round2(mix_stereo.low_end.cutoff_hz),
            "active": mix_stereo.low_end.active,
            "correlation": round2(mix_stereo.low_end.correlation),
            "width": round2(mix_stereo.low_end.width),
            "mono_loss_db": round2(mix_stereo.low_end.mono_loss_db),
            "audibility_ratio": round2(mix_stereo.low_end.audibility_ratio),
            "d_prime": round2(mix_stereo.low_end.d_prime),
            "tier": mix_stereo.low_end.tier.as_str(),
        },
        "per_track": per_track_stereo_json,
    });

    let artifacts_json = json!({
        "clipping": {
            "clipped_samples": mix_artifacts.clipping.clipped_samples,
            "clip_events": mix_artifacts.clipping.clip_events,
            "max_clip_run": mix_artifacts.clipping.max_clip_run,
            "true_peak_overshoot_db": round2(mix_artifacts.clipping.true_peak_overshoot_db),
            "audibility_ratio": round2(mix_artifacts.clipping.audibility_ratio),
            "d_prime": round2(mix_artifacts.clipping.d_prime),
            "tier": mix_artifacts.clipping.tier.as_str(),
            "culprits": clip_culprits
                .iter()
                .map(|(id, name, _, samples, tp)| json!({
                    "track": id,
                    "name": name,
                    "clipped_samples": samples,
                    "true_peak_overshoot_db": round2(*tp),
                }))
                .collect::<Vec<_>>(),
        },
        "dc_offset": {
            "linear": round4(mix_artifacts.dc_offset.linear),
            "db": mix_artifacts.dc_offset.db.map(round2),
            "jnd_linear": mix_artifacts.dc_offset.jnd_linear,
            "audibility_ratio": round2(mix_artifacts.dc_offset.audibility_ratio),
            "d_prime": round2(mix_artifacts.dc_offset.d_prime),
            "tier": mix_artifacts.dc_offset.tier.as_str(),
            "culprits": dc_culprits
                .iter()
                .map(|(id, name, dc)| json!({
                    "track": id,
                    "name": name,
                    "linear": round4(*dc),
                }))
                .collect::<Vec<_>>(),
        },
        "clicks": {
            "count": mix_artifacts.clicks.count,
            "max_amp": round4(mix_artifacts.clicks.max_amp),
            "jnd_amp": mix_artifacts.clicks.jnd_amp,
            "audibility_ratio": round2(mix_artifacts.clicks.audibility_ratio),
            "d_prime": round2(mix_artifacts.clicks.d_prime),
            "tier": mix_artifacts.clicks.tier.as_str(),
            "events": mix_artifacts
                .clicks
                .events
                .iter()
                .map(|e| json!({
                    "time_sec": round3(e.time_sec),
                    "amp": round4(e.amp),
                    "crest": round2(e.crest),
                    "channel": e.channel,
                }))
                .collect::<Vec<_>>(),
            "culprits": click_culprits
                .iter()
                .map(|(id, name, count, amp)| json!({
                    "track": id,
                    "name": name,
                    "count": count,
                    "max_amp": round4(*amp),
                }))
                .collect::<Vec<_>>(),
        },
    });

    let mut track_snapshots: BTreeMap<String, TrackSnapshot> = BTreeMap::new();
    for (idx, track) in render.tracks.iter().enumerate() {
        if !selected_set.contains(track.id.as_str()) {
            continue;
        }
        let stem = stems.tracks.get(idx).map(Vec::as_slice).unwrap_or(&[]);
        let lufs = opt_db(lufs_integrated_stereo(stem, HEAR_RATE));
        let (sones, _) = track_sones.get(&track.id).copied().unwrap_or((0.0, 0.0));
        let mask_entry = masking_reports.iter().find(|m| m.id == track.id);
        let survival_pct = mask_entry.map(|m| 100.0 * m.survival);
        let masking_attenuation_db = mask_entry.map(|m| m.effective_attenuation_db);
        let top_culprit = mask_entry
            .and_then(|m| m.culprits.first())
            .map(|c| c.label.clone());
        // Aggregate timing offset for this track (worst-offset voice if multi-pad kit).
        let timing_offset_ms = voice_results
            .iter()
            .filter(|v| v.track_id == track.id && v.report.judged)
            .max_by(|a, b| {
                a.report
                    .mean_offset_ms
                    .abs()
                    .total_cmp(&b.report.mean_offset_ms.abs())
            })
            .map(|v| v.report.mean_offset_ms);
        let tuning_cents = tuning_results
            .iter()
            .find(|t| t.track_id == track.id && !t.report.notes.is_empty())
            .map(|t| t.report.mean_cents);

        track_snapshots.insert(
            track.id.clone(),
            TrackSnapshot {
                name: track.name.clone(),
                lufs,
                sones,
                survival_pct,
                masking_attenuation_db,
                top_culprit,
                timing_offset_ms,
                tuning_cents,
            },
        );
    }

    let report = json!({
        "summary": summary,
        "range": { "start": start, "end": end },
        "tempo_bpm": round2(tempo_bpm),
        "sample_rate": HEAR_RATE,
        "calibration": {
            "timing_jnd_ms": round2(jnd_ms),
            "ref_ioi_ms": round2(ref_ioi_ms),
            "pulse_anchor_ms": round2(pulse_anchor_ms),
            "spl_at_0dbfs": NOMINAL_SPL_AT_0DBFS,
            "masking_jnd_db": MASKING_JND_DB,
            "buried_db": BURIED_DB,
            "tonal_jnd_db": TONAL_EXCESS_JND_DB,
            "pumping_jnd_db": PUMPING_JND_DB,
            "tuning_jnd_cents": TUNING_JND_CENTS,
            "unison_beating_jnd_cents": UNISON_BEATING_JND_CENTS,
            "phase_cancel_jnd_db": PHASE_CANCEL_JND_DB,
            "low_end_mono_jnd_db": LOW_END_MONO_JND_DB,
            "stereo_balance_jnd_db": STEREO_BALANCE_JND_DB,
            "dc_offset_jnd": DC_OFFSET_JND,
            "click_jnd_amp": CLICK_JND_AMP,
            "level_diff_jnd_db": LEVEL_DIFF_JND_DB,
            "spectral_diff_jnd_db": SPECTRAL_DIFF_JND_DB,
            "basis": "Friberg & Sundberg (1995) timing; Moore-Glasberg / ISO 532-2 loudness & masking; Toole & Olive (1988) EQ; Viemeister (1979) pumping; Wier/Vurma tuning & unison beating; mono/phase & artifact JNDs; Jesteadt (1977) level diff",
            "provisional": true,
        },
        "loudness": {
            "mix_lufs": mix_lufs.map(round2),
            "mix_lra_lu": mix_lra,
            "mix_true_peak_db": mix_tp.map(round2),
            "pre_master_peak_db": pre_tp.map(round2),
            "master_limiter_reduction_db": limiter_gr_db,
            "mix_sones": round2(mix_rep.mean_active_sones),
            "mix_phons": round2(mix_rep.mean_active_phons),
            "pumping": pumping_json,
            "per_track": per_track_loudness,
        },
        "masking": masking_json,
        "tonal_balance": tonal_json,
        "timing": timing_json,
        "flams": flams_json,
        "tuning": tuning_json,
        "unison_beating": beating_json,
        "stereo": stereo_json,
        "artifacts": artifacts_json,
    });
    let mut report = report;
    if !opts.include_hits {
        compact_report(&mut report);
    }

    Ok(HearSnapshot {
        report,
        range: TickRange { start, end },
        tempo_bpm,
        master: stems.master,
        mix_sones: mix_rep.mean_active_sones,
        mix_lra_lu: mix_lra,
        pumping,
        stereo: mix_stereo,
        artifacts: mix_artifacts,
        tracks: track_snapshots,
    })
}

fn build_diff_report(
    before: &HearSnapshot,
    after: &HearSnapshot,
    audio_diff: &AudioDiffReport,
    baseline: &CompareTarget<'_>,
) -> (Value, String) {
    let mut per_track_json = Vec::new();
    let mut collateral_json = Vec::new();
    let mut max_collateral_ratio = 0.0f64;
    let mut collateral_notes: Vec<String> = Vec::new();
    let mut notable_track_notes: Vec<String> = Vec::new();

    // Tracks present in `after` (kept or added).
    for (id, a) in &after.tracks {
        if let Some(b) = before.tracks.get(id) {
            let level_delta_db = match (b.lufs, a.lufs) {
                (Some(bl), Some(al)) => Some(al - bl),
                _ => None,
            };
            let sones_delta = a.sones - b.sones;
            let survival_delta_pct = match (b.survival_pct, a.survival_pct) {
                (Some(bs), Some(as_)) => Some(as_ - bs),
                _ => None,
            };
            let masking_atten_delta_db = match (b.masking_attenuation_db, a.masking_attenuation_db)
            {
                (Some(bm), Some(am)) => Some(am - bm),
                _ => None,
            };
            let timing_delta_ms = match (b.timing_offset_ms, a.timing_offset_ms) {
                (Some(bt), Some(at)) => Some(at - bt),
                _ => None,
            };
            let tuning_delta_cents = match (b.tuning_cents, a.tuning_cents) {
                (Some(bc), Some(ac)) => Some(ac - bc),
                _ => None,
            };

            if let (Some(surv_d), Some(atten_d)) = (survival_delta_pct, masking_atten_delta_db) {
                // Only flag as *collateral* masking when the track wasn't itself
                // turned down (> 1 dB) by the edit.
                let track_turned_down = level_delta_db.is_some_and(|d| d < -1.0);
                if !track_turned_down && surv_d <= -5.0 && atten_d >= 1.0 {
                    let ratio = atten_d / MASKING_JND_DB;
                    max_collateral_ratio = max_collateral_ratio.max(ratio);
                    let tier = AudibilityTier::from_ratio(ratio);
                    let culprit = a.top_culprit.as_deref().unwrap_or("mix");
                    let detail = format!(
                        "{} survival dropped {:.1}% ({:+.1} dB masking, led by {})",
                        a.name, surv_d, atten_d, culprit
                    );
                    collateral_notes.push(detail.clone());
                    collateral_json.push(json!({
                        "kind": "masking",
                        "track": id,
                        "target": a.name,
                        "survival_delta_pct": round2(surv_d),
                        "masking_attenuation_delta_db": round2(atten_d),
                        "culprit": a.top_culprit,
                        "audibility_ratio": round2(ratio),
                        "tier": tier.as_str(),
                        "detail": detail,
                    }));
                } else if surv_d >= 5.0 && atten_d <= -1.0 {
                    notable_track_notes.push(format!("{} survival {:+.1}%", a.name, surv_d));
                }
            }

            per_track_json.push(json!({
                "track": id,
                "name": a.name,
                "status": "kept",
                "level_delta_db": level_delta_db.map(round2),
                "sones_delta": round2(sones_delta),
                "survival_delta_pct": survival_delta_pct.map(round2),
                "masking_attenuation_delta_db": masking_atten_delta_db.map(round2),
                "timing_delta_ms": timing_delta_ms.map(round2),
                "tuning_delta_cents": tuning_delta_cents.map(round2),
            }));
        } else {
            notable_track_notes.push(format!("added {}", a.name));
            per_track_json.push(json!({
                "track": id,
                "name": a.name,
                "status": "added",
                "level_delta_db": Value::Null,
                "sones_delta": round2(a.sones),
                "survival_delta_pct": a.survival_pct.map(round2),
                "masking_attenuation_delta_db": Value::Null,
                "timing_delta_ms": Value::Null,
                "tuning_delta_cents": Value::Null,
            }));
        }
    }
    // Tracks removed since `before`.
    for (id, b) in &before.tracks {
        if !after.tracks.contains_key(id) {
            notable_track_notes.push(format!("removed {}", b.name));
            per_track_json.push(json!({
                "track": id,
                "name": b.name,
                "status": "removed",
                "level_delta_db": Value::Null,
                "sones_delta": round2(-b.sones),
                "survival_delta_pct": Value::Null,
                "masking_attenuation_delta_db": Value::Null,
                "timing_delta_ms": Value::Null,
                "tuning_delta_cents": Value::Null,
            }));
        }
    }

    // Collateral: master-limiter pumping regression.
    let pumping_delta_db = after.pumping.pumping_depth_db - before.pumping.pumping_depth_db;
    if pumping_delta_db >= 0.75 && after.pumping.audibility_ratio >= 1.0 {
        let ratio = (pumping_delta_db / PUMPING_JND_DB).max(after.pumping.audibility_ratio);
        max_collateral_ratio = max_collateral_ratio.max(ratio);
        let tier = AudibilityTier::from_ratio(ratio);
        let rate_str = after
            .pumping
            .dominant_rate_hz
            .map(|hz| format!(" at {hz:.1} Hz"))
            .unwrap_or_default();
        let detail = format!(
            "master limiter pumping increased {:+.1} dB (now {:.1} dB{rate_str})",
            pumping_delta_db, after.pumping.pumping_depth_db
        );
        collateral_notes.push(detail.clone());
        collateral_json.push(json!({
            "kind": "pumping",
            "target": "master",
            "delta_db": round2(pumping_delta_db),
            "audibility_ratio": round2(ratio),
            "tier": tier.as_str(),
            "detail": detail,
        }));
    }

    // Collateral: new or worsened digital clipping.
    if after.artifacts.clipping.audibility_ratio >= 1.0
        && after.artifacts.clipping.audibility_ratio
            > before.artifacts.clipping.audibility_ratio + 0.5
    {
        let ratio = after.artifacts.clipping.audibility_ratio;
        max_collateral_ratio = max_collateral_ratio.max(ratio);
        let detail = format!(
            "new clipping ({} clipped samples, +{:.2} dBTP overshoot)",
            after.artifacts.clipping.clipped_samples,
            after.artifacts.clipping.true_peak_overshoot_db
        );
        collateral_notes.push(detail.clone());
        collateral_json.push(json!({
            "kind": "clipping",
            "target": "master",
            "clipped_samples_delta": after.artifacts.clipping.clipped_samples as i64
                - before.artifacts.clipping.clipped_samples as i64,
            "audibility_ratio": round2(ratio),
            "tier": after.artifacts.clipping.tier.as_str(),
            "detail": detail,
        }));
    }

    // Collateral: new or worsened DC offset.
    if after.artifacts.dc_offset.audibility_ratio >= 1.0
        && after.artifacts.dc_offset.audibility_ratio
            > before.artifacts.dc_offset.audibility_ratio + 0.5
    {
        let ratio = after.artifacts.dc_offset.audibility_ratio;
        max_collateral_ratio = max_collateral_ratio.max(ratio);
        let detail = format!(
            "new DC offset ({:.4} linear)",
            after.artifacts.dc_offset.linear
        );
        collateral_notes.push(detail.clone());
        collateral_json.push(json!({
            "kind": "dc_offset",
            "target": "master",
            "linear_delta": round4(after.artifacts.dc_offset.linear - before.artifacts.dc_offset.linear),
            "audibility_ratio": round2(ratio),
            "tier": after.artifacts.dc_offset.tier.as_str(),
            "detail": detail,
        }));
    }

    // Collateral: new clicks/discontinuities.
    if after.artifacts.clicks.audibility_ratio >= 1.0
        && after.artifacts.clicks.count > before.artifacts.clicks.count
    {
        let ratio = after.artifacts.clicks.audibility_ratio;
        max_collateral_ratio = max_collateral_ratio.max(ratio);
        let added = after.artifacts.clicks.count - before.artifacts.clicks.count;
        let detail = format!(
            "new click/glitch artifact (+{added} events, peak {:.3})",
            after.artifacts.clicks.max_amp
        );
        collateral_notes.push(detail.clone());
        collateral_json.push(json!({
            "kind": "clicks",
            "target": "master",
            "count_delta": added,
            "audibility_ratio": round2(ratio),
            "tier": after.artifacts.clicks.tier.as_str(),
            "detail": detail,
        }));
    }

    // Collateral: phase cancellation or low-end mono collapse regression.
    let phase_delta = after.stereo.phase_cancel_db - before.stereo.phase_cancel_db;
    if phase_delta >= 1.0 && after.stereo.phase_audibility_ratio >= 1.0 {
        let ratio = after.stereo.phase_audibility_ratio;
        max_collateral_ratio = max_collateral_ratio.max(ratio);
        let detail = format!(
            "mono phase cancellation worsened {:+.1} dB (now {:.1} dB)",
            phase_delta, after.stereo.phase_cancel_db
        );
        collateral_notes.push(detail.clone());
        collateral_json.push(json!({
            "kind": "phase_cancellation",
            "target": "master",
            "delta_db": round2(phase_delta),
            "audibility_ratio": round2(ratio),
            "tier": after.stereo.phase_tier.as_str(),
            "detail": detail,
        }));
    }
    let low_mono_delta = after.stereo.low_end.mono_loss_db - before.stereo.low_end.mono_loss_db;
    if after.stereo.low_end.active
        && low_mono_delta >= 1.0
        && after.stereo.low_end.audibility_ratio >= 1.0
    {
        let ratio = after.stereo.low_end.audibility_ratio;
        max_collateral_ratio = max_collateral_ratio.max(ratio);
        let detail = format!(
            "low-end (<150 Hz) mono loss worsened {:+.1} dB (now {:.1} dB)",
            low_mono_delta, after.stereo.low_end.mono_loss_db
        );
        collateral_notes.push(detail.clone());
        collateral_json.push(json!({
            "kind": "low_end_mono",
            "target": "master",
            "delta_db": round2(low_mono_delta),
            "audibility_ratio": round2(ratio),
            "tier": after.stereo.low_end.tier.as_str(),
            "detail": detail,
        }));
    }

    let overall_ratio = audio_diff
        .overall_audibility_ratio
        .max(max_collateral_ratio);
    let overall_d_prime = ratio_to_d_prime(overall_ratio);
    let overall_tier = AudibilityTier::from_ratio(overall_ratio);
    let audible = overall_ratio >= 1.0;

    let baseline_label = match (baseline.moment, baseline.branch) {
        (Some(m), _) => format!("moment {m}"),
        (_, Some(b)) => format!("branch {b}"),
        _ => "baseline".to_string(),
    };

    let mut highlights = Vec::new();
    if audio_diff.level_audibility_ratio >= 0.5 {
        highlights.push(format!("level {:+.1} dB", audio_diff.level_delta_db));
    }
    if audio_diff.spectral_audibility_ratio >= 0.5 {
        if let Some(reg) = audio_diff.top_changed_region {
            highlights.push(format!(
                "{} {:+.1} dB (loudness-matched)",
                reg.as_str(),
                audio_diff.max_region_delta_db
            ));
        } else {
            highlights.push(format!(
                "ERB spectral RMS {:.1} dB",
                audio_diff.erb_rms_diff_db
            ));
        }
    }
    if audio_diff.diff_audibility_ratio >= 0.5 && highlights.is_empty() {
        highlights.push(format!(
            "localized loudness diff {:.1}% (p95)",
            audio_diff.diff_p95_pct
        ));
    }
    for n in notable_track_notes.iter().take(2) {
        highlights.push(n.clone());
    }

    let mut summary = if !audible || highlights.is_empty() {
        format!(
            "Diff vs {baseline_label}: {} change (ratio {:.2}, d'={:.2}).",
            overall_tier.as_str(),
            overall_ratio,
            overall_d_prime
        )
    } else {
        format!(
            "Diff vs {baseline_label}: {} change (ratio {:.2}, d'={:.2}; {}).",
            overall_tier.as_str(),
            overall_ratio,
            overall_d_prime,
            highlights.join(", ")
        )
    };
    if !collateral_notes.is_empty() {
        summary.push_str(&format!(
            " Collateral: {}.",
            collateral_notes
                .iter()
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .join("; ")
        ));
    }

    let mut regions_map = serde_json::Map::new();
    for (i, reg) in FreqRegion::ALL.iter().enumerate() {
        regions_map.insert(
            reg.as_str().to_string(),
            json!(round2(audio_diff.region_deltas_db[i])),
        );
    }

    let mix_lra_delta_lu = match (before.mix_lra_lu, after.mix_lra_lu) {
        (Some(b), Some(a)) => Some(round2(a - b)),
        _ => None,
    };

    let diff_json = json!({
        "summary": summary,
        "baseline": {
            "moment": baseline.moment,
            "branch": baseline.branch,
            "range": { "start": before.range.start, "end": before.range.end },
            "tempo_bpm": round2(before.tempo_bpm),
            "tempo_delta_bpm": round2(after.tempo_bpm - before.tempo_bpm),
        },
        "verdict": {
            "audible": audible,
            "audibility_ratio": round2(overall_ratio),
            "d_prime": round2(overall_d_prime),
            "tier": overall_tier.as_str(),
        },
        "loudness": {
            "before_lufs": audio_diff.before_lufs.map(round2),
            "after_lufs": audio_diff.after_lufs.map(round2),
            "level_delta_db": round2(audio_diff.level_delta_db),
            "level_audibility_ratio": round2(audio_diff.level_audibility_ratio),
            "level_d_prime": round2(audio_diff.level_d_prime),
            "level_tier": audio_diff.level_tier.as_str(),
            "mix_sones_delta": round2(after.mix_sones - before.mix_sones),
            "mix_lra_delta_lu": mix_lra_delta_lu,
            "pumping_delta_db": round2(pumping_delta_db),
        },
        "spectral": {
            "loudness_match_gain_db": round2(audio_diff.loudness_match_gain_db),
            "erb_rms_diff_db": round2(audio_diff.erb_rms_diff_db),
            "max_region_delta_db": round2(audio_diff.max_region_delta_db),
            "top_changed_region": audio_diff.top_changed_region.map(|r| r.as_str()),
            "regions_delta_db": regions_map,
            "audibility_ratio": round2(audio_diff.spectral_audibility_ratio),
            "d_prime": round2(audio_diff.spectral_d_prime),
            "tier": audio_diff.spectral_tier.as_str(),
        },
        "residual": {
            "mean_sones": round2(audio_diff.diff_mean_sones),
            "mean_pct": round2(audio_diff.diff_mean_pct),
            "p95_pct": round2(audio_diff.diff_p95_pct),
            "audibility_ratio": round2(audio_diff.diff_audibility_ratio),
            "d_prime": round2(audio_diff.diff_d_prime),
            "tier": audio_diff.diff_tier.as_str(),
        },
        "per_track": per_track_json,
        "collateral": collateral_json,
    });

    (diff_json, summary)
}

struct VoiceTimingEntry {
    track_id: String,
    track_name: String,
    label: String,
    pad_key: Option<u8>,
    pad_name: Option<String>,
    ground_truth: &'static str,
    report: TimingReport,
}

struct TrackTuningEntry {
    track_id: String,
    track_name: String,
    ground_truth: &'static str,
    report: TuningReport,
}

fn culprits_to_json(cs: &[MaskingCulprit]) -> Vec<Value> {
    cs.iter()
        .map(|c| {
            json!({
                "id": c.id,
                "label": c.label,
                "share_pct": round2(c.share_pct),
            })
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn build_summary(
    voices: &[VoiceTimingEntry],
    flams: &[rdaw_analysis::FlamEvent],
    masking: &[TrackMasking],
    pumping: &PumpingReport,
    tuning: &[TrackTuningEntry],
    beating: &[UnisonBeatingEvent],
    stereo: &StereoReport,
    artifacts: &ArtifactReport,
    survival_by_track: &HashMap<&str, f64>,
    mix_lufs: Option<f64>,
    limiter_gr_db: Option<f64>,
) -> String {
    let mut notes = Vec::new();
    for v in voices {
        if v.report.tier != AudibilityTier::Imperceptible && !v.report.hits.is_empty() {
            let dir = if v.report.mean_offset_ms >= 0.0 {
                "late"
            } else {
                "early"
            };
            let cause = if v.report.mean_midi_ms.abs() >= v.report.mean_acoustic_ms.abs() {
                "MIDI placement"
            } else if v.report.mean_physical_lag_ms.abs() >= 0.5 * v.report.mean_acoustic_ms.abs() {
                "sample pre-silence or FX latency"
            } else {
                "slow acoustic attack"
            };
            notes.push(format!(
                "{} is {:+.1} ms {} ({}, {:.1}× JND, {}, via {})",
                v.label,
                v.report.mean_offset_ms,
                dir,
                v.report.tier.as_str(),
                v.report.audibility_ratio,
                v.report.pattern.as_str(),
                cause,
            ));
        }
    }
    if let Some(top_flam) = flams.first() {
        if top_flam.tier != AudibilityTier::Imperceptible {
            notes.push(format!(
                "flam between {} and {} at {} ({:+.1} ms, {})",
                top_flam.label_a,
                top_flam.label_b,
                format_bar_beat(top_flam.tick),
                top_flam.delta_ms,
                top_flam.tier.as_str(),
            ));
        }
    }
    for m in masking.iter().take(2) {
        if matches!(m.tier, AudibilityTier::Clear | AudibilityTier::Obvious) {
            let reg = m
                .top_masked_region
                .map(|r| r.label())
                .unwrap_or("broadband");
            let culprit = m
                .culprits
                .first()
                .map(|c| format!("{} ({:.0}%)", c.label, c.share_pct))
                .unwrap_or_else(|| "mix".to_string());
            notes.push(format!(
                "{} is {:.0}% masked ({:.1} dB, {}) in {} by {}",
                m.label,
                m.masked_pct,
                m.effective_attenuation_db,
                m.tier.as_str(),
                reg,
                culprit
            ));
        }
    }
    // Mud/harshness stay out of the summary: they are measured against pink
    // noise, not a genre target, and hip-hop sits far above pink in the lows.
    if matches!(
        pumping.tier,
        AudibilityTier::Clear | AudibilityTier::Obvious
    ) {
        let rate_str = pumping
            .dominant_rate_hz
            .map(|r| format!(" @ {r:.1} Hz"))
            .unwrap_or_default();
        notes.push(format!(
            "master limiter pumping {:.1} dB{rate_str} ({})",
            pumping.pumping_depth_db,
            pumping.tier.as_str(),
        ));
    }
    for t in tuning.iter().take(2) {
        if matches!(
            t.report.tier,
            AudibilityTier::Clear | AudibilityTier::Obvious
        ) {
            let dir = if t.report.mean_cents >= 0.0 {
                "sharp"
            } else {
                "flat"
            };
            let cause =
                if t.report.mean_midi_detune_cents.abs() >= t.report.mean_instrument_cents.abs() {
                    "MIDI detune"
                } else {
                    "instrument/sample tuning"
                };
            let masked_note = if survival_by_track
                .get(t.track_id.as_str())
                .copied()
                .unwrap_or(1.0)
                < 0.35
            {
                ", masked in mix"
            } else {
                ""
            };
            notes.push(format!(
                "{} is {:+.1} cents {} ({}, {:.1}× JND, via {}{})",
                t.track_name,
                t.report.mean_cents,
                dir,
                t.report.tier.as_str(),
                t.report.audibility_ratio,
                cause,
                masked_note,
            ));
        }
    }
    if let Some(top_beat) = beating.first() {
        if matches!(
            top_beat.tier,
            AudibilityTier::Clear | AudibilityTier::Obvious
        ) {
            notes.push(format!(
                "{} beating between {} and {} at {} ({:.1} cents, {:.1} Hz, {})",
                top_beat.relation.as_str(),
                top_beat.label_a,
                top_beat.label_b,
                format_bar_beat(top_beat.tick),
                top_beat.delta_cents,
                top_beat.beat_rate_hz,
                top_beat.tier.as_str(),
            ));
        }
    }
    if matches!(
        stereo.phase_tier,
        AudibilityTier::Clear | AudibilityTier::Obvious
    ) {
        notes.push(format!(
            "mix phase cancellation {:.1} dB in mono (r={:+.2}, {})",
            stereo.phase_cancel_db,
            stereo.correlation,
            stereo.phase_tier.as_str(),
        ));
    }
    if stereo.low_end.active
        && matches!(
            stereo.low_end.tier,
            AudibilityTier::Clear | AudibilityTier::Obvious
        )
    {
        notes.push(format!(
            "low-end (<{:.0} Hz) loses {:.1} dB in mono (r={:+.2}, {})",
            stereo.low_end.cutoff_hz,
            stereo.low_end.mono_loss_db,
            stereo.low_end.correlation,
            stereo.low_end.tier.as_str(),
        ));
    }
    if matches!(
        stereo.balance_tier,
        AudibilityTier::Clear | AudibilityTier::Obvious
    ) {
        let side = if stereo.lr_balance_db >= 0.0 {
            "right"
        } else {
            "left"
        };
        notes.push(format!(
            "mix stereo balance leans {:+.1} dB {} ({})",
            stereo.lr_balance_db,
            side,
            stereo.balance_tier.as_str(),
        ));
    }
    if matches!(
        artifacts.clipping.tier,
        AudibilityTier::Clear | AudibilityTier::Obvious
    ) {
        notes.push(format!(
            "digital clipping ({} samples, max run {}, {:+.1} dBTP, {})",
            artifacts.clipping.clipped_samples,
            artifacts.clipping.max_clip_run,
            artifacts.clipping.true_peak_overshoot_db,
            artifacts.clipping.tier.as_str(),
        ));
    }
    if matches!(
        artifacts.dc_offset.tier,
        AudibilityTier::Clear | AudibilityTier::Obvious
    ) {
        let db_str = artifacts
            .dc_offset
            .db
            .map(|d| format!(" ({d:.1} dBFS)"))
            .unwrap_or_default();
        notes.push(format!(
            "DC offset {:.3}{db_str} ({})",
            artifacts.dc_offset.linear,
            artifacts.dc_offset.tier.as_str(),
        ));
    }
    if matches!(
        artifacts.clicks.tier,
        AudibilityTier::Clear | AudibilityTier::Obvious
    ) {
        notes.push(format!(
            "{} click/discontinuity event(s) (max amp {:.2}, {})",
            artifacts.clicks.count,
            artifacts.clicks.max_amp,
            artifacts.clicks.tier.as_str(),
        ));
    }
    let level_note = match (mix_lufs, limiter_gr_db) {
        (Some(l), Some(gr)) if gr >= 1.0 => {
            format!("Mix {l:.1} LUFS (master limiter trimming {gr:.1} dB)")
        }
        (Some(l), _) => format!("Mix {l:.1} LUFS"),
        (None, _) => "Mix is silent".to_string(),
    };
    if notes.is_empty() {
        format!(
            "No timing, masking, tonal, pumping, tuning, stereo, or artifact issues above human threshold. {level_note}."
        )
    } else {
        format!("{}. {level_note}.", notes.join("; "))
    }
}

fn is_percussion_kit(track: &Track) -> bool {
    matches!(
        &track.kind,
        TrackKind::Instrument {
            instrument: Instrument::Sampler {
                mode: SamplerMode::Kit { .. },
                ..
            } | Instrument::Gm {
                percussion: true,
                ..
            } | Instrument::Slicer { .. }
        }
    )
}

fn has_audio_clips(track: &Track) -> bool {
    track
        .clips
        .iter()
        .any(|c| matches!(c, Clip::AudioClip { muted: false, .. }))
}

fn pad_display_name(track: &Track, key: u8) -> String {
    match key {
        36 => return "Kick".to_string(),
        37 => return "Rim".to_string(),
        38 => return "Snare".to_string(),
        39 => return "Clap".to_string(),
        42 => return "Closed Hat".to_string(),
        45 => return "Tom".to_string(),
        46 => return "Open Hat".to_string(),
        49 => return "Crash".to_string(),
        70 => return "Shaker".to_string(),
        _ => {}
    }
    if let TrackKind::Instrument {
        instrument:
            Instrument::Sampler {
                mode: SamplerMode::Kit { pads },
                ..
            },
    } = &track.kind
    {
        if let Some(pad) = pads.iter().find(|p| p.key == key) {
            if !pad.sample.is_empty() {
                return pad.sample.clone();
            }
        }
    }
    format!("Key {key}")
}

/// Extract expected hits grouped by MIDI key for a track's active pattern clips.
fn extract_pattern_hits_by_key(
    project: &Project,
    track: &Track,
    range_start: u64,
    range_end: u64,
    start_frame: u64,
    samples_per_tick: f64,
    ms_per_tick: f64,
) -> BTreeMap<u8, Vec<ExpectedHit>> {
    let mut by_key: BTreeMap<u8, Vec<ExpectedHit>> = BTreeMap::new();
    let rate_f = f64::from(HEAR_RATE);

    for clip in &track.clips {
        let Clip::PatternClip {
            slot,
            start: clip_start,
            len,
            offset,
            muted,
            ..
        } = clip
        else {
            continue;
        };
        if *muted || *len == 0 {
            continue;
        }
        let Some(slot_obj) = project.slots.get(slot) else {
            continue;
        };
        let Some(pat_id) = slot_obj.variants.get(slot_obj.active) else {
            continue;
        };
        let Some(pattern) = project.patterns.get(pat_id) else {
            continue;
        };
        if pattern.length_ticks == 0 {
            continue;
        }
        let swing_d = if pattern.swing.is_finite() {
            pattern.swing.clamp(0.0, 1.0) * 80.0
        } else {
            0.0
        };
        let offset = offset % pattern.length_ticks;
        let span_end = offset.saturating_add(*len);

        for rep in 0..span_end.div_ceil(pattern.length_ticks) {
            let rep_base = rep.saturating_mul(pattern.length_ticks);
            for note in &pattern.notes {
                if note.start >= pattern.length_ticks || note.vel <= 0.0 {
                    continue;
                }
                let pos = rep_base as f64 + swing_warp(note.start, swing_d);
                if pos < offset as f64 || pos >= span_end as f64 {
                    continue;
                }
                let tick_f = *clip_start as f64 + pos - offset as f64;
                let abs_tick = tick_f.round() as u64;
                if abs_tick < range_start || abs_tick >= range_end {
                    continue;
                }

                let step_tick =
                    if note.start.is_multiple_of(160) && !note.start.is_multiple_of(STEP_TICKS) {
                        note.start
                    } else {
                        ((note.start + STEP_TICKS / 2) / STEP_TICKS) * STEP_TICKS
                    };
                let swung_grid = swing_warp(step_tick, swing_d);
                let swing_ms = (swung_grid - step_tick as f64) * ms_per_tick;
                let grid_pos = rep_base as f64 + swung_grid;
                let grid_tick_f = *clip_start as f64 + grid_pos - offset as f64;

                let event_frame = (tick_f * samples_per_tick).round();
                let grid_frame = (grid_tick_f * samples_per_tick).round();
                let event_sec = (event_frame - start_frame as f64) / rate_f;
                let grid_sec = (grid_frame - start_frame as f64) / rate_f;
                if event_sec < 0.0 || grid_sec < -0.05 {
                    continue;
                }
                by_key.entry(note.key).or_default().push(ExpectedHit {
                    event_sec,
                    grid_sec,
                    swing_ms,
                    tick: abs_tick,
                });
            }
        }
    }

    for hits in by_key.values_mut() {
        hits.sort_by(|a, b| a.event_sec.total_cmp(&b.event_sec));
    }
    by_key
}

fn extract_melodic_hits(
    project: &Project,
    track: &Track,
    range_start: u64,
    range_end: u64,
    start_frame: u64,
    samples_per_tick: f64,
    ms_per_tick: f64,
) -> Vec<ExpectedHit> {
    let by_key = extract_pattern_hits_by_key(
        project,
        track,
        range_start,
        range_end,
        start_frame,
        samples_per_tick,
        ms_per_tick,
    );
    let mut all: Vec<ExpectedHit> = by_key.into_values().flatten().collect();
    all.sort_by(|a, b| a.event_sec.total_cmp(&b.event_sec));
    let mut dedup: Vec<ExpectedHit> = Vec::with_capacity(all.len());
    for h in all {
        if dedup
            .last()
            .is_some_and(|prev| (h.event_sec - prev.event_sec).abs() < 0.002)
        {
            continue;
        }
        dedup.push(h);
    }
    dedup
}

#[allow(clippy::too_many_arguments)]
fn render_isolated_pad_mono<F>(
    project: &Project,
    track_id: &str,
    pad_key: u8,
    start: u64,
    frames: usize,
    audio: &AudioBuffers,
    attach_plugins: &mut F,
) -> Vec<f32>
where
    F: FnMut(&Project, &mut EngineProject),
{
    // Only the target track: muted tracks would still be synthesized.
    let mut iso = project.clone();
    iso.tracks.retain(|t| t.id == track_id);
    for t in &mut iso.tracks {
        t.mute = false;
        t.solo = false;
    }
    let mut used_patterns: BTreeSet<String> = BTreeSet::new();
    if let Some(track) = iso.tracks.first() {
        for clip in &track.clips {
            if let Clip::PatternClip { slot, .. } = clip {
                if let Some(s) = iso.slots.get(slot) {
                    if let Some(pid) = s.variants.get(s.active) {
                        used_patterns.insert(pid.clone());
                    }
                }
            }
        }
    }
    for pid in used_patterns {
        if let Some(pat) = iso.patterns.get_mut(&pid) {
            pat.notes.retain(|n| n.key == pad_key);
        }
    }

    let mut ep = compile_with_audio(&iso, HEAR_RATE, audio);
    attach_plugins(&iso, &mut ep);
    let stems = render_offline_stems(
        &ep,
        HEAR_RATE,
        start,
        frames,
        BLOCK_FRAMES,
        &|b| b == 0,
        false,
    );
    let stem_lr = stems.tracks.first().map(Vec::as_slice).unwrap_or(&[]);
    stereo_to_mono(stem_lr)
}

fn analyze_audio_clip_timing(
    mono: &[f32],
    rate: u32,
    range_start: u64,
    tempo_bpm: f64,
    jnd_ms: f64,
) -> TimingReport {
    let detected = onsets(mono, rate, 0.45);
    let bank = GammatoneBank::new(rate);
    let step_sec = 60.0 / (tempo_bpm * 4.0);
    let start_sec_origin = range_start as f64 * 60.0 / (tempo_bpm * f64::from(PPQ));
    let mut hits = Vec::new();
    for t in detected.into_iter().take(HITS_CAP) {
        let Some((phys, pat)) = bank.measure_hit(mono, t, 0.025, 0.035) else {
            continue;
        };
        let abs_sec = start_sec_origin + pat;
        let nearest_step = (abs_sec / step_sec).round();
        let grid_sec = nearest_step * step_sec - start_sec_origin;
        let offset_ms = (pat - grid_sec) * 1000.0;
        let tick = ((start_sec_origin + pat) * tempo_bpm * f64::from(PPQ) / 60.0)
            .round()
            .max(0.0) as u64;
        hits.push(HitTiming {
            tick,
            grid_sec,
            event_sec: grid_sec,
            physical_sec: phys,
            pat_sec: pat,
            midi_offset_ms: 0.0,
            swing_ms: 0.0,
            physical_lag_ms: (phys - grid_sec) * 1000.0,
            acoustic_attack_ms: offset_ms,
            total_offset_ms: offset_ms,
        });
    }
    if hits.is_empty() {
        return analyze_stem_timing(mono, rate, &[], jnd_ms / 0.025);
    }
    let n = hits.len() as f64;
    let mean_offset_ms = hits.iter().map(|h| h.total_offset_ms).sum::<f64>() / n;
    let var = hits
        .iter()
        .map(|h| (h.total_offset_ms - mean_offset_ms).powi(2))
        .sum::<f64>()
        / n;
    let std_ms = var.sqrt();
    let max_abs_offset_ms = hits
        .iter()
        .map(|h| h.total_offset_ms.abs())
        .fold(0.0f64, f64::max);
    let rms_offset_ms = (mean_offset_ms * mean_offset_ms + var).sqrt();
    let audibility_ratio = rms_offset_ms / jnd_ms.max(1e-6);
    let d_prime = ratio_to_d_prime(audibility_ratio);
    let tier = AudibilityTier::from_ratio(audibility_ratio);
    let pattern = if mean_offset_ms.abs() < 0.5 * jnd_ms && std_ms < 0.5 * jnd_ms {
        rdaw_analysis::TimingPattern::Tight
    } else if mean_offset_ms.abs() >= 0.5 * jnd_ms && std_ms <= 0.5 * mean_offset_ms.abs() {
        rdaw_analysis::TimingPattern::ConsistentOffset
    } else {
        rdaw_analysis::TimingPattern::Jittery
    };
    TimingReport {
        hits,
        missed_hits: 0,
        mean_offset_ms,
        std_ms,
        mean_midi_ms: 0.0,
        mean_swing_ms: 0.0,
        mean_physical_lag_ms: mean_offset_ms,
        mean_acoustic_ms: mean_offset_ms,
        max_abs_offset_ms,
        jnd_ms,
        audibility_ratio,
        d_prime,
        tier,
        pattern,
        judged: true,
    }
}

fn infer_reference_ioi_ms(
    project: &Project,
    selected: &BTreeSet<&str>,
    start: u64,
    end: u64,
    tempo_bpm: f64,
) -> f64 {
    let step_ms = 60_000.0 / (tempo_bpm * 4.0);
    let mut has_16th = false;
    let mut has_8th = false;
    for track in &project.tracks {
        if !selected.contains(track.id.as_str()) {
            continue;
        }
        for clip in &track.clips {
            let Clip::PatternClip {
                slot,
                start: cstart,
                len,
                muted,
                ..
            } = clip
            else {
                continue;
            };
            if *muted || *cstart >= end || cstart.saturating_add(*len) <= start {
                continue;
            }
            if let Some(pat) = project
                .slots
                .get(slot)
                .and_then(|s| s.variants.get(s.active))
                .and_then(|id| project.patterns.get(id))
            {
                for n in &pat.notes {
                    let snapped = ((n.start + STEP_TICKS / 2) / STEP_TICKS) * STEP_TICKS;
                    if !snapped.is_multiple_of(STEP_TICKS * 2) {
                        has_16th = true;
                    } else if !snapped.is_multiple_of(u64::from(PPQ)) {
                        has_8th = true;
                    }
                }
            }
        }
    }
    if has_16th {
        step_ms
    } else if has_8th {
        step_ms * 2.0
    } else {
        (step_ms * 2.0).max(240.0)
    }
}

fn resolve_range(project: &Project, range: Option<TickRange>) -> Result<(u64, u64), CoreError> {
    match range {
        Some(TickRange { start, end }) if end > start => Ok((start, end)),
        Some(TickRange { start, end }) => Err(CoreError::new(
            "invalid_args",
            format!(
                "range.end must be > range.start (got {start}..{end}). One bar is 3840 ticks, one 16th step is 240"
            ),
        )),
        None => {
            let end = project
                .tracks
                .iter()
                .flat_map(|t| t.clips.iter())
                .map(clip_end)
                .max();
            match end {
                Some(end) if end > 0 => Ok((0, end)),
                _ => Err(CoreError::new(
                    "invalid_args",
                    "the project has no clips to hear — place one first with add_pattern_clip or add_audio_clip",
                )),
            }
        }
    }
}

fn clip_end(c: &Clip) -> u64 {
    match c {
        Clip::PatternClip { start, len, .. } | Clip::AudioClip { start, len, .. } => {
            start.saturating_add(*len)
        }
    }
}

/// `model.analyze_stereo` over every buffer, spread across the CPU cores.
fn analyze_all(model: &AuditoryModel, bufs: &[&[f32]]) -> Vec<AuditoryRepresentation> {
    // At most 4 at once: each analysis holds ~50 MB of scratch for a 3-min song.
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get().min(4));
    let per = bufs.len().div_ceil(cores).max(1);
    let mut out: Vec<Option<AuditoryRepresentation>> = bufs.iter().map(|_| None).collect();
    std::thread::scope(|s| {
        for (dst, src) in out.chunks_mut(per).zip(bufs.chunks(per)) {
            s.spawn(move || {
                for (o, b) in dst.iter_mut().zip(src) {
                    *o = Some(model.analyze_stereo(b));
                }
            });
        }
    });
    out.into_iter().flatten().collect()
}

/// Default (no `include_hits`) report: every agent call pays for these tokens,
/// so drop per-hit examples, d' (a monotone copy of audibility_ratio) and all
/// but the top 5 flams and beating pairs (already sorted, strongest first).
fn compact_report(v: &mut Value) {
    match v {
        Value::Object(map) => {
            map.retain(|k, _| {
                !matches!(k.as_str(), "worst_hits" | "worst_notes") && !k.ends_with("d_prime")
            });
            for key in ["flams", "unison_beating"] {
                if let Some(Value::Array(a)) = map.get_mut(key) {
                    a.truncate(5);
                }
            }
            map.values_mut().for_each(compact_report);
        }
        Value::Array(a) => a.iter_mut().for_each(compact_report),
        _ => {}
    }
}

fn stereo_to_mono(lr: &[f32]) -> Vec<f32> {
    lr.chunks_exact(2).map(|c| 0.5 * (c[0] + c[1])).collect()
}

fn opt_db(v: f32) -> Option<f64> {
    if v.is_finite() && v > DB_FLOOR + 0.5 {
        Some(f64::from(v))
    } else {
        None
    }
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn round4(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

fn format_bar_beat(tick: u64) -> String {
    let bar = tick / BAR_TICKS + 1;
    let rem = tick % BAR_TICKS;
    let beat = rem / u64::from(PPQ) + 1;
    let step = (rem % u64::from(PPQ)) / STEP_TICKS + 1;
    format!("{bar}.{beat}.{step}")
}

fn hit_to_json(h: &HitTiming, _tempo_bpm: f64) -> Value {
    json!({
        "bar_beat": format_bar_beat(h.tick),
        "tick": h.tick,
        "offset_ms": round2(h.total_offset_ms),
        "midi_ms": round2(h.midi_offset_ms),
        "swing_ms": round2(h.swing_ms),
        "acoustic_ms": round2(h.acoustic_attack_ms),
    })
}

fn note_tuning_to_json(n: &NoteTuning) -> Value {
    json!({
        "bar_beat": format_bar_beat(n.tick),
        "tick": n.tick,
        "expected_midi": n.expected_midi,
        "expected_note": midi_note_name(n.expected_midi),
        "measured_hz": round2(n.measured_hz),
        "cents": round2(n.total_cents),
        "midi_detune_cents": round2(n.midi_detune_cents),
        "instrument_cents": round2(n.instrument_cents),
    })
}

/// Widest oscillator detune (cents) an Osmium patch applies to itself; 0 for
/// anything else (the os_* params only sound when `synth_model` is Osmium).
fn oscillator_detune_cents(track: &Track) -> f64 {
    match &track.kind {
        TrackKind::Instrument {
            instrument: Instrument::Synth { params },
        } if params.get("synth_model").copied().unwrap_or(0.0) >= 0.5 => {
            ["os_osc1_detune", "os_osc2_detune"]
                .iter()
                .map(|p| params.get(*p).copied().unwrap_or(0.0).abs())
                .fold(0.0, f64::max)
        }
        _ => 0.0,
    }
}

fn is_mono_synth(track: &Track) -> bool {
    matches!(
        &track.kind,
        TrackKind::Instrument {
            instrument: Instrument::Synth { params },
        } if params.get("mono").copied().unwrap_or(0.0) >= 0.5
    )
}

/// Extract expected pitched notes (with duration and detune) for tuning analysis.
fn extract_expected_notes(
    project: &Project,
    track: &Track,
    range_start: u64,
    range_end: u64,
    start_frame: u64,
    frames: usize,
    samples_per_tick: f64,
) -> Vec<ExpectedNote> {
    let mut notes: Vec<ExpectedNote> = Vec::new();
    let rate_f = f64::from(HEAR_RATE);
    let total_sec = frames as f64 / rate_f;

    for clip in &track.clips {
        let Clip::PatternClip {
            slot,
            start: clip_start,
            len,
            offset,
            muted,
            ..
        } = clip
        else {
            continue;
        };
        if *muted || *len == 0 {
            continue;
        }
        let Some(slot_obj) = project.slots.get(slot) else {
            continue;
        };
        let Some(pat_id) = slot_obj.variants.get(slot_obj.active) else {
            continue;
        };
        let Some(pattern) = project.patterns.get(pat_id) else {
            continue;
        };
        if pattern.length_ticks == 0 {
            continue;
        }
        let swing_d = if pattern.swing.is_finite() {
            pattern.swing.clamp(0.0, 1.0) * 80.0
        } else {
            0.0
        };
        let offset = offset % pattern.length_ticks;
        let span_end = offset.saturating_add(*len);

        for rep in 0..span_end.div_ceil(pattern.length_ticks) {
            let rep_base = rep.saturating_mul(pattern.length_ticks);
            for note in &pattern.notes {
                if note.start >= pattern.length_ticks || note.vel <= 0.0 || note.len == 0 {
                    continue;
                }
                let pos = rep_base as f64 + swing_warp(note.start, swing_d);
                if pos < offset as f64 || pos >= span_end as f64 {
                    continue;
                }
                let end_pos = (pos + note.len as f64).min(span_end as f64);
                let start_tick_f = *clip_start as f64 + pos - offset as f64;
                let end_tick_f = *clip_start as f64 + end_pos - offset as f64;
                let abs_start = start_tick_f.round() as u64;
                let abs_end = end_tick_f.round() as u64;
                if abs_end <= range_start || abs_start >= range_end {
                    continue;
                }
                let s_frame = (start_tick_f * samples_per_tick).round();
                let e_frame = (end_tick_f * samples_per_tick).round();
                let start_sec = ((s_frame - start_frame as f64) / rate_f).clamp(0.0, total_sec);
                let end_sec = ((e_frame - start_frame as f64) / rate_f).clamp(start_sec, total_sec);
                if end_sec <= start_sec {
                    continue;
                }
                notes.push(ExpectedNote {
                    start_sec,
                    end_sec,
                    tick: abs_start,
                    key: note.key,
                    detune_semis: f64::from(note.detune),
                });
            }
        }
    }

    notes.sort_by(|a, b| {
        a.start_sec
            .total_cmp(&b.start_sec)
            .then_with(|| a.key.cmp(&b.key))
    });

    // On monophonic synths (e.g. 808 legato), a new note takes over the voice,
    // so cap the previous note's analysis window at the next note's onset.
    if is_mono_synth(track) && notes.len() > 1 {
        for i in 0..notes.len() - 1 {
            let next_start = notes[i + 1].start_sec;
            if next_start > notes[i].start_sec + 0.005 {
                notes[i].end_sec = notes[i].end_sec.min(next_start);
            }
        }
    }

    notes
}
