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

    cd <your Windows checkout>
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

The installer lands in `src-tauri/target/release/bundle/nsis/RamiWebDAW_<version>_x64-setup.exe`.
It installs per user (no admin prompt) and shows the AGPL-3.0 license page.
Then run the M16 Windows check: install on a clean user, make a track with and
without the agent, use dice + history + a branch, invite a friend, export, share.

## M16 — the wired Windows app (open)

`git pull`, `npm run tauri dev`, then:

1. Set a display name, restart: it is still there.
2. Share > invite: a second PC joins, edits show on both sides.
3. Settings > MCP server on: an edit from an MCP client shows up live.
4. Close the app while a model downloads: it closes within seconds, no crash.

## VST3 plugins (branch `vst3`, open)

Nothing below has run on Windows yet. Save your own work first: a plugin
that crashes takes the app with it.

    git fetch
    git checkout vst3
    npm install
    npm run tauri dev

1. Browser > VST plugins > **Find my plugins**. It counts up and ends with a list (the first scan can take minutes). Note every name under "Could not read".
2. Effect: select Drums, click **Raum** (or Supercharger). The Mixer opens; you hear it on the beat. Move a slider under the effect: the sound changes, Ctrl+Z puts it back.
3. Click the window icon on that effect. Its real window opens; turn a knob, close the window, Ctrl+Z: the knob is undone.
4. Instrument: click **Serum** or **Massive**. A track appears. Open its window, pick a preset, draw notes in Piano, press play. Stop mid-note: no note hangs. Loop one bar: no note hangs.
5. Save, close the app, reopen the project: the same preset and knobs come back.
6. Export a WAV: the plugins are in it.
7. Hard ones, one at a time: **Kontakt 7** (load a library), **Battery 4**, one **WaveShell** plugin, **Guitar Rig 6**. Does it load, does its window draw, does typing in it work?
8. Keep a plugin window open and play at buffer 256 for a minute: any dropouts?
9. Close the app with a plugin window open: it quits without a crash.
10. Multiplayer: the other person adds a plugin; yours shows **Allow** and is silent until you click it.
