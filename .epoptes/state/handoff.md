# Handoff (end of cycle 18)
Current milestone: M6 "Explore" (board header still says M1: M1-M5 only have open med/low cards). check.sh green (target/check-c18c.log).
M6 done-when: 2/5 have passing tests (engine switch: crates/engine/tests/alt_switch.rs; dice: crates/core/tests/dice.rs). History, branches, Playwright story: not yet. check_M6 in milestones-check.sh still "not built yet" (C-135).
Done this cycle: C-125 stack commands + get_slot, C-126 engine quantized switch, C-131 stack badge/popover/[ ]/Ctrl+Shift+D, C-127 dice, C-124 docs.
Next 3:
- C-128 history moments (engineer, cargo): list_history exists already (command.rs ListHistory); add preview_moment / restore_moment.
- C-136 Shift+D dice + strength slider (frontend, vitest only: can run next to C-128). Needs a dice mirror in fake.ts.
- C-129 branches + merge (engineer), then C-130 conflicts; C-132 scrubber + branch picker after C-128/C-129; C-133 agent rule; C-134 Playwright story; C-135 M6-check last.
Gotchas:
- Engine: set_project_quantized(project, quantum_ticks) holds a pending swap; stop/seek apply it at once; plain set_project while pending keeps the switch frame. Core: take_last_switch() is consumed in headless push_to_engine only for SetActiveAlternative.
- Dice: pure crates/core/src/dice.rs mutate(); seed omitted → derived from id counter and returned. fake.ts has no dice yet (C-136).
- Popover = ui/src/StackPopover.tsx, anchored (no floating window). `[`/`]` act on the first selected pattern clip.
- Devin sandboxes often refuse redirects to ../target, cargo fmt --all, gen-schema: orchestrator runs fmt + gen-schema + check.sh (~10 min) itself.
- After every command change: cargo fmt --all, bash scripts/gen-schema.sh, check.sh. Name lists: crates/headless/src/{schema.rs,dispatch.rs} + ui/src/transport/fake.ts COMMANDS/QUERIES.
Open critic cards (not blocking): C-121 (med), C-122/C-123 (low).
