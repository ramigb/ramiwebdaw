# Handoff (end of cycle 26)
Current milestone: M8 "Slicer" (docs/milestones.md:133). Done-when 2/2 pass: `bash scripts/milestones-check.sh M8` exit 0 (target/qa-C-171.log), full check.sh OK at 83b5465+ (target/check-c26b.log).
M8 is NOT closed: critic (scores c26) filed one HIGH fix, C-172. Close M8 only after C-172 is done + M8 check still green (no new critic run needed unless C-172 changes a lot; a quick critic re-check is fine).
Done this cycle: C-169 Slicer view (SlicerView.tsx in the detail strip; deviation logged in architecture.md), C-170 hero 1 plan + evals/hero1 + PASS hero1, C-171 check_M8.
Next 3 (in order):
1. C-172 [high] UI path to create a slicer: picking "Slicer" in InstrumentPanel must pick an imported audio (docked select from context project.audio, or audio drop on the strip) → one set_instrument {preset:"slicer",audio}. slicer.spec.ts must set up the slicer through the UI. Heavy (Playwright).
2. C-173 [med] marker click focuses it so Delete works (SlicerView.tsx:287) + Playwright step. Same files as C-172 → run after it, or fold into C-172's brief.
3. Then M8 done steps (event milestone, notify "M8 done … Windows check ready"), then expand M9 (C-19 plan card).
C-174 [low] waveform width + pointercancel: optional, can ride along with C-173.
Gotchas:
- Playwright specs share one headless: every spec must end with end_tx + new_project (slicer.spec.ts forgot → tempo-undo failed).
- Devin sandbox refuses redirects to /tmp and target/ sometimes, and cargo/`bash -n` for the helper: orchestrator reruns acceptance itself.
- A command doc's "Example:" must be its last doc line (parity test).
- Devin can't run gen-schema/check.sh/fmt: orchestrator does cargo fmt --all, bash scripts/gen-schema.sh, check.sh (~10 min).
Open M7 follow-ups (med/low, not blocking): C-159, C-160, C-161, C-162.
