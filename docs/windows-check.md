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
or Settings → audio device in `npm run tauri dev`. Pick ASIO when the
interface exposes it.

## M2+ — later milestones

Headings get filled in as milestones land.
