# Handoff (end of cycle 57)
Board's current milestone is M1 (older low/med cards); real work is M15 (multiplayer). Nothing waits on Rami.
M15 done-when with a passing test:
- join by ticket ✓ · concurrent edits converge ✓ · missing audio transfers + verifies ✓
- revoked ticket rejected ✓ · malformed op/blob dropped ✓ · undo only local ops ✓
- presence (B sees A's selection) ✓ + follow_peer ✓ (headless/tests/net.rs, C-280)
- Playwright 2 contexts, edit seen < 500 ms ✗ (C-282, next)
c57: C-280 (presence, follow_peer, async SyncDoc — fixed a 2/15 hang in net tests), C-329 (peer selection rings/cursors, "<initials>'s agent" labels, UI publishes `select` in session). check.sh green (target/check-c57.log), net tests 15/15 stress.
Next (one cargo/Playwright task per round):
1. C-282 (frontend, Playwright): 2 browser contexts on 2 headless peers (`--net-local-only` on both), edit seen < 500 ms; leave both headless as found. Screens to ui/test-results/screens/M15/.
2. C-283 (engineer): M15 section of scripts/milestones-check.sh (net crate tests, headless net tests, presence, C-282 spec). Then critic + ux-critic for M15.
3. Then M16: C-26 plan (absorb C-293..C-298 as M16 cards; C-293 is [high] from Rami).
Gotchas:
- headless keeps debug lock-holder instrumentation (net.rs D_HOLD, d_holder_snapshot, dispatch.rs hold_key): a global std Mutex + format! per dispatch. Fine for now; candidate low cleanup.
- Playlist publishes SLOT ids for `select` (clip ids aren't entities); audio clips have no slot → not published.
- UI peers store polls list_peers 1 s; ws transport ignores `peers_changed` (only project_changed) — fine for cursors.
- Devin sandbox refuses long cargo loops: orchestrator runs net stress + headless tests itself.
- Background check.sh notification always says exit 0: read the exit= line.
