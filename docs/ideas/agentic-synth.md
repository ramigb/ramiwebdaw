# Agentic synth: verdict (2026-11-26)

Status: idea, not scheduled. Reviews: `agentic-synth-review-codex.md`, `agentic-synth-review-agy.md` (prompt: `agentic-synth-review-prompt.md`).

**Core idea:** give the agent ears and a ruler. It renders deterministically, gets measurements, and edits named macros. No model audio knowledge needed.

## Decisions
- **Fixed, validated module graph.** The agent never writes DSP code. Faust (or FunDSP) only for *us* authoring vetted modules.
- **Recipes first.** Each recipe (reese, supersaw, 808, FM bell, pluck, pad) = fixed topology + 3–8 named macros + a "why it works" note. The agent edits macros. Raw module params are for experts.
- **Multi-condition render.** Every measurement covers several notes (e.g. C2/C4/C6), soft/hard velocity, and a mono sum. Never one note.
- **Time-aware report.** Onset / body / release segments; short trajectories (loudness, pitch in cents, band energy, centroid); harmonic profile (odd/even, inharmonicity); modulation rate/depth; mono-fold loss / phase correlation; crest factor.
- **Guards against fooling the ruler.** Every report flags clipping, DC, aliasing energy, clicks, self-oscillation, NaN. A target that is "hit" with a guard tripped counts as failed. "Keep" constraints are explicit. Report changes in physical units, with loudness-matched audio.
- **Spectrogram PNG = bug catcher only** (silence, clipping, wrong length), not timbre judgment.

## Later, in this order
1. Seeded CMA-ES over **one recipe's macros only** (3–8 continuous params, discrete choices frozen, fixed eval budget, returns a few distinct candidates plus unmet constraints).
2. Partials + residual resynthesis (SMS style) of a reference sample, as its own editable sound model.

## Cut
- Optimizer over the full graph / fitting the whole graph to a reference (local minima, params that trade off, minutes per tweak).

## Determinism contract
Fixed sample rate, block size, event timing, seeds, init. Use the `libm` crate (not platform math), no FMA contraction, flush denormals explicitly. Versioned engine; tests compare canonical PCM hashes.

## Proof gate
Blind listening test by Rami: agent edit vs starting recipe vs a plain macro sweep, across pitches and in a short mix. If the sweep wins, the loop isn't worth it yet. (Real-LLM runs need Rami's OK.)

## Borrow from
Surge XT, Vital (GPL-3: study filters, anti-aliasing, mod routing), FunDSP (MIT/Apache, Rust graph), Essentia (AGPL-3, descriptors), Timbre Toolbox (descriptor taxonomy), MTG sms-tools (AGPL-3), DDSP (Apache-2).
