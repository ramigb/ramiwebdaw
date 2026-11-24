# Handoff (end of cycle 70): two safety fixes left, briefs ready
M16: D1 (check.sh 36/36) and D2 (milestones-check 18/18) were green in c70 on eb15945's code. Exit crash fixed: 0/100 (was 7/100).
Story 2 flake (c69 red): test polled a blip meter once a second; now 50 ms (one line in first-time.spec.ts). Same pattern still at lines 168, 171, 503, 587, 611: not changed, no flake seen there.
NEXT (dispatch in this order, one heavy at a time; they own disjoint files, C-347 is vitest only so both may run in one round):
 1. C-348 (todo): .epoptes/run/briefs/C-348-quit.md = quit hook in src-tauri, ureq timeouts, a test for ml::shutdown, Deviations line.
 2. C-347 (doing): .epoptes/run/briefs/C-347-safe.md = spend cap and batch stop fail closed. Worker ids: use fresh card ids (C-347-safe, C-348-quit).
 3. Then check.sh + milestones-check M3 + M16 and commit; comment on both cards; then epoptes wait-for-human (key + Windows check + model id).
Do NOT run any eval before 2 is done, even if OPENROUTER_API_KEY is set (it was not in c70). Then: 1 smoke eval (hero2), report cost, wait for his go, then 7 evals + hero3. Never read, copy or --env-file any .env.
Critic c70 (two commits only): no high, no deadlock found. Not checked: src-tauri compiling; a real Windows quit.
Waiting on Rami: Windows check of C-348. C-345 stays open (no new cards).
Gotchas: Devin refuses `>` redirects and gen-schema. Watch check.sh's `exit=`. 15x stress missed a 7% crash: loop new in-process test binaries 100x. check.sh wipes target/debug past 30 GB. ONNX threads: RDAW_MODELS_DIR=empty avoids the load.
For Rami (not on the board):
- A failed open_project (bad path) during a Hum take still ends the take. set_tempo mid-take changes how the take is quantized. A take nobody polls rolls until the next command or job_status.
- Lost contact with a take clears the panel's Stop; the top bar Stop still cancels it.
- Recording safety: set_audio_device/set_audio_config mid-recording ends the take; refuse while recording.
- export_mix silently overwrites an existing WAV at an absolute path; write temp + rename.
- settings.json: one bad rate/buffer value drops the good other; MCP HTTP tests lack bad-Host and 404; accept loop spins on error; loop-export test checks length only.
- Flake (1 in 5): hum_to_notes_record_bars… sees another parallel test's /tmp/rdaw-rec-<pid> scratch file.
- Track rename: a refresh (remote edit) remounts track rows and can drop in-flight typing (sections are fixed, tracks aren't).
- UX: after Make unique both clips still say "Pattern 1" with the same badge: nothing shows they differ. Synth labels are raw ids (Gain_db, Filter_env_oct), and the synth param row scrolls off the right edge.
- UX: the idle taste-note row (long note + Edit + Remove in the narrow Settings column) was never looked at in a screenshot.
- UX: folder pickers, project name in the top bar, labeled History ticks, Settings sections, Share popover headings, Follow pill, Instrument 'Bars' grouping, latency help text, clipped remote-edit ring on Steps.
