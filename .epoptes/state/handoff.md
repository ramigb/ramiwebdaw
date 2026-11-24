# Handoff (end of cycle 69): C-348 crash fix is UNCOMMITTED on purpose
FIRST: finish C-348 (review). Uncommitted: crates/headless/src/{ml,ml_stub,dispatch}.rs = join ML threads when Dispatcher drops (worker: root cause was a detached CLAP load racing process exit; before: mcp_edit_broadcasts_change crashed 7/100, after: 0/100, host binary 0/200, both my runs). Do NOT stash it: rerun `check.sh` (background, ~13 min). c69's rerun was red: 35/36, first-time story 2 peakDb stayed -96 (first-time.spec.ts:323); alone it passed 5/5. Unknown cause. If red again at the same story, compare with the fix reverted before calling it a flake. Green -> rerun milestones-check M3, commit, C-348 done.
Committed on green: 5c92829 (C-348 wiring + C-347 runner). Its host test can still crash on exit (the uncommitted fix).
D2 sections in c69 on 5c92829: 17 of 18 PASS, M3 FAIL (that crash, target/d2/*.log). Not rerun after the fix.
Not checked: src-tauri never compiled; whether Tauri drops Dispatcher on quit (its run() may exit the process without drops, then the fix does not reach a real app quit); no critic this cycle; a quit during a download waits for the cancel check (per chunk, download.rs:142, not timed).
B (evals): runner supports OpenRouter (--base-url, --max-usd, exit 3). NO real run was made. OPENROUTER_API_KEY was not in the env in c69. .env is deny-read for us and a look was refused: do not read, copy or --env-file any .env; Rami was asked to set the key in the terminal that runs epoptes start. When it is set: 1 smoke eval (hero2, ask for a model id he confirmed or verify it), report the cost, wait for his go, then 7 evals + hero3. If usd is "unknown" the spend cap does not hold: say so before scaling.
When C-348 is committed and nothing else can move: epoptes wait-for-human (key + Windows check).
Waiting on Rami: key; Windows check of C-348 (settings survive restart, invite, MCP edit shows up live). C-345 stays open (no new cards; C-348 was the one he allowed).
Gotchas: Devin refuses `>` redirects and gen-schema. Watch check.sh's `exit=`. 15x stress missed a 7% crash: loop new in-process test binaries 100x. ONNX threads: RDAW_MODELS_DIR=empty avoids the load.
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
