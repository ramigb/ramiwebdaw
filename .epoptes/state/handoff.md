# Handoff (end of cycle 68): waiting for Rami
c68: only answered C-347 (what do you want me to do): Windows steps 1-3 + question A (wire src-tauri: settings under C-69, net + MCP = one new card, only after his yes) + question B (paid hero evals; dry run: 7 evals × ≤50 tool calls; smoke 1 first). Nothing built or checked. His reply comes as a comment on C-347. Wiring hint: src-tauri/src/lib.rs run() holds a std::Mutex; attach_net needs Arc<tokio::Mutex>; settings must load before start_audio.
All cards done, cut or blocked except C-69 (blocked: installed app must call set_settings_dir + load_settings, needs a Windows build). C-345 stays open on purpose (Rami's no-new-cards rule). M6: the last card, C-140, is done. M6 was marked done in c20; its milestone event was not sent again.
c67: C-140 (get_transport previewing + pending_switch_ticks, explore story). check.sh OK, M6 section PASS. Not rerun this cycle: the other milestones-check sections (M7 M9 M13 passed in c66), so D2 as a whole has not been run in one go. No critic this cycle (C-140 was a med fix, last M6 review had no high).
NEXT: read his C-347 reply. Windows failures first, then A if yes, then a full milestones-check run one section at a time.
Gotchas: Devin refuses `>` redirects and gen-schema; run those yourself. Watch check.sh's `exit=` line. One milestones section at a time. Doc-comment `Example:` must hold only the call (parity test), put replies on a `Reply:` line above.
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
