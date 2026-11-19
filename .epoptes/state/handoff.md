# Handoff
Cycle 1: only the docs exist (docs/product.md, docs/architecture.md, docs/milestones.md, CLAUDE.md) + LICENSE. Start M0 on the board (`epoptes board --open`): M0-1 first (the workspace everything else builds on).
Gotchas: 7 GB RAM in WSL, so one cargo/Playwright process at a time. src-tauri is never built here. No libasound2-dev: keep cpal behind an engine feature that only src-tauri enables, so Linux builds/tests use the offline/null device.
