# Handoff (end of cycle 2)
Milestone M0: C-1..C-7 done (7/11 incl. plan). Done-when items passing: 2/3 — property tests (C-4: crates/core/tests/properties.rs) and MCP stdio smoke (C-6: crates/headless/tests/transports.rs). Playwright story (C-9) left.
Built this cycle: sync surface on Core (version/export_updates/import_remote/fork); ui/ SolidJS scaffold (docked shell, theme.css, Transport + FakeTransport); schema export (rdaw-headless --dump-schema → ui/src/gen, scripts/gen-schema.sh, scripts/check-schema.sh, parity test); rdaw-headless --ws / --mcp-stdio / --project. check.sh now runs fmt, clippy, cargo test, schema freshness, ui typecheck, vitest (~3 min).
Next cards, in order:
1. C-27 (frontend): WsTransport (protocol: send {id,cmd|query,args}; reply {id,ok,value,changed} or {id,ok:false,error}; push {"event":"project_changed"}; default ws://127.0.0.1:8765, `rdaw-headless --ws` prints `listening ws://<addr>`), TauriTransport (invoke "dispatch"/"query" + listen "project_changed"; needs @tauri-apps/api npm dep), tempo field, undo/redo buttons + Ctrl+Z / Ctrl+Shift+Z, types from ui/src/gen/types.ts. Store = read-only mirror re-queried on project_changed. ALSO set FakeTransport default tempo 120 → 90 (ui/src/transport/fake.ts:34) to match core.
   C-8 (src-tauri code only) can run in the same round: it writes src-tauri/ only, no cargo build in WSL (not a workspace member). Its IPC command names must match C-27's TauriTransport ("dispatch", "query", event "project_changed").
2. C-9 Playwright (installs @playwright/test + chromium): start `rdaw-headless --ws` + vite, story tempo 120 → shows 120 → Ctrl+Z → 90 (new project default is now 90). Add a Playwright step to check.sh.
3. C-10 milestones-check.sh (M0 section filled, M1–M16 "not built yet"). Then critic review of M0, then milestone event + wait-for-human (M0 only).
Gotchas:
- Devin's gate refuses `bash scripts/*.sh` and redirects outside its cwd; workers run steps plain. I verify by running check.sh myself.
- Sequence cards that install deps (cargo or npm); vitest-only tasks can run beside one cargo task.
- vitest warns about `import "./vite.config"` without extension (harmless).
