//! Stock insert effects: the factory `add_effect`, the default
//! project's returns and master, and `list_effect_kinds` build their
//! chains and answers from — plus the compressor-sidechain graph
//! helpers the cycle guard shares with materialize.
//!
//! Param ids follow docs/product.md §6.6. [`effect_params`] is the one
//! min/max/default descriptor table every kind reads: `default_effect`
//! seeds a slot's params from it, `set_effect_param` validates against
//! it, materialize repairs against it, and `list_effect_kinds`
//! describes it.

use std::collections::{BTreeMap, HashSet};

use crate::model::{
    AutomationTarget, Effect, EffectKind, Instrument, PandoraEffect, PandoraParamDesc, SamplerMode,
    Strip, Track, TrackKind, MASTER_LIMITER_CEILING_DB, SEND_MAX_DB, SEND_MIN_DB, STRIP_PAN_MAX,
    STRIP_PAN_MIN, STRIP_VOLUME_MAX_DB, STRIP_VOLUME_MIN_DB,
};
use crate::params::{synth_param, ParamDesc, ParamKind};

/// `eq`'s registered params — HPF/LPF plus low shelf, two peaks and a
/// high shelf (docs/product.md §6.6).
pub const EQ_PARAMS: &[ParamDesc] = &[
    ParamDesc {
        id: "hpf_hz",
        name: "High-pass frequency",
        min: 20.0,
        max: 20_000.0,
        default: 20.0,
        unit: Some("Hz"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "lpf_hz",
        name: "Low-pass frequency",
        min: 20.0,
        max: 20_000.0,
        default: 20_000.0,
        unit: Some("Hz"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "low_shelf_hz",
        name: "Low shelf frequency",
        min: 20.0,
        max: 1_000.0,
        default: 100.0,
        unit: Some("Hz"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "low_shelf_db",
        name: "Low shelf gain",
        min: -24.0,
        max: 24.0,
        default: 0.0,
        unit: Some("dB"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "peak1_hz",
        name: "Peak 1 frequency",
        min: 20.0,
        max: 20_000.0,
        default: 500.0,
        unit: Some("Hz"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "peak1_db",
        name: "Peak 1 gain",
        min: -24.0,
        max: 24.0,
        default: 0.0,
        unit: Some("dB"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "peak1_q",
        name: "Peak 1 Q",
        min: 0.1,
        max: 10.0,
        default: 1.0,
        unit: None,
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "peak2_hz",
        name: "Peak 2 frequency",
        min: 20.0,
        max: 20_000.0,
        default: 2_500.0,
        unit: Some("Hz"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "peak2_db",
        name: "Peak 2 gain",
        min: -24.0,
        max: 24.0,
        default: 0.0,
        unit: Some("dB"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "peak2_q",
        name: "Peak 2 Q",
        min: 0.1,
        max: 10.0,
        default: 1.0,
        unit: None,
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "high_shelf_hz",
        name: "High shelf frequency",
        min: 1_000.0,
        max: 20_000.0,
        default: 8_000.0,
        unit: Some("Hz"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "high_shelf_db",
        name: "High shelf gain",
        min: -24.0,
        max: 24.0,
        default: 0.0,
        unit: Some("dB"),
        kind: ParamKind::Float,
    },
];

/// `reverb`'s registered params.
pub const REVERB_PARAMS: &[ParamDesc] = &[
    ParamDesc {
        id: "size",
        name: "Size",
        min: 0.0,
        max: 1.0,
        default: 0.5,
        unit: None,
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "decay_s",
        name: "Decay",
        min: 0.1,
        max: 20.0,
        default: 1.8,
        unit: Some("s"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "damping",
        name: "Damping",
        min: 0.0,
        max: 1.0,
        default: 0.5,
        unit: None,
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "predelay_ms",
        name: "Pre-delay",
        min: 0.0,
        max: 250.0,
        default: 20.0,
        unit: Some("ms"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "mix",
        name: "Mix",
        min: 0.0,
        max: 1.0,
        default: 0.3,
        unit: None,
        kind: ParamKind::Float,
    },
];

/// `delay`'s registered params. `sync`/`ping_pong` are int switches
/// (0/1); `time_div` is in beats (0.75 = a dotted 8th).
pub const DELAY_PARAMS: &[ParamDesc] = &[
    ParamDesc {
        id: "sync",
        name: "Tempo sync (0 free, 1 synced)",
        min: 0.0,
        max: 1.0,
        default: 1.0,
        unit: None,
        kind: ParamKind::Int,
    },
    ParamDesc {
        id: "time_ms",
        name: "Time (free mode)",
        min: 1.0,
        max: 2_000.0,
        default: 350.0,
        unit: Some("ms"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "time_div",
        name: "Time (synced)",
        min: 0.0625,
        max: 4.0,
        default: 0.75,
        unit: Some("beats"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "feedback",
        name: "Feedback",
        min: 0.0,
        max: 0.95,
        default: 0.35,
        unit: None,
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "ping_pong",
        name: "Ping-pong (0 off, 1 on)",
        min: 0.0,
        max: 1.0,
        default: 1.0,
        unit: None,
        kind: ParamKind::Int,
    },
    ParamDesc {
        id: "filter_hz",
        name: "Filter cutoff",
        min: 200.0,
        max: 20_000.0,
        default: 4_000.0,
        unit: Some("Hz"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "mix",
        name: "Mix",
        min: 0.0,
        max: 1.0,
        default: 0.3,
        unit: None,
        kind: ParamKind::Float,
    },
];

/// `compressor`'s registered params. The sidechain source is not a
/// param — `set_compressor_sidechain` sets it.
pub const COMPRESSOR_PARAMS: &[ParamDesc] = &[
    ParamDesc {
        id: "threshold_db",
        name: "Threshold",
        min: -60.0,
        max: 0.0,
        default: -18.0,
        unit: Some("dB"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "ratio",
        name: "Ratio",
        min: 1.0,
        max: 20.0,
        default: 4.0,
        unit: Some(":1"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "attack_ms",
        name: "Attack",
        min: 0.1,
        max: 100.0,
        default: 10.0,
        unit: Some("ms"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "release_ms",
        name: "Release",
        min: 10.0,
        max: 1_000.0,
        default: 120.0,
        unit: Some("ms"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "makeup_db",
        name: "Makeup gain",
        min: 0.0,
        max: 24.0,
        default: 0.0,
        unit: Some("dB"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "knee_db",
        name: "Knee",
        min: 0.0,
        max: 12.0,
        default: 6.0,
        unit: Some("dB"),
        kind: ParamKind::Float,
    },
];

/// `limiter`'s registered params. `ceiling_db` defaults to the
/// product's master ceiling [`MASTER_LIMITER_CEILING_DB`] dBFS.
pub const LIMITER_PARAMS: &[ParamDesc] = &[
    ParamDesc {
        id: "ceiling_db",
        name: "Ceiling",
        min: -12.0,
        max: 0.0,
        default: MASTER_LIMITER_CEILING_DB,
        unit: Some("dB"),
        kind: ParamKind::Float,
    },
    ParamDesc {
        id: "release_ms",
        name: "Release",
        min: 1.0,
        max: 500.0,
        default: 50.0,
        unit: Some("ms"),
        kind: ParamKind::Float,
    },
];

/// The registered param descriptors of `kind` — the one table
/// `default_effect`, `set_effect_param`, materialize's repairs and
/// `list_effect_kinds` all read.
pub fn effect_params(kind: EffectKind) -> &'static [ParamDesc] {
    match kind {
        EffectKind::Eq => EQ_PARAMS,
        EffectKind::Reverb => REVERB_PARAMS,
        EffectKind::Delay => DELAY_PARAMS,
        EffectKind::Compressor => COMPRESSOR_PARAMS,
        EffectKind::Limiter => LIMITER_PARAMS,
        // Pandora & Plugin params are dynamic per instance.
        EffectKind::Pandora | EffectKind::Plugin => &[],
    }
}

/// Convert `rdaw_pandora::ParamDecl`s into persisted [`PandoraParamDesc`]s.
pub fn pandora_params_from_decls(decls: &[rdaw_pandora::ParamDecl]) -> Vec<PandoraParamDesc> {
    decls
        .iter()
        .map(|d| PandoraParamDesc {
            id: d.id.clone(),
            name: d.name.clone(),
            min: d.min,
            max: d.max,
            default: d.default,
            unit: d.unit.clone(),
        })
        .collect()
}

/// Builds the default starter [`PandoraEffect`] from [`rdaw_pandora::DEFAULT_PANDORA_SOURCE`].
pub fn default_pandora_effect() -> PandoraEffect {
    let (_, report) = rdaw_pandora::compile(rdaw_pandora::DEFAULT_PANDORA_SOURCE)
        .expect("default pandora source must compile");
    PandoraEffect {
        name: report.name,
        source: rdaw_pandora::DEFAULT_PANDORA_SOURCE.to_string(),
        params_schema: pandora_params_from_decls(&report.params),
        preset_id: None,
    }
}

/// Builds `kind`'s stock effect under `id` — a fresh chain slot, not
/// bypassed, no sidechain source. Params start at the
/// [`effect_params`] defaults (units per docs/product.md §6.6; a
/// return bus overrides `mix` to 1.0 — a send return always runs
/// fully wet).
pub fn default_effect(kind: EffectKind, id: impl Into<String>) -> Effect {
    if kind == EffectKind::Pandora {
        let pandora = default_pandora_effect();
        let params = pandora
            .params_schema
            .iter()
            .map(|d| (d.id.clone(), d.default))
            .collect();
        return Effect {
            id: id.into(),
            kind,
            params,
            bypass: false,
            sidechain: None,
            plugin: None,
            pandora: Some(pandora),
        };
    }
    Effect {
        id: id.into(),
        kind,
        params: effect_params(kind)
            .iter()
            .map(|d| (d.id.to_string(), d.default))
            .collect(),
        bypass: false,
        sidechain: None,
        plugin: None,
        pandora: None,
    }
}

/// The inclusive value range `param` takes as an
/// [`AutomationTarget::InstrumentParam`] on a track whose kind is
/// `kind` — `None` for audio tracks, instruments with no numeric
/// params (kits, slicers) and unknown param ids. A synth's params come
/// from [`crate::params::SYNTH_PARAMS`]; a melodic sampler exposes
/// `"root"` (0–127, the MIDI note the sample plays unpitched at —
/// `"sample"` is a string ref, not automatable).
pub fn instrument_param_range(kind: &TrackKind, param: &str) -> Option<(f64, f64)> {
    match kind {
        TrackKind::Instrument {
            instrument: Instrument::Synth { .. },
        } => synth_param(param).map(|d| (d.min, d.max)),
        TrackKind::Instrument {
            instrument:
                Instrument::Sampler {
                    mode: SamplerMode::Melodic { .. },
                },
        } => (param == "root").then_some((0.0, 127.0)),
        _ => None,
    }
}

/// The inclusive value range an [`AutomationTarget`] takes on a track
/// with the given `kind` and `strip`, or `None` when the target is
/// dangling (a `send` to a return id outside `return_ids`, an
/// `instrument_param` the instrument does not have, an `effect_param`
/// naming an effect or param not on the strip). This is the one
/// resolver command validation (which rejects a bad target) and
/// materialize (which drops a dangling lane) share.
pub fn automation_target_range(
    kind: &TrackKind,
    strip: &Strip,
    return_ids: &HashSet<&str>,
    target: &AutomationTarget,
) -> Option<(f64, f64)> {
    match target {
        AutomationTarget::Volume => Some((STRIP_VOLUME_MIN_DB, STRIP_VOLUME_MAX_DB)),
        AutomationTarget::Pan => Some((STRIP_PAN_MIN, STRIP_PAN_MAX)),
        AutomationTarget::Send { return_id } => return_ids
            .contains(return_id.as_str())
            .then_some((SEND_MIN_DB, SEND_MAX_DB)),
        AutomationTarget::InstrumentParam { param } => instrument_param_range(kind, param),
        AutomationTarget::EffectParam { effect, param } => {
            strip.fx.iter().find(|fx| &fx.id == effect).and_then(|fx| {
                if fx.kind == EffectKind::Pandora {
                    fx.pandora
                        .as_ref()
                        .and_then(|p| p.params_schema.iter().find(|d| d.id == param.as_str()))
                        .map(|d| (d.min, d.max))
                } else {
                    effect_params(fx.kind)
                        .iter()
                        .find(|d| d.id == param.as_str())
                        .map(|d| (d.min, d.max))
                }
            })
        }
    }
}

/// The track→track compressor-sidechain edges of `tracks`: "track X
/// depends on source S" for every compressor on X's strip with
/// sidechain S. Only tracks can be cycle members — returns and the
/// master render after all tracks, so their sidechains never close
/// one.
pub(crate) fn sidechain_edges(tracks: &[Track]) -> BTreeMap<String, Vec<String>> {
    let mut edges: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for t in tracks {
        for fx in &t.strip.fx {
            if fx.kind == EffectKind::Compressor {
                if let Some(src) = &fx.sidechain {
                    edges.entry(t.id.clone()).or_default().push(src.clone());
                }
            }
        }
    }
    edges
}

/// A `from` → `to` path through sidechain edges, both endpoints
/// inclusive (`Some([from])` when `from == to` — a self-loop);
/// `None` when `to` is unreachable, in which case an edge `to → from`
/// closes no cycle.
pub(crate) fn sidechain_path(
    edges: &BTreeMap<String, Vec<String>>,
    from: &str,
    to: &str,
) -> Option<Vec<String>> {
    if from == to {
        return Some(vec![from.to_string()]);
    }
    // DFS over a track graph — tiny (one node per track), and a path
    // that reaches `to` stops there, so out-edges of `to` never loop.
    let mut visited = std::collections::HashSet::new();
    visited.insert(from.to_string());
    let mut path = vec![from.to_string()];
    fn walk(
        edges: &BTreeMap<String, Vec<String>>,
        cur: &str,
        to: &str,
        visited: &mut std::collections::HashSet<String>,
        path: &mut Vec<String>,
    ) -> bool {
        let Some(nexts) = edges.get(cur) else {
            return false;
        };
        for next in nexts {
            if next == to {
                path.push(next.clone());
                return true;
            }
            if visited.insert(next.clone()) {
                path.push(next.clone());
                if walk(edges, next, to, visited, path) {
                    return true;
                }
                path.pop();
            }
        }
        false
    }
    if walk(edges, from, to, &mut visited, &mut path) {
        Some(path)
    } else {
        None
    }
}
