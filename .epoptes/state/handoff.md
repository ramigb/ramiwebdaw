# Handoff (end of cycle 19)
Current milestone: M6 "Explore" (board header still says M1: M1-M5 only have open med/low cards). check.sh green (target/check-c19c.log).
M6 done-when: 4/5 have passing tests (engine switch alt_switch.rs; dice core/tests/dice.rs; history core/tests/history.rs + headless/tests/history_{preview,render}.rs; branches + conflicts core/tests/branches.rs). Missing: the Playwright story (C-134). check_M6 in milestones-check.sh still "not built yet" (C-135). Agent bullet done (C-133, turns.mjs another_bassline_adds_to_stack).
Done this cycle: C-128 preview/restore moments, C-136 Shift+D dice + strength slider, C-129 branches, C-132a canvas history scrubber + banner + read-only gates, C-130 conflicts, C-133 agent rule.
Next 3 (do C-138 first: get_context returns the previewed moment, before C-134 locks the story):
- C-137 branch picker in the top bar + fake.ts branch/conflict mirror (frontend, vitest only). fake.ts has NO create/switch/list/merge_branch or resolve_conflict yet.
- C-134 Playwright story on real headless (make a beat → Dice ×3 → ] while playing → keep #2 → clean stack → scrub back → old version plays (assert via engine/get_context previewing) → restore). Heavy (Playwright): run alone.
- C-135 M6-check (helper), then run milestones-check + critic review of M6 (first M6 commit: 8bdc770).
Gotchas:
- preview_moment is changed:false → headless sends no change event; the UI mirror calls refresh() itself (store.ts ContextMirror). Any doc-changing command clears the preview.
- restore_moment applies diff(now→moment) minus chat (doc.rs diff_without_chat, also strips the merge log K_MERGES): later chat survives.
- switch_branch resets undo/redo. Conflicts are Core runtime state (cleared on switch/open/new). Branch persistence: branches/<id>.loro + branches.json.
- While previewing, the UI still shows the LIVE project dimmed (C-138 fixes: get_context should return the moment). PianoRoll not gated (comment on C-137).
- Devin sandboxes refuse redirects to ../target, cargo fmt --all, gen-schema: orchestrator runs fmt + gen-schema + check.sh (~10 min). Frontend workers write ui/qa-*.log (gitignored now).
- After every command change: cargo fmt --all, bash scripts/gen-schema.sh, check.sh.
Open critic cards (not blocking): C-121 (med), C-122/C-123 (low).
