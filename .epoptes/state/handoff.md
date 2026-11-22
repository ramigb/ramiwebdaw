# Handoff (end of cycle 44)
CURRENT: M14.5 "Usable by a first-time user" (board id M14B; script id M14.5 → check_M14_5, still the "not built yet" placeholder). 0/4 done-when stories exist yet.
M15 (C-276..C-283) PAUSED until M14.5 is done + Rami's Windows check (C-291). M16 cards C-293..C-298 are todo M16; C-26 must absorb them.
Done c44: C-100 audition on every instrument · C-302 Mixer strips · C-300 Piano keys/ruler · C-304 AudioFile.order + model::latest_audio · C-299 Settings side panel · C-301 Steps pad strip (ui/src/padSelection.ts, ui/src/steps.css).
Next (in order, watch file clashes):
1. C-303 Import picker: runs ALONE (installs npm @tauri-apps/plugin-dialog + cargo tauri-plugin-dialog; capabilities in src-tauri/capabilities/default.json; THIRD_PARTY.md). Browser.tsx latestAudio + fake.ts seedAudio/get_context must use `order` (C-304 left them). Then run `bash scripts/milestones-check.sh M1` (msvc lesson) and flag the plugin for Rami's Windows check.
2. C-305 hint + labels + icon-button aria scan (App top bar, HistoryScrubber, Playlist "+ lane") with C-306 F5 + raw-error sweep (keys.ts + r.error.message sites; InstrumentPanel `shortErr` from C-301 is only trimmed raw text → make actionable). Split files so they're disjoint.
3. C-307 stories 1+2, then C-308 stories 3+4, then C-309 check + ux-critic.
Leftover: app.css `.step-row-len` unused since C-301 (delete in C-305).
Gotchas: every UI card can break an e2e spec: grep ui/e2e for its selectors. "Hear it" in WSL = meters/render, not audio out; story 4 must fail without the reverb send. C-290 flaky device_switch test (rerun check.sh once).
