# Handoff (end of cycle 27)
M8 DONE this cycle (C-172 Slicer from UI, C-173 marker Delete, C-174 polish; milestone event + Telegram sent).
Current milestone: M9 "Mixer + effects + automation" (docs/milestones.md:142). Done-when 0/8 pass (no DSP yet). M9-check section not filled.
Done in M9: C-175 model only — Strip/Effect/ReturnBus in the doc (crates/core/src/model.rs, effects.rs, doc.rs), default 2 returns + master limiter -0.3, get_context shows strips, tests/mixer.rs. check.sh OK at 9f7d511 (target/check-c27b.log).
Next 3 (in order, engineer cards are sequential: one cargo at a time):
1. (C-187 strip commands DONE in c27 round 3, check.sh OK target/check-c27c.log.) Next: C-176.
2. C-176 M9-2 effect commands + list_effect_kinds + FULL effect param table (min/max/unit; C-175 only added defaults for reverb/delay/limiter in effects.rs) + sidechain cycle error.
3. C-178 M9-4 engine per-track buses + strip graph + get_meters query (brief must say: add a Deviations line in architecture.md for get_meters). Then C-179..C-182 DSP cards, then UI C-183/C-184 (can pair with engine cards: vitest only).
C-177 automation core can run anytime after C-176.
Gotchas:
- Struct literals of Track/Project live in engine tests (compile.rs:1114, tests/engine_m1.rs): any model change must allow field additions there + `cargo check -p rdaw-engine --all-targets` in acceptance.
- Devin often can't run commands (C-174 worker ran nothing): rerun acceptance yourself.
- Playwright specs share one headless: end every spec with end_tx + new_project.
- Devin can't run gen-schema/check.sh/fmt: orchestrator does cargo fmt --all, bash scripts/gen-schema.sh, check.sh (~20 min incl. Playwright).
- Board says MILESTONE=M1 because old M1-M7 follow-up cards are open; current work is M9.
Open med/low follow-ups M1–M7 (not blocking): C-45..C-49, C-66, C-69, C-93, C-94, C-96, C-97, C-99, C-100, C-111, C-113, C-121, C-123, C-140, C-141, C-155, C-159..C-162.
