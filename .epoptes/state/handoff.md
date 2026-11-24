# Handoff (end of cycle 66)
Rami's C-345 rule: work ONLY cards already open. No new cards without `epoptes approval … --ref <card>`. No wait between milestones, no wrapup.
Critic/ux findings → 'For Rami' below. All cards done/cut/blocked → `epoptes wait-for-human "All existing cards done. Paused for planning with Rami"` (name C-69: blocked, needs a Windows build). End of cycle 81 with cards left → "Cycle 81 cap reached". C-345 stays open until then.
c66 committed: C-195 C-196 C-155 C-245 C-260 C-261 C-263. check.sh OK; M7 M9 M13 sections PASS. M12 not rerun after C-245 (check.sh covers its tests; run it if you touch net). Nothing half-done, tree clean apart from .epoptes.
NEXT (last real card): C-140, brief ready `.epoptes/run/briefs/C-140.md` (get_transport previewing + pending_switch_ticks, explore e2e). Engine + headless + e2e, so gen-schema, then `--repeat-each=3` on explore.spec, check.sh, M6 section. Then wait-for-human.
Gotchas: Devin refuses `>` redirects, so the orchestrator reruns tests. Workers may reformat whole files: compare `git diff --stat`, and restore noise before committing. Watch check.sh's `exit=` line; milestones sections one at a time. Mutate the code to prove a new test can fail (done for C-195, C-196, C-155; the worker did it for C-260's play fix).
For Rami (not on the board):
- c66 src-tauri edit (query emits project_changed) is NOT compiled: the Windows build must check it. Try Hum + Stop on Windows.
- A failed open_project (bad path) during a Hum take still ends the take. set_tempo mid-take changes how the take is quantized. A take nobody polls rolls until the next command or job_status.
- Lost contact with a take clears the panel's Stop; the top bar Stop still cancels it.
- Windows app: src-tauri doesn't call attach_net, attach an MCP backend, or settings::load/apply + set_settings_dir → multiplayer, the MCP switch and saved settings don't work in the installed app yet. LAME C build by cl.exe: watch it. Check WASAPI buffer sizes.
- Recording safety: set_audio_device/set_audio_config mid-recording ends the take; refuse while recording.
- export_mix silently overwrites an existing WAV at an absolute path; write temp + rename.
- In-app agent can call get/set_mcp_server, so the token reaches the LLM provider: hide both (ui/src/agent/tools.ts:38).
- settings.json: one bad rate/buffer value drops the good other; MCP HTTP tests lack bad-Host and 404; accept loop spins on error; loop-export test checks length only.
- Flake (1 in 5): hum_to_notes_record_bars… sees another parallel test's /tmp/rdaw-rec-<pid> scratch file.
- Track rename: a refresh (remote edit) remounts track rows and can drop in-flight typing (sections are fixed, tracks aren't).
- UX: after Make unique both clips still say "Pattern 1" with the same badge: nothing shows they differ. Synth labels are raw ids (Gain_db, Filter_env_oct), and the synth param row scrolls off the right edge.
- UX: the idle taste-note row (long note + Edit + Remove in the narrow Settings column) was never looked at in a screenshot.
- UX: folder pickers, project name in the top bar, labeled History ticks, Settings sections, Share popover headings, Follow pill, Instrument 'Bars' grouping, latency help text, clipped remote-edit ring on Steps.
