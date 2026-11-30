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

use std::collections::{BTreeMap, BTreeSet, HashMap};

use rdaw_analysis::{
    analyze_masking, analyze_pumping, analyze_stem_timing, analyze_tonal_balance, detect_flams,
    lra_stereo, lufs_integrated_stereo, onsets, ratio_to_d_prime, timing_jnd_ms,
    true_peak_db_stereo, AudibilityTier, AuditoryConfig, AuditoryModel, AuditoryRepresentation,
    ExpectedHit, GammatoneBank, HitTiming, MaskingCulprit, PumpingReport, StemAuditory,
    TimingReport, TonalBalanceReport, TrackMasking, DB_FLOOR, MASKING_JND_DB, NOMINAL_SPL_AT_0DBFS,
    PUMPING_JND_DB, TONAL_EXCESS_JND_DB,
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
const HITS_CAP: usize = 200;
const WORST_HITS_CAP: usize = 5;
const FLAMS_CAP: usize = 20;

/// Options for [`hear_project`].
pub struct HearOpts<'a> {
    pub range: Option<TickRange>,
    pub tracks: Option<Vec<String>>,
    pub include_hits: bool,
    pub audio: &'a AudioBuffers,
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

    // 1. Single-pass offline stem render (exact sidechain, sends, master FX).
    let stems: OfflineStems = render_offline_stems(&ep, HEAR_RATE, start, frames, BLOCK_FRAMES);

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
    let mix_rep = auditory_model.analyze_stereo(&stems.master);

    let selected_set: BTreeSet<&str> = selected_ids.iter().map(String::as_str).collect();
    struct OwnedStemRep {
        id: String,
        label: String,
        is_return: bool,
        rep: AuditoryRepresentation,
    }
    let mut stem_reps: Vec<OwnedStemRep> = Vec::new();
    let mut track_sones: HashMap<String, (f64, f64)> = HashMap::new();

    for (idx, track) in render.tracks.iter().enumerate() {
        if !selected_set.contains(track.id.as_str()) {
            continue;
        }
        let stem_lr = stems.tracks.get(idx).map(Vec::as_slice).unwrap_or(&[]);
        let rep = auditory_model.analyze_stereo(stem_lr);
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
    for (r_idx, ret) in render.returns.iter().enumerate() {
        let ret_lr = stems.returns.get(r_idx).map(Vec::as_slice).unwrap_or(&[]);
        if ret_lr.is_empty() {
            continue;
        }
        let rep = auditory_model.analyze_stereo(ret_lr);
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
                        idx,
                        pad_key,
                        start,
                        frames,
                        opts.audio,
                        &mut attach_plugins,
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
        .filter(|v| !v.report.hits.is_empty())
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
        .filter(|v| !v.report.hits.is_empty())
        .map(|v| (v.label.as_str(), v.report.hits.as_slice()))
        .collect();
    let flams = detect_flams(&flam_inputs);

    voice_results.sort_by(|a, b| {
        b.report
            .audibility_ratio
            .total_cmp(&a.report.audibility_ratio)
    });

    // 7. Build compact JSON & plain-English summary.
    let summary = build_summary(
        &voice_results,
        &flams,
        &masking_reports,
        &tonal_report,
        &pumping,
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
                "worst_hits": worst_json,
            });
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
        "mud": {
            "band_hz": "150-500",
            "excess_db": round2(tonal_report.mud_excess_db),
            "crowding_stems": tonal_report.low_mid_crowding,
            "jnd_db": round2(tonal_report.jnd_db),
            "audibility_ratio": round2(tonal_report.mud_audibility_ratio),
            "d_prime": round2(tonal_report.mud_d_prime),
            "tier": tonal_report.mud_tier.as_str(),
            "culprits": culprits_to_json(&tonal_report.mud_culprits),
        },
        "harshness": {
            "band_hz": "2000-6000",
            "excess_db": round2(tonal_report.harshness_excess_db),
            "jnd_db": round2(tonal_report.jnd_db),
            "audibility_ratio": round2(tonal_report.harshness_audibility_ratio),
            "d_prime": round2(tonal_report.harshness_d_prime),
            "tier": tonal_report.harshness_tier.as_str(),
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

    Ok(json!({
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
            "tonal_jnd_db": TONAL_EXCESS_JND_DB,
            "pumping_jnd_db": PUMPING_JND_DB,
            "basis": "Friberg & Sundberg (1995) timing; Moore-Glasberg / ISO 532-2 loudness & masking; Toole & Olive (1988) EQ; Viemeister (1979) pumping",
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
    }))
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

fn build_summary(
    voices: &[VoiceTimingEntry],
    flams: &[rdaw_analysis::FlamEvent],
    masking: &[TrackMasking],
    tonal: &TonalBalanceReport,
    pumping: &PumpingReport,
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
    if matches!(
        tonal.mud_tier,
        AudibilityTier::Clear | AudibilityTier::Obvious
    ) {
        let culprit = tonal
            .mud_culprits
            .first()
            .map(|c| format!(" (led by {})", c.label))
            .unwrap_or_default();
        notes.push(format!(
            "low-mid mud {:+.1} dB in 150-500 Hz ({}){culprit}",
            tonal.mud_excess_db,
            tonal.mud_tier.as_str(),
        ));
    }
    if matches!(
        tonal.harshness_tier,
        AudibilityTier::Clear | AudibilityTier::Obvious
    ) {
        let culprit = tonal
            .harshness_culprits
            .first()
            .map(|c| format!(" (led by {})", c.label))
            .unwrap_or_default();
        notes.push(format!(
            "presence harshness {:+.1} dB in 2-6 kHz ({}){culprit}",
            tonal.harshness_excess_db,
            tonal.harshness_tier.as_str(),
        ));
    }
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
    let level_note = match (mix_lufs, limiter_gr_db) {
        (Some(l), Some(gr)) if gr >= 1.0 => {
            format!("Mix {l:.1} LUFS (master limiter trimming {gr:.1} dB)")
        }
        (Some(l), _) => format!("Mix {l:.1} LUFS"),
        (None, _) => "Mix is silent".to_string(),
    };
    if notes.is_empty() {
        format!("No timing, masking, tonal, or pumping issues above human threshold. {level_note}.")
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
    track_idx: usize,
    pad_key: u8,
    start: u64,
    frames: usize,
    audio: &AudioBuffers,
    attach_plugins: &mut F,
) -> Vec<f32>
where
    F: FnMut(&Project, &mut EngineProject),
{
    let mut iso = project.clone();
    for t in &mut iso.tracks {
        t.mute = t.id != track_id;
        t.solo = false;
    }
    let mut used_patterns: BTreeSet<String> = BTreeSet::new();
    if let Some(track) = iso.tracks.get(track_idx) {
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
    let stems = render_offline_stems(&ep, HEAR_RATE, start, frames, BLOCK_FRAMES);
    let stem_lr = stems
        .tracks
        .get(track_idx)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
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
