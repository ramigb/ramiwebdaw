# Handoff (end of cycle 71): everything waits on Rami
M16: D1 check.sh OK (36/36) + M1, M3, M16 milestone checks OK on c71's code; full milestones-check 18/18 last ran in c70. Quit fix and eval safety committed; 100x loops 0 failures.
Blocked: C-348 (his Windows check, 4 steps in its c71 comment), C-347 (key + model ok). C-345 stays open (no new cards).
NEXT, only when he answers: if OPENROUTER_API_KEY is set AND he ok'd a model: 1 smoke eval (hero2 x1, --provider openai_compatible --base-url https://openrouter.ai/api/v1 --model <his>, RDAW_EVAL_OK=1, --max-usd 1), report cost, wait-for-human. Full batch (7 evals + hero3 on a 2nd vendor) only after his go. Never read, copy or --env-file any .env.
If Windows fails: fix inside C-348. If all passes: wrap-up (6) after he says so (he wants to plan first).
Critic c71 (before the fix round, no high): not fixed, left for Rami: no spawn test of the runner's spend loop; `--provider anthropic|openai|google --base-url http://any` sends that key there; a 30 s mid-body stall restarts a download from zero. Parity exception: get/set_mcp_server hidden from the in-app agent.
Gotchas: Devin refuses `>` redirects and gen-schema. Watch check.sh's `exit=`. Loop new in-process test binaries 100x. check.sh wipes target/debug past 30 GB. Stress script: target/c71b-verify.sh.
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
