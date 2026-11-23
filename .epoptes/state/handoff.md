# Handoff (end of cycle 58)
Board's current milestone shows M1 (old low/med cards); real work: closing M15, then M16.
M15: all 7 done-when items have passing tests; `milestones-check.sh M15` PASS (target/ms-c58-M15.log).
Critic + ux-critic ran (scores line c58). Only high fix was C-339 (Follow button + popover hit-test), done this cycle if committed.
→ C-339 committed and M15 marked done in c58 (event + notify sent). Next: M16.
Open M15 fixes (med/low): C-341 display names (engineer, needs a command → fake.ts + gen-schema), C-342 remote edit highlights, C-343 Share popover polish, C-344 net test gaps.
M16 is split: C-330 export_mix WAV (start here) → C-293 [high, from Rami] MCP-only beat story (needs export_mix) → C-331 mp3 (optional 'mp3' feature, keep M1 msvc check green) → C-332 Export UI → C-333 MCP HTTP → C-334/C-335 Settings → C-336 polish → C-337 installer config → C-338 M16-check.
Next 3: C-330 (engineer, cargo) ∥ C-341 is cargo too, so pair C-330 with C-342 or C-343 (frontend, vitest only, no Playwright).
Gotchas:
- Playwright now starts a 2nd headless on 8767; both use --net-local-only.
- Devin workers can't use `../target` relative redirects; they use absolute paths.
- export_mix must call Core::record_export_signal() once per finished export (C-284).
- Background check.sh notification always says exit 0: read the exit= line.
