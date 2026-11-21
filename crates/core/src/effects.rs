//! Stock insert effects: the factory the default project's returns and
//! master (and later `add_effect`) build their chains from.
//!
//! Param ids follow docs/product.md §6.6. The full min/max descriptor
//! table for every kind lands with the FX commands (C-176) — kinds
//! without a table yet get an empty params map.

use crate::model::{Effect, EffectKind, MASTER_LIMITER_CEILING_DB};

/// Builds `kind`'s stock effect under `id` — a fresh chain slot, not
/// bypassed, no sidechain source.
///
/// Defaults (units per docs/product.md §6.6):
/// - `reverb`: `size` 0.5, `decay_s` 1.8, `damping` 0.5,
///   `predelay_ms` 20, `mix` 0.3 (a return bus overrides `mix` to 1.0 —
///   a send return always runs fully wet)
/// - `delay`: `sync` 1 (tempo-synced; 0 = free `time_ms`), `time_ms`
///   350, `time_div` 0.75 beats (dotted 8th), `feedback` 0.35,
///   `ping_pong` 1, `filter_hz` 4000, `mix` 0.3
/// - `limiter`: `ceiling_db` −0.3 dBFS, `release_ms` 50
/// - `eq`/`compressor`: no params yet — the descriptor table (C-176)
///   fills them
pub fn default_effect(kind: EffectKind, id: impl Into<String>) -> Effect {
    let params: &[(&str, f64)] = match kind {
        EffectKind::Reverb => &[
            ("size", 0.5),
            ("decay_s", 1.8),
            ("damping", 0.5),
            ("predelay_ms", 20.0),
            ("mix", 0.3),
        ],
        EffectKind::Delay => &[
            ("sync", 1.0),
            ("time_ms", 350.0),
            ("time_div", 0.75),
            ("feedback", 0.35),
            ("ping_pong", 1.0),
            ("filter_hz", 4000.0),
            ("mix", 0.3),
        ],
        EffectKind::Limiter => &[
            ("ceiling_db", MASTER_LIMITER_CEILING_DB),
            ("release_ms", 50.0),
        ],
        EffectKind::Eq | EffectKind::Compressor => &[],
    };
    Effect {
        id: id.into(),
        kind,
        params: params.iter().map(|(k, v)| ((*k).to_string(), *v)).collect(),
        bypass: false,
        sidechain: None,
    }
}
