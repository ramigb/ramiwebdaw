# Handoff (end of cycle 8)
M2 "Beat in 60 seconds" current (board header still says M1: only med/low M1 cards remain open).
Done-when: swing 50% ✓ (engine/tests/swing.rs), polymeter 12/16 ✓ (core/tests/step_seq.rs), choke ✓ (engine/tests/pads.rs choke_works_closed_hat_cuts_open_hat), search_samples("kick") ✓ (core/tests/library.rs). Missing: Playwright beat→play→get_pattern (C-57). check.sh green at 559c683.
Done in c8: C-59 add/update/remove_pad + full Pad model (hats choke 1), C-60 engine pad fields + choke, C-61 ui/src/keyboard.ts (noteForCode, FL layout) + F6 focus, C-54 library folders + search_samples + list_library_folders.
C-52 cut (split). New: C-62 preview_sample + audition_note (engine preview voice, no doc change).
Next (pair one cargo task + one vitest-only frontend task per round):
1. C-62 preview/audition (engineer, cargo) ‖ C-56 browser panel (frontend, vitest only: search_samples/list_library_folders/add_library_folder types now exist in ui/src/gen; preview click can wait for C-62 types or land in a follow-up).
2. C-53 default new project (90 BPM, Drums+kit 8 rows, 16-step pattern+clip open).
3. C-57 rest: PC keys → audition_note (+ record at playhead), Playwright story click beat → play → get_pattern; then C-58 M2-check.
Med: C-46 (metronome wrap test) is a cargo task, take it when a cargo slot is free.
Gotchas:
- Folder samples can't go onto pads yet: the doc stores only "kit:<name>" (or later an AudioId). Dropping a folder sample on a pad needs import_audio (M5 command, copy+BLAKE3) pulled forward, or the browser only drags kit samples in M2. Decide when planning C-56 and log it.
- Library folders are runtime-only (not persisted across restarts): shortcut, later card stores them in the app data dir.
- Devin workers can't run `bash scripts/*.sh` or `cd ui` forms; they run the steps manually. Orchestrator runs check.sh (~5 min) to verify.
- Swing/polymeter/pad decisions are in decisions.md.
