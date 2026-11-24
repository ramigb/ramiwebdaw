# SEALED: Phase 0 job (final handoff, cycle 72, 2026-11-24)
Rami sealed this job. Kept for history only: don't resume it. New feature work happens outside this harness.
Cycle 72 was stopped by Rami during milestones-check (M11); a Claude Code session finished the wrap-up by hand.
D1 check.sh: OK, exit 0, 36/36 stories (c72). D2 milestones-check: exit 0, M0..M16 incl. M14.5, 18/18 (rerun outside the harness). Both on code commit 6cab344, no code changed since.
D3 final critic c72: no high; scores 8/8/8/8, ux 7 (ux from code and test reading, not screens).
D4 NOT verified: no record of the Windows check (C-348, 4 steps in docs/windows-check.md) or of an installer build. C-347: Rami closed it; they test with a real agent in normal use. No real-LLM eval was run.
Critic c72, not fixed:
- med: check_M0 relies on exit codes only; a deleted or renamed M0 test would still pass.
- med: model tests (M11-M13) print 'warning: skipping' and pass without models; check.sh doesn't notice (milestones-check does).
- low: check_M12 never runs the hero4 eval; check_M8 accepts any '1 passed'; the mcp_beat audibility check may be skewed by the master limiter.
- low: right-click gestures (remove slice marker, audio-clip menu, edit step): visible-button equivalents not confirmed.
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
