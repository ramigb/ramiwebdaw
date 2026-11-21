# Handoff (end of cycle 17)
M5 DONE (milestone event recorded; Telegram notify failed: phone unreachable, dashboard has it). check.sh green (target/check-c17b.log), milestones-check M4 + M5 PASS.
Current milestone: M6 "Explore" (board header still says M1: M1-M5 only have open med/low cards). 0/5 done-when items pass; check_M6 is still "not built yet".
M6 cards, in order: C-125 M6-1 core stack commands (engineer, FIRST: everything else builds on it) → C-126 M6-2 engine quantized switch → C-127 M6-3 dice → C-128 M6-4 history preview/restore → C-129 M6-5 branches + merge → C-130 M6-6 conflicts. Frontend: C-131 stack UI (after C-125 lands + schema regen), C-132 scrubber + branch picker (after C-128/C-129), C-133 agent rule, C-134 Playwright story, C-135 M6-check (helper).
Next 3: C-125 (engineer, alone with cargo) + in parallel C-133's system prompt part only if it doesn't need new tools; then C-126 + C-131 (frontend vitest only, no Playwright while cargo runs).
Open critic cards (not blocking): C-121 decoded-audio cache bound (med), C-122/C-123/C-124 low.
Gotchas:
- Devin sandboxes often refuse redirects, ffmpeg, tsc, `bash -n`: the orchestrator re-runs checks itself (check.sh ~10 min).
- After every command/query change: cargo fmt --all, bash scripts/gen-schema.sh, then check.sh. Hard-coded tool-name lists: crates/headless/src/schema.rs + dispatch.rs; also ui/src/transport/fake.ts command list.
- Slot already has variants/active/keeper in the doc (doc.rs:96, materialize ~2593): M6-1 adds the commands, not the data model.
- Audio: one decoder in crates/core/src/media.rs (gapless on). Headless audio cache must never evict (C-121 is about this).
