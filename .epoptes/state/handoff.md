# Handoff (end of cycle 60)
Current: M16. Rami's C-345 rules it: ONLY M16 cards (C-333..C-336, C-338) + bugs blocking the M16 check. NO new cards.
Critic/ux findings → a "For Rami" list in this handoff. When M16 is done: `epoptes wait-for-human "M16 done. Paused for planning with Rami"`.
M16 done-when status:
- WAV sample-identical: PASS (C-330). MP3 ±1 frame: PASS (C-331, decoded − rendered = 0 frames; tests export_mp3_*).
- MCP-only beat → WAV, every track audible: PASS (C-293).
- hero evals + "Installer built": D4 manual (decisions c60: milestones-check prints "manual: Rami (D4)", doesn't fail).
- check.sh: green at c60 except project.spec locator, fixed + rerun alone (target/qa-C-346-pw.log). Next cycle's first full check covers it.
Done this cycle: C-331 MP3 export, C-346 Project menu (Save/Save as/Open/New, Ctrl+S). M1 msvc check still PASS with LAME.
Next (briefs READY in .epoptes/run/briefs/):
1. C-333 MCP HTTP (engineer, cargo) — brief uses a host-supplied dispatch handle so src-tauri can attach later; default port 4848 (4747 is Pipo's).
2. C-334 Settings commands (engineer, cargo) — AFTER C-333 (same files: command.rs, core.rs, dispatch.rs).
3. C-335 Settings UI (frontend) — after both; write its brief then. ALSO add to it: Export popover Format WAV|MP3 + bitrate (decision c60).
4. C-336 polish, then C-338 M16-check (hero evals + installer = "manual: Rami (D4)").
Gotchas:
- Parity test: a command doc may have only ONE `Example:` line and it must be LAST (cost a check rerun this cycle; now in the C-333/C-334 briefs).
- Playwright wipes ui/test-results (screens too) on every run: run the full e2e right before ux-critic.
- After any Rust command card: gen-schema, fake.ts handler (orchestrator adds for C-333/C-334: set_mcp_server, get_mcp_server, set_input_device, set_audio_config), fmt, full check.sh.
For Rami (not on the board, per C-345):
- src-tauri holds the Dispatcher in a std Mutex and never calls attach_net: multiplayer (and later the MCP HTTP server) may not work in the Windows app. Check in the M15/M16 Windows check.
- mp3lame-encoder builds LAME C code with cl.exe on Windows (feature `mp3`, default-on): watch the Windows build.
