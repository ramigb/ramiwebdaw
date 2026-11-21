# Handoff (end of cycle 23)
Current milestone: M7 "Recording + audio editing + analysis".
M7 done-when: all 4 now have passing tests (not yet gated in milestones-check):
- analysis truth (crates/analysis tests, c21-22) · hero 2 scripted plan: `PASS hero2` in evals/turns.mjs (c23 C-152)
- fake-input recording at the right tick after compensation: headless dispatch tests fake_input_recording_lands_at_right_tick, recording_while_playing_stamps_engine_tick, compensated_loopback_recording_lands_aligned, calibration_measures_fake_loopback (C-154, C-149)
- recording twice → 2 takes: headless record_twice_gives_two_takes (C-154)
Done this cycle: C-154 engine recorder + fake input, C-151 arm/monitor/R UI, C-149 latency offset + calibration, C-150 part 3 take picker, C-152 hero 2, C-157 latency Settings UI.
Next 3:
- C-153 M7-check: fill check_M7 in scripts/milestones-check.sh (scripts/milestones-check.sh:590; copy the M6 pattern: expect_ok on the test names above + analysis truth test names + `PASS hero2` from turns.mjs). Run it yourself, then the M7 critic review.
- C-156 cpal mic input stream + input monitoring (needed for the M7 Windows check "record your voice"; engine InputSource::Ring is the plug-in point).
- C-155 [low] render_and_analyze moment?/branch? args.
Gotchas:
- R key = audio record only while an audio track is armed, else piano key (decisions.md c23).
- Latency: writer skips the first offset frames, take lands at the engine-stamped tick (Deviations). Offset not persisted across launches.
- Engine capture now runs AFTER process per chunk (C-149, for loopback); Buffer input is index-based so alignment holds.
- fake.ts run_latency_calibration / normalize / strip are deterministic stand-ins.
- evals/hero2/ambient.ts declares minimal node:* types (no @types/node in ui/).
- Devin can't redirect to target/; orchestrator re-verifies. After every command change: cargo fmt --all, bash scripts/gen-schema.sh, check.sh (~10 min).
Open non-M7 cards (not blocking): C-121/C-140 (med), C-123/C-141 (low), older M1–M5 med/low.
