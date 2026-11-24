# Windows checks

Manual sanity checks run on Windows per milestone — WSL cannot build
`src-tauri` or reach Windows audio devices, so audio goes through
`rdaw-headless` here.

## M1 — a kick loop plays clean at buffer 256

Terminal 1 (headless server with real audio output):

    cargo run -p rdaw-headless --features audio-out -- --ws 127.0.0.1:8765

Terminal 2 (drives it over the command wire):

    node scripts/kick-loop.mjs

Expected: one log line per step, then `kick loop playing` — a clean kick
on every beat at 120 BPM, looping.

Device: `list_audio_devices` → `set_audio_device` over the same socket,
or Settings → audio device in `npm run tauri dev` (WASAPI only, no ASIO).

## Every milestone — the UI check (since 2026-11-22)

    cd D:\web\ramiwebdaw-win
    git pull   # if git says "dubious ownership", run the safe.directory command it prints, once
    npm install
    npm run tauri dev

Go through the milestone's first-time-user story with the mouse only. Note
anything you can't find, can't leave, or that shows an error you can't act
on. Report back before the next milestone starts.

## M2+ — later milestones

Headings get filled in as milestones land.

## M16 — build the Windows installer

From a Windows checkout (not WSL), with Rust (msvc), Node 20+ and the WebView2 runtime:

```
git pull
npm install
npm run tauri build
```

The installer lands in `src-tauri/target/release/bundle/nsis/RamiWebDAW_0.1.0_x64-setup.exe`.
It installs per user (no admin prompt) and shows the AGPL-3.0 license page.
Then run the M16 Windows check: install on a clean user, make a track with and
without the agent, use dice + history + a branch, invite a friend, export, share.

## M16 — the wired Windows app (open)

`git pull`, `npm run tauri dev`, then:

1. Set a display name, restart: it is still there.
2. Share > invite: a second PC joins, edits show on both sides.
3. Settings > MCP server on: an edit from an MCP client shows up live.
4. Close the app while a model downloads: it closes within seconds, no crash.
