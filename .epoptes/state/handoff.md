# Handoff (end of cycle 42)
Current: M14 taste memory. Cards done this cycle: C-266 keep signals, C-269 Settings → Taste UI, C-267 dice taste pull, C-270 agent taste, C-268 headless taste dir + sound centroids.
M14 done-when (4/4 have tests now, need M14-check to prove them together):
- keep high-swing → swing mean shifts: core taste::keeping_high_swing_dice_results_shifts_swing_mean ✔
- dice closer over 500 seeds: core taste::dice_with_profile_is_closer_to_profile_over_500_seeds ✔
- no-leak export: core taste::taste_export_contains_no_paths_names_or_peer_ids ✔
- import → active → agent get_taste: headless import_taste_set_active_get_taste_via_agent_tools + turns.mjs PASS taste ✔
Next:
1. C-271 e2e taste.spec.ts (frontend, Playwright; data-testids in ui/src/TasteSection.tsx: taste-profile-select, taste-note-input/add/remove-<i>, taste-export(-path), taste-import(-path), taste-swing-mean). Headless now uses RDAW_TASTE_DIR=target/e2e-taste under Playwright.
2. C-272 M14-check section in scripts/milestones-check.sh (core taste tests, headless round trip, turns PASS taste, taste.spec.ts title). Then run milestones-check M14 yourself, critic, milestone event + notify.
3. Then M15-plan (C-25).
Gotchas: run `bash scripts/gen-schema.sh` after any command change (Devin can't). Devin's sandbox refuses redirects into ../target from ui/ — accept plain exit codes, verify with check.sh. Dice now changes swing on rhythm/all focus (all existing tests still green).
