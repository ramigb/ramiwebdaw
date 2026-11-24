# Handoff (end of cycle 65)
Rami's C-345 rule: work ONLY cards already open (low + med). No new cards without `epoptes approval … --ref <card>`. No wait between milestones, no wrapup.
Critic/ux findings → 'For Rami' below. All cards done/cut/blocked → `epoptes wait-for-human "All existing cards done. Paused for planning with Rami"` (list cards waiting on approval). End of cycle 81 with cards left → `epoptes wait-for-human "Cycle 81 cap reached"`. C-345 stays open until then.
c65 committed: C-189 C-159 C-160 C-162 C-286 C-287 C-289 C-226 C-228 C-229. check.sh OK; milestones-check M7 M9 M11 M14 PASS. Nothing half-done, tree clean.
NEXT: brief ready `.epoptes/run/briefs/C-195.md` (C-195 + C-196, engine). Then C-140 (explore e2e: expose previewing in get_transport), C-155 (render_and_analyze moment?|branch?), C-245 (push_to_engine plain path), C-260 + C-261 + C-263 (record_bars). C-69 blocked (Windows).
C-260 design hint: capture_bars (dispatch.rs ~2543) holds the dispatcher lock for the whole take (code has a `shortcut:` comment), so a Stop can't get in through the same lock. Run it as a job (StemJobs pattern: `cancel_job`, `job_status`) or use a side AtomicBool cancel + bars-done counter outside the lock, served by the ws/mcp layer. C-261: capture_bars always sets the playhead back to start_tick; only do it when it was stopped. C-263 UI text shows bars done. Log the deviation in architecture.md if kept blocking.
Pairing: one cargo/Playwright task + one vitest-only task (worked in c65: C-286 + C-289-ui). Regenerate gen (gen-schema.sh) right after the Rust half, then drop any `as unknown as Command` cast. Devin refuses `>` redirects: the orchestrator reruns the tests.
Gotchas: wait on background check.sh and read the `exit=` line. Cycle limit 120 min: start round 3 only before ~45 min. Mutate the code to prove a new regression test can fail (done for C-189 and C-160 this cycle).
For Rami (not on the board):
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
