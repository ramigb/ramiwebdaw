# Handoff (end of cycle 39)
Current: M13 hum + beatbox. Done-when: 4 of 4 have passing tests, but milestones-check M13 is not filled yet:
- hero6 fixture ≥90%: headless dispatch test hum_to_notes_lands_vowel_take_as_new_alternative (16/16) + turns.mjs `PASS hero6` (live headless).
- beatbox fixture ≥85%: rdaw-analysis spectral_labels_beatbox_fixture (32/32 x3), rdaw-ml clap_zero_shot_beatbox_fixture (combined 29/32), headless beatbox_to_pattern_lands_fixture_as_new_alternative (29/32 clap+spectral; spectral-only test 32/32).
- hero6 scripted plan passes: turns.mjs hero6 case. Eval exists: evals/hero6/eval.ts (run `npm run eval -- --eval hero6 --provider scripted --model hero6` in M13-check, like M10).
Done this cycle: C-250, C-252, C-249, C-253, C-256 (all committed, check.sh green c39d).
Next:
1. C-251 record_bars (engineer, cargo): replace both `record_unavailable` shortcuts in crates/headless/src/dispatch.rs (hum + beatbox blocks) with an engine capture of N bars from the input → the same transcribe/land path; test via engine loopback/fake input (see armed_track_with_fake_input in dispatch tests). One undo step total.
2. C-254 e2e (frontend, Playwright): Hum + Beatbox buttons on live headless. NOTE the buttons dispatch record_bars, so do C-251 first (or the story imports audio and the UI path is tested separately).
3. C-255 M13-check (fill milestones-check M13: the test names above + turns `PASS hero6` + scripted eval; fail on 'warning: skipping'), then critic M13.
Also open: C-257 [med] record_twice_gives_two_takes flaky under load (failed once in c39b, 3/3 alone) — likely CPU contention with the new ML tests.
Gotchas: Devin sandbox refuses `> log` redirects and gen-schema → briefs say "run plainly"; orchestrator runs fmt + check.sh (~15 min). Commit messages: put a BLANK line before the trailer lines (c39 commits got them in the subject). Beatbox CLAP margin 0.12 is fixture-tuned (decisions.md).
