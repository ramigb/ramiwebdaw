# Handoff (end of cycle 55)
Rami lifted the M15 pause (C-326, done): M15 runs now; his Windows-check results arrive as feedback. Nothing waits on him.
M15 (multiplayer) progress — done-when items with a passing test:
- join by ticket ✓ (net/tests/invites + headless/tests/net three_headless_peers_join_and_converge)
- random concurrent edits converge ✓ (net/tests/sync + headless 3-peer test)
- missing audio transfers + verifies ✓ (net/tests/blobs + headless missing_audio_reaches_joined_peer)
- revoked ticket rejected ✓ · malformed op/blob dropped ✓ (sync + blobs tests)
- undo only local peer's ops ✓ (core/tests/undo.rs, C-277)
- Playwright 2 contexts, edit seen < 500 ms ✗ (C-282)
c55 done: C-94, C-277, C-276 (hand-rolled blob stream, Deviation logged), C-278 (5 tools; follow_peer moved to C-280), C-279 (fake.ts). check.sh green (target/check-c55b.log).
FIRST: C-327 [high] — milestones-check M1 FAILS since C-278 (iroh → ring needs lib.exe in the msvc type check). Brief ready: .epoptes/run/briefs/C-327.md (copy the `ml` optional default feature for rdaw-net). Verify: milestones-check M1 + check.sh.
Next (one cargo/Playwright task per round):
1. C-327 (engineer, cargo) — can pair with C-281 (frontend, vitest only: Share button + avatars against fake.ts).
2. C-280 presence + follow_peer (engineer), then C-282 Playwright 2 contexts on 2 headless peers (needs `--net-local-only` on both rdaw-headless processes), then C-283 M15-check.
Gotchas:
- join REPLACES the live project and discards unsaved local work (tools.json description says so). C-281's UI must confirm before join ("Your unsaved project will be replaced") — mention it in the brief.
- headless net.rs: SyncDoc adapter takes the tokio dispatcher lock via block_in_place (multi_thread runtime only); notify_local_change is spawned off the lock (deadlock otherwise).
- fetch_missing does not retry a failed blob until the next remote import; fine for tests, maybe a follow-up.
- blob body reads have no per-read timeout (a stalling peer hangs that fetch task only).
- Devin sandbox refused `cargo test -p rdaw-headless` (C-278) and `>` redirects: the orchestrator runs headless tests itself. New tools need: test name lists in dispatch.rs + schema.rs tests, gen-schema, and fake.ts handlers in the same round.
- Background check.sh notification always says exit 0: read the exit= line.
