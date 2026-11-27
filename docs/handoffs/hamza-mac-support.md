# Handoff: hamza/mac-support

Status: review

## What changed and why
- `src-tauri/tauri.conf.json`: bundle targets `["nsis", "app", "dmg"]`. Tauri skips targets that don't belong to the build OS, so Windows still builds only NSIS.
- `README.md`: a "macOS app" section (dev, build, unsigned first launch).
- `ui/playwright.config.ts`: Vite now runs with `--host 127.0.0.1`. On macOS Vite binds `localhost` to `::1` only, so every spec failed with `ERR_CONNECTION_REFUSED` on `127.0.0.1`. No change on WSL.
- `crates/headless/tests/mcp_http.rs`: the test helper keeps the response when the read ends in `ConnectionReset`. macOS resets the socket when the server answers 401 before reading the body; the 401 itself has already arrived. Still fails on a reset with no data.

## How it was tested (macOS 26, Apple Silicon)
- `npm run tauri build -- --bundles app,dmg`: built `RamiWebDAW.app` (79 MB) and `RamiWebDAW_0.1.0_aarch64.dmg` (27 MB). The app launches.
- MCP over HTTP from the app (Settings switch): `initialize` returns 200 with the bearer token.
- `scripts/check.sh` (toolchain 1.93.0): fmt, clippy, all Rust tests, schema, typecheck, vitest (774), agent-vs-headless pass. Playwright: 38 of 40 passed in the full run; the 2 failures were the hum story (Basic Pitch model not downloaded yet) and the mixer reverb meter. After `scripts/fetch-models.sh`, `capture.spec.ts` and `mixer.spec.ts` pass (5 passed). The mixer one may be timing-sensitive under 3 shards.

## Not done / risks
- Not signed or notarized. Intel (x86_64) not built.
- Sound through CoreAudio was not checked by ear yet. VST3 on macOS not tried.
- The bundle identifier `dev.ramiwebdaw.app` ends in `.app`; Tauri warns this conflicts with macOS bundles. Left as is: changing it moves the keychain and settings location.
- `src-tauri/Cargo.lock` is out of date upstream (a macOS build adds ~1400 lines); not committed here.
- Homebrew's `cargo` (1.98) ignores `rust-toolchain.toml` and clippy then fails on `crates/analysis/src/spectrogram.rs:286`. Use rustup's 1.93.0.
