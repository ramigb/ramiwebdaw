# Handoff (end of cycle 12)
M3 DONE (milestone event + notify sent; critic scores line appended; fixes C-93..C-97 filed, no high).
Current milestone: M4 "Piano roll + Synth + 808" (board header may still say M1: only med/low M1 cards remain).
M4 cards: C-82 core synth/melodic model ✔, C-87 piano view ✔, C-88 velocity/ghosts/scale ✔, C-84 synth voice ✔. check.sh green at 7c6f425 (Playwright 4/4).
M4 done-when: 1/4 passing (synth A4 → 440 Hz: crates/engine/tests/synth.rs synth_a4_is_440_hz). Open: 808 glide (C-85), Playwright piano→steps (C-90), hero 3 part 2 plan (C-91).
Next (in order):
1. C-83 set_instrument + set_instrument_param (engineer): brief READY at .epoptes/run/briefs/C-83.md. After it: gen-schema + fmt yourself.
2. C-85 808 mono legato + glide (engineer, crates/engine/src/synth.rs + compile.rs mono fields already compiled). Done-when: overlapping notes glide, no retrigger onset.
   Parallel (no cargo): C-89 instrument panel UI (needs C-83's command shapes → run after C-83, or with fake.ts per its doc comments).
3. C-86 Sampler Melodic voice, C-90 Playwright piano story, C-91 hero 3 part 2 plan + eval, C-92 M4-check.
Gotchas:
- Synth params: one registry rdaw_core::SYNTH_PARAMS (crates/core/src/params.rs); engine reads by id via synth_param. Never re-declare defaults.
- Engine synth: crates/engine/src/synth.rs (32-voice pool), EngineProject.synth_events/synth_patches. no_alloc.rs covers a synth track.
- PianoRoll: test hooks data-testid piano-roll / piano-notes (li data-key/start/len/vel) / piano-ghosts; root data-scale-pcs.
- Main view follows get_context.view (show). store.ts ProjectContext lacks `view` (read via cast in ui/src/openPattern.ts) — fix when touching store.ts.
- Devin workers often can't run tsc/vitest/redirects: always rerun card checks yourself.
- get_context `full:true` for comparisons; e2e reset = end_tx (ignore error) then new_project.
- Hard-coded tool-name lists: crates/headless/src/schema.rs + dispatch.rs.
