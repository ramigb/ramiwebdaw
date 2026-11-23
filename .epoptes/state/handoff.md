# Handoff (end of cycle 62)
M16 is DONE (milestones-check M16 + M1 PASS; hero evals + installer = manual D4). Rami's C-345 comment rules what's next:
work ONLY cards already open (M15 first, then M1..M14, low + med). No new cards without `epoptes approval … --ref <card>`. No wait between milestones, no wrapup.
Critic/ux findings → 'For Rami' below. All cards done/cut/blocked → `epoptes wait-for-human "All existing cards done. Paused for planning with Rami"` (list cards waiting on approval). End of cycle 81 with cards left → `epoptes wait-for-human "Cycle 81 cap reached"`. C-345 itself stays open until then.
Next: M15 C-341 (engineer: set_display_name + Share field; fake.ts + gen by orchestrator), C-342 (frontend: edit flash in peer color), C-344 (engineer, net tests; stress net 15×). Then M1 C-45, C-47, C-48, M2 C-66, C-69…
C-69 is likely absorbed by C-334 (settings.json persists folders): verify what src-tauri lacks, then close or block (Windows).
C-193/C-262 are milestones-check.sh edits (helper, can pair with a cargo card). C-227/C-45 need Windows: approval/block per C-345 point 4.
Gotchas: one `Example:` line per command doc, last. Playwright wipes ui/test-results: copy screens to target/ before ux-critic. Devin refuses cargo test + `bash -n`: orchestrator runs them. Wait on background check.sh with `tail --pid`.
For Rami (not on the board):
- Windows app: src-tauri doesn't call attach_net, attach an MCP backend, or settings::load/apply + set_settings_dir → multiplayer, the MCP switch and saved settings don't work in the installed app yet. LAME C build by cl.exe: watch it. Buffer size is now clamped to the device range (was Default): check WASAPI.
- Recording safety: set_audio_device/set_audio_config mid-recording ends the take; refuse while recording (dispatch.rs ~1772).
- export_mix silently overwrites an existing WAV at an absolute path outside the project/library (dispatch.rs:875); write temp + rename.
- In-app agent can call get/set_mcp_server, so the token reaches the LLM provider: hide both (ui/src/agent/tools.ts:38).
- settings.json: one bad rate/buffer value drops the good other; MCP HTTP tests lack bad-Host and 404; accept loop spins on error; loop-export test checks length only.
- Flake (1 in 5): hum_to_notes_record_bars… sees another parallel test's /tmp/rdaw-rec-<pid> scratch file.
- UX: folder pickers (save, export, sample folders), project name in the top bar, labeled History ticks, Settings sections, Share popover headings, Follow pill, Instrument 'Bars' grouping, latency help text.
