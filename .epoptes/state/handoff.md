# Handoff (end of cycle 43)
M14 DONE this cycle (milestones-check M14 PASS, critic no high, score line appended; Telegram notify failed: phone unreachable, event recorded).
M14 critic fixes filed: C-284 (med, export signal → mix_offsets_db unwired), C-285 (med, import_taste size cap), C-286..C-289 (low).
Current: M15 multiplayer (cards C-274..C-283). Done: C-274 endpoint/tickets/revoke, C-275 op sync (committed c43, 7 net tests).
M15 done-when status:
- join by ticket ✔ net (invites.rs) · revoked ticket rejected ✔ net · random concurrent edits converge ✔ net (3 in-process peers, sync.rs) · malformed op dropped ✔ net
- missing audio transfers + verifies ✗ (C-276) · undo only local peer ✗ (C-277) · real `rdaw-headless --peer` x3 ✗ (C-278) · Playwright 2 contexts <500 ms ✗ (C-282)
rdaw-net API: Host::bind(HostOptions{local_only}), create_invite, revoke_invites()->Result, enable_sync; SyncDoc trait (version/export_updates/import_remote) + SyncSession::notify_local_change(), stats().dropped_frames, 30 ms tick, host relays.
Next:
1. C-276 blobs (engineer). Brief: iroh-blobs 0.105 or a blob stream on the same ALPN; BLAKE3 verify, 2 GB cap, symphonia probe, never a peer path.
2. C-277 core undo-local test (engineer, can be core-only).
3. C-278 multiplayer commands + headless --peer wiring + C-279 fake.ts handlers (frontend) in the same round. Headless depends on rdaw-net then: run milestones-check M1 after (msvc clippy, ring/rustls C code; lessons).
Gotchas: C-290 flaky headless device_switch_keeps_transport (rerun check.sh once if only it fails; fix it soon, med). VersionVector::encode isn't order-deterministic, compare project JSON not vv bytes. Never hold the doc MutexGuard in a match scrutinee across re-locks (C-275 deadlock). Devin can't redirect into target/ — accept plain exit codes, re-run yourself.
