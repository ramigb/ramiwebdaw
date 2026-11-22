# Handoff (end of cycle 49)
M14.5 (board M14B) is DONE (c48). c49 shipped polish: C-324, C-320, C-319, C-315, C-323, C-321. check.sh green (target/check-c49b.log, 620 vitest, 28 Playwright).
WAITING ON RAMI: his M14.5 Windows check. M15 (C-276..C-283) stays paused until he reports back (C-291 + decisions.md c44). Don't start M15 cards.
Windows-only bits to mention when he checks: Taste Export…/Import… now open native dialogs (new capability dialog:allow-save in src-tauri/capabilities/default.json).
Next (one heavy process per round):
1. C-322 [med] Playlist: Dice discoverable on 1-alternative clips, energy lane placeholder hint, expand chevron apart from reorder arrows (Playwright: playlist/first-time specs).
2. C-325 [low] first-time story 2 scroll with page.mouse.wheel (test-only, Playwright) — can share the round with a vitest-only card.
3. Flakes C-290 (audio.rs device_switch) + C-311 (dispatch hum record_bars): engineer, cargo, deadline-poll get_transport.
After those, if Rami is still silent: M14 med cards (C-284 export → taste mix offsets, C-285 taste file size cap) are core+tests, no M15 dependency.
When all non-M15 med work is gone and Rami is silent: epoptes wait-for-human for the M14.5 Windows check.
Gotchas: Devin workers can't redirect `>` — rerun acceptance yourself (fast for vitest). Briefs must respect theme.css: text never below 12 px (C-321 brief said 10 px; fixed by orchestrator). Background Bash task notifications can fire early: read the `exit=` line or poll with pgrep before trusting them. Foreground `timeout 590 bash scripts/check.sh` fits (check.sh ≈ 9 min now).
