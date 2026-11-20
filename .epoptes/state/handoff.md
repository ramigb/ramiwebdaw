# Handoff (end of cycle 13)
Current milestone: M4 "Piano roll + Synth + 808" (board header may still say M1: only med/low M1 cards remain).
M4 done-when: 3/4 pass (synth 440 Hz, 808 glide no retrigger, hero 3 part 2 scripted). Missing: Playwright "piano draw shows in steps" (C-90).
`bash scripts/milestones-check.sh M4` is filled (C-92) and fails ONLY on that Playwright story. check.sh green at 1bc0232.
Done this cycle: C-83 set_instrument(+_param), C-91 hero3 part2 plan, C-98 undo skips net-zero tx items, C-85 808 legato/glide, C-89 InstrumentPanel, C-86 melodic sampler, C-64 kit detune, C-92 M4 gate. C-67 cut (done by C-89).
Next (in order):
1. C-90 Playwright piano story (frontend): brief READY at .epoptes/run/briefs/C-90.md. Then run milestones-check.sh M4 yourself.
2. M4 critic review (all M4 cards done once C-90 is). First M4 commit: 7c6f425's parent range → use `git log --oneline | grep -m1 C-82`.
   Then milestone event + notify (Windows check: hand-written 808 line, glide sounds right).
3. Then C-15 M5-plan. Parallel med candidates: C-100 synth audition (med), C-93/C-94 tx owner (med).
Gotchas:
- Synth params: one registry rdaw_core::SYNTH_PARAMS (crates/core/src/params.rs). 808 preset = BASS_808_PARAMS in core.rs.
- InstrumentPanel testids: instrument-panel, instrument-preset, param-<id>, instrument-kit-hint; Browser: browser-instrument-<preset>.
- set_instrument_param.value is typed as object in ui/src/gen (C-99 low): UI casts.
- Melodic sampler plays only kit: refs (no import_audio before M5).
- Devin workers can't redirect output or run bash -n / check.sh: always rerun card checks yourself.
- Hard-coded tool-name lists: crates/headless/src/schema.rs + dispatch.rs. Regen gen after command changes: bash scripts/gen-schema.sh.
