# Handoff (end of cycle 50)
M14.5 (board M14B) DONE since c48. c50 closed C-322, C-325 (M14B polish), C-191 (section rename flake = real bug, fixed in Playlist.tsx), C-290 + C-311 (headless test flakes). check.sh green (target/check-c50b.log, 28 Playwright) before C-290; C-290 is test-only, headless lib 43/43 + clippy clean.
WAITING ON RAMI: his M14.5 Windows check. M15 (C-276..C-283) stays paused until he reports back (C-291 + decisions.md c44). Don't start M15 cards.
Windows-only bits to mention when he checks: Taste Export…/Import… open native dialogs (capability dialog:allow-save).
Next (one heavy process per round):
1. C-284 [med] core: export → taste record_mix_offset + save_active (engineer, cargo, rdaw-core tests).
2. C-285 [med] core: import_taste size cap 1 MiB (engineer; can go in the SAME brief as C-284 — both core/taste, one cargo run).
3. Then med cards with no M15 dependency, e.g. C-259 (Hum 'Snap to key' checkbox, frontend vitest — can pair with a cargo card), C-46 (engine metronome test), C-216 (fill_from_curve overlap).
Possible follow-ups (not carded): track rename input has the same remount-on-refresh issue as sections had (TrackView has nested arrays; needs a keyed approach). '+ Automation' is now icon-only '+' — if ux-critic flags it, consider a tooltip-like label.
When all non-M15 med work is gone and Rami is silent: epoptes wait-for-human for the M14.5 Windows check.
Gotchas: Devin workers can't redirect `>` — rerun acceptance yourself. Text never below 12 px (theme.css). Background Bash notifications say exit 0 even when check.sh failed: read the `exit=` line. Foreground `timeout 900 bash scripts/check.sh` fits (≈ 9 min).
