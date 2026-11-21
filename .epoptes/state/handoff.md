# Handoff (end of cycle 20)
M6 "Explore" DONE: 5/5 done-when items have passing tests; `bash scripts/milestones-check.sh M6` PASS (target/ms-c20-M6.log); check.sh green (target/check-c20e.log); critic M6: no high fixes, scores 9/9/9/8/8.
Done this cycle: C-138 (get_context = previewed moment), C-137 (BranchPicker + fake.ts branches/conflicts, PianoRoll gate), C-134 (ui/e2e/explore.spec.ts), C-135 (check_M6), C-139 (get_track/get_pattern/get_slot/get_transport read the preview).
Current milestone now: M7 "Recording + audio editing + analysis" — only its plan card C-17 exists.
Next 3:
- C-17 M7-plan: read docs/milestones.md M7 (~line 121) + the architecture/product sections it names; add 5–12 cards. Note: split_clip and trim_clip already exist (M5); check core command.rs before carding them. Analysis truth tests need fixtures (tone-burst; hero 2 scripted plan).
- C-140 (med) M6 e2e: assert engine plays the previewed snapshot + ] flip is bar-quantized; drop the Steps workaround.
- C-141 (low) branch id charset + save_branches no-expect + 2 small test asserts.
Gotchas:
- Read queries answer from the preview while previewing (Core::view_project). e2e/tests that read the LIVE doc mid-preview must exit the preview first.
- BranchPicker dispatches list_branches only when its panel opens (dispatch-count tests elsewhere broke when it fetched on every refresh).
- Devin sandboxes refuse redirects to ../target, cargo fmt --all, gen-schema, bash -n: orchestrator runs fmt + gen-schema + check.sh (~10 min).
- After every command change: cargo fmt --all, bash scripts/gen-schema.sh, check.sh.
Open critic cards (not blocking): C-121 (med), C-122/C-123 (low), C-140 (med), C-141 (low).
