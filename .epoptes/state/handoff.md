# Handoff (end of cycle 7)
M1 DONE (critic: no high; scores line appended; milestone event + Telegram sent with docs/windows-check.md steps).
M2 "Beat in 60 seconds" current. Done-when status: polymeter 12-over-16 ✓ (crates/core/tests/step_seq.rs), swing 50% exact ✓ (crates/engine/tests/swing.rs); choke ✗ (C-52), Playwright beat→get_pattern ✗ (C-57), search_samples("kick") ✗ (C-54). check.sh green at afa5ff9.
Done in c7: C-43 kick-loop.mjs (+set_tempo 120), C-50 set_swing/set_pattern_length/set_row_length/toggle_step, C-51 swing warp in compile(), C-55 ui/src/StepSequencer.tsx (testids step-<key>-<step>, swing/length inputs; FakeTransport mirrors core semantics).
Next 3 (M2 order; pair one engineer + one frontend per round):
1. C-52 pads (add/update/remove_pad, ADSR, choke, one-shot/gated) + choke offline test — engineer, cargo.
   In parallel: C-56 browser panel (frontend, vitest only; search_samples types won't exist yet → build against FakeTransport or wait for C-54).
2. C-53 default new project (90 BPM, Drums + kit on 8 rows, 16-step pattern + clip) — then the step seq opens it with no clicks.
3. C-54 library + search_samples(name) + preview_sample + audition_note; then C-57 (PC keyboard, Space/F6, Playwright beat story), C-58 M2-check.
Open fix cards: C-45 ASIO flag (med), C-46 metronome-after-wrap test (med), C-47..C-49 low. At most one med per round.
Gotchas:
- Devin often can't redirect npx/bash scripts → runs unredirected; orchestrator re-runs check.sh (≈5 min) to verify.
- Swing curve decided (decisions.md): d = swing×80 ticks; Event::tick now stores the warped tick.
- set_pattern_length is non-destructive; polymeter is write-time only (decisions.md).
- StepSequencer per-step strip: Shift+click / right-click / Shift+Enter selects a cell.
