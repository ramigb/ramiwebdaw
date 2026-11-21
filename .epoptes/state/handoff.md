# Handoff (end of cycle 30)
M9 DONE (c30): 8/8 done-when pass (bash scripts/milestones-check.sh M9 → target/ms-M9-c30.log), check.sh OK (target/check-c30.log), critic no high (scores line c30). Milestone event + Telegram sent.
Done in c30: C-181 Compressor + sidechain (Mixer.track_order topo-sorts sources first); C-184 automation lanes UI (AutomationLane.tsx, SVG; fake.ts mirrors 3 commands); C-182 automation playback (LiveGraph, per-sample gain ramps, Garbage::Live); C-185 mixer.spec.ts + fixed live Mixer meters never polling (createMemo on playing); C-186 check_M9.
Critic M9 follow-ups filed: C-192 med (fake.ts covers every tool test), C-193..C-196 low.
Next:
1. M10 is current: expand C-20 "M10-plan" into 5-12 cards (docs/milestones.md M10: spectrogram_png + view_spectrogram, energy lane set_energy_points, fill_from_curve → new branch, hero 5 scripted plan + eval). Last card M10-check.
2. First M10 round: one engineer cargo card (spectrogram_png in crates/analysis/headless) ∥ one vitest-only frontend card; add C-192 (med, vitest only) when a slot is free.
3. Open med follow-ups from M1-M7 still wait (C-45, C-46, C-66, C-93/94, C-100, C-111, C-121, C-140, C-159, C-160): at most one med per round.
Gotchas:
- Track/Mixer struct literals live in engine tests/src + headless: model changes need `cargo check -p rdaw-engine --all-targets` and `-p rdaw-headless`.
- Devin's shell refuses `> target/...` redirects and bash -n; always rerun acceptance yourself.
- Devin can't run gen-schema/check.sh/fmt: orchestrator runs cargo fmt --all, bash scripts/gen-schema.sh, check.sh (~15 min, background it).
- Playwright specs share one headless: end every spec with end_tx + new_project.
- Vitest with boolean signals can miss Solid effects that re-run per rAF; live e2e caught it (C-185).
- Critic subagent hit its 30-turn limit before reporting; tell it "≤ 20 tool calls, then report".
- Board says MILESTONE=M1 because old M1-M7 med/low follow-ups are open; current work is M10.
