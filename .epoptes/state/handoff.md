# Handoff (end of cycle 63)
Rami's C-345 rule: work ONLY cards already open (M1..M14, low + med). No new cards without `epoptes approval … --ref <card>`. No wait between milestones, no wrapup.
Critic/ux findings → 'For Rami' below. All cards done/cut/blocked → `epoptes wait-for-human "All existing cards done. Paused for planning with Rami"` (list cards waiting on approval). End of cycle 81 with cards left → `epoptes wait-for-human "Cycle 81 cap reached"`. C-345 stays open until then.
c63 done: C-341, C-342, C-344 (M15 cards all closed), C-193, C-262, C-45, C-227. C-69 blocked (Windows).
M15/M16 stay marked done. M9 and M13 milestones-check sections changed (text only, bash -n ok; run_M9/M13 in the next full milestones-check). Not rerun: scripts/milestones-check.sh.
Next: M1 C-47, C-48 (engineer, can be one brief); M2 C-66 (frontend + headless contract test); M3 C-96 + C-97 (tests); then C-99, C-111, C-123 … in board order. Batch small same-crate cards into one brief.
Pairing: one cargo/Playwright task + one vitest-only or script task. Devin often refuses cargo test: the orchestrator runs it. Regenerate gen + fake.ts in the same round as a new command.
Gotchas: one `Example:` line per command doc, last. Playwright wipes ui/test-results: copy screens to target/. Wait on background check.sh, read the `exit=` line. Bash cwd drifts after `cd ui`: use absolute paths.
For Rami (not on the board):
- Windows app: src-tauri doesn't call attach_net, attach an MCP backend, or settings::load/apply + set_settings_dir → multiplayer, the MCP switch and saved settings don't work in the installed app yet. LAME C build by cl.exe: watch it. Buffer size is now clamped to the device range (was Default): check WASAPI.
- Recording safety: set_audio_device/set_audio_config mid-recording ends the take; refuse while recording (dispatch.rs ~1772).
- export_mix silently overwrites an existing WAV at an absolute path outside the project/library (dispatch.rs:875); write temp + rename.
- In-app agent can call get/set_mcp_server, so the token reaches the LLM provider: hide both (ui/src/agent/tools.ts:38).
- settings.json: one bad rate/buffer value drops the good other; MCP HTTP tests lack bad-Host and 404; accept loop spins on error; loop-export test checks length only.
- Flake (1 in 5): hum_to_notes_record_bars… sees another parallel test's /tmp/rdaw-rec-<pid> scratch file.
- UX: folder pickers (save, export, sample folders), project name in the top bar, labeled History ticks, Settings sections, Share popover headings, Follow pill, Instrument 'Bars' grouping, latency help text.
- UX: remote-edit ring around the Steps grid is clipped left/right (outline at the panel edge).
