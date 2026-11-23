# Handoff (end of cycle 64)
Rami's C-345 rule: work ONLY cards already open (low + med). No new cards without `epoptes approval … --ref <card>`. No wait between milestones, no wrapup.
Critic/ux findings → 'For Rami' below. All cards done/cut/blocked → `epoptes wait-for-human "All existing cards done. Paused for planning with Rami"` (list cards waiting on approval). End of cycle 81 with cards left → `epoptes wait-for-human "Cycle 81 cap reached"`. C-345 stays open until then.
c64 committed: C-47 C-48 C-66 C-97; C-96 C-99 C-141 C-218 C-221 C-243 C-288; C-111 C-123 (+ the C-344 flake fix). Nothing half-done, tree clean.
NEXT, first: C-189 (reopened). Brief ready: `.epoptes/bin/worker.sh fix C-189 .epoptes/run/briefs/C-189.fix9.md`; then `npm run e2e -- mixer.spec.ts --repeat-each=10`. Until it lands, check.sh can go red on mixer.spec at random.
Then: C-140 (explore e2e), C-155, C-159 + C-160 + C-162 (engine batch, one brief), C-195 + C-196, C-226 + C-228 + C-229 (ml), C-245, C-260/261/263 (record_bars), C-286/287/289 (taste). C-69 blocked (Windows).
M1 milestones-check passed in c64 (incl. Windows clippy of the new cpal error code). Not rerun: full milestones-check.sh (M9, M13 text changed in c63).
Pairing: one cargo/Playwright task + one vitest-only or script task. Devin often refuses cargo test or `>` redirects: the orchestrator runs it. Regenerate gen + fake.ts in the same round as a new command.
Gotchas: one `Example:` line per command doc, last. Playwright wipes ui/test-results: copy screens to target/. Wait on background check.sh, read the `exit=` line. 3 rounds + check.sh reruns = ~1h50; the cycle limit is 120 min, so start round 3 only before ~45 min.
For Rami (not on the board):
- Windows app: src-tauri doesn't call attach_net, attach an MCP backend, or settings::load/apply + set_settings_dir → multiplayer, the MCP switch and saved settings don't work in the installed app yet. LAME C build by cl.exe: watch it. Check WASAPI buffer sizes.
- Recording safety: set_audio_device/set_audio_config mid-recording ends the take; refuse while recording.
- export_mix silently overwrites an existing WAV at an absolute path; write temp + rename.
- In-app agent can call get/set_mcp_server, so the token reaches the LLM provider: hide both (ui/src/agent/tools.ts:38).
- settings.json: one bad rate/buffer value drops the good other; MCP HTTP tests lack bad-Host and 404; accept loop spins on error; loop-export test checks length only.
- Flake (1 in 5): hum_to_notes_record_bars… sees another parallel test's /tmp/rdaw-rec-<pid> scratch file.
- Track rename: a refresh (remote edit) remounts track rows and can drop in-flight typing (sections are fixed, tracks aren't).
- UX: after Make unique both clips still say "Pattern 1" with the same badge: nothing shows they differ. Synth labels are raw ids (Gain_db, Filter_env_oct), and the synth param row scrolls off the right edge.
- UX: folder pickers, project name in the top bar, labeled History ticks, Settings sections, Share popover headings, Follow pill, Instrument 'Bars' grouping, latency help text, clipped remote-edit ring on Steps.
