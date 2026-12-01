<div align="center">

# RamiWebDAW

**A music studio where you explore instead of edit, and an AI agent can play along.**

Hip hop and electronic music. Open source. Made with love (and a lot of agents).

**[Website](https://ramigb.github.io/ramiwebdaw/)** · [Try the beat sketch](https://ramigb.github.io/ramiwebdaw/#toy) · **[Pandora: write your own effects](docs/pandora.md)** · **[Machine Hearing: ears for every agent](docs/hearing.md)** · [Videos](#videos)

<img src="docs/screenshots/01-arrangement.png" alt="The playlist: drums, keys, bass and pad clips under a section and an energy curve" width="100%">

</div>

> [!WARNING]
> **This is an experimental project.** It has not been tested much on different machines or with different audio setups (sound cards, drivers, plugins, MIDI gear). It may crash, sound wrong, or lose work. A lot of things will change, including the project file format. Keep backups, and keep your volume low when you try something new.

> **Status: early (0.1.2).** It targets Windows first (with a community macOS build). **Download it from [Releases](https://github.com/ramigb/ramiwebdaw/releases)** (Windows installer, Mac for Apple Silicon), or build it yourself (see [Run it](#run-it-from-source)). Expect rough edges. See [Known limits](#known-limits).
>
> "RamiWebDAW" is a working name.

## Why this exists

This is not a replacement for your DAW. It could be, if you want it to be. But I am not trying to compete with the DAWs I love (and have already bought, to support their makers). I just want to have my own personal DAW, hence the name.

Everyone is welcome to use it, with love from me.

— Rami

## The idea

Most DAWs make you choose: keep this version, or try that one. RamiWebDAW never asks you to choose.

- **Keep every idea.** A pattern or clip can hold a stack of alternatives. Flip between them while the beat plays; the switch lands on the next bar.
- **Go back in time.** The history bar at the bottom holds every moment of the session. Click one to hear it, restore it, or branch from it.
- **Branch like code.** Try a wild idea on a branch, then switch back or merge it in.
- **Write your own effects.** [Pandora](#pandora-write-your-own-effects) is a tiny language built into the mixer. Type a few lines, hear them while the song plays, and every `param` becomes a knob.
- **Bring an agent, or don't.** Every button you press is also a tool an AI agent can call. Same commands, same undo, nothing hidden.

## Videos

[<img src="https://img.youtube.com/vi/oDLHsCQdwc4/hqdefault.jpg" alt="Watch: RamiWebDAW MIDI agentic workflow example" width="480">](https://www.youtube.com/watch?v=oDLHsCQdwc4)

**MIDI in, remix out.** An agent (Claude Sonnet) reads a MIDI file and remixes it into a song.

## Pandora: write your own effects

**This is the big one.** Pandora is a small programming language for audio effects, built right into the mixer. Most DAWs only let you use effects someone else made. Here you can make your own. Add it to any track, return or the master, write a few lines, and hear the result while the song plays.

```pandora
name "Warm Crush";
param drive "Drive" = 2.0 [1.0..10.0] "x";
param mix   "Mix"   = 0.5 [0.0..1.0] "";

fn process(in_l, in_r) {
    out_l = lerp(in_l, tanh(in_l * drive) / tanh(drive), mix);
    out_r = lerp(in_r, tanh(in_r * drive) / tanh(drive), mix);
}
```

- **Every `param` becomes a knob** in the FX strip, and you can automate it in the Playlist.
- **Live coding.** A good edit swaps in with a short crossfade, no click. A typo keeps the old sound playing and points at the line and column.
- **Safe by design.** Code is compiled off the audio thread and runs in a sandbox with an op budget. A runaway program is stopped and reported, not crashed into your speakers.
- **Four starters to learn from:** Tape Grit & Tilt, Shimmer Pitch Delay, Spectral Gate & Tilt (a real FFT) and Stereo Auto-Filter. Save your own to a library shared by all your projects.
- **Agents can write effects too.** An agent can draft code, check that it compiles, apply it, render a bar, and read live CPU and peak numbers to see if it sounds right.
- It is part of the project, so it has undo, branches, history and multiplayer sync like everything else.

The full guide and language reference (written for humans and LLMs) is in [docs/pandora.md](docs/pandora.md).

## Machine Hearing: calibrated ears for every agent

Most AI music tools edit MIDI and mixer knobs blind. RamiWebDAW gives **every** model — Claude, Codex, OpenAI, Gemini, local models, and any MCP client — a perceptually calibrated ear via `hear` (plus optional raw stereo WAV snippets via `listen` for audio-input models).

- **Ground truth + human JNDs.** A single read-only offline pass taps every track stem, return bus, pre-master, and post-master, then scales every measurement against published human just-noticeable differences (`imperceptible`, `borderline`, `clear`, `obvious`) so agents never chase changes nobody can hear.
- **Seven perceptual domains in one call:** Gammatone P-center microtiming vs. grid & swing (plus cross-track flams), ISO 532-2 / 38-ERB loudness & limiter pumping, exact partial-loudness masking with track/reverb culprits, low-mid mud (150–500 Hz) & harshness (2–6 kHz), per-note tuning & unison beating, stereo & `< 150 Hz` mono phase compatibility, and clipping/DC/click detection.
- **Closed-loop before/after diffs.** Passing `compare_moment` or `compare_branch` loudness-matches before vs. after (removing the "louder wins" bias), reports exact per-track deltas, and flags collateral regressions (newly buried tracks, added pumping, or clipping).
- **Hearing, not taste.** `hear` reports what is *audible*, never what is "wrong" — a laid-back snare pocket or warm low-mid weight stays your call.
- **Thresholds from published studies, not yet checked on our sounds.** The timing threshold is provisional until enough people have taken the blind listening test; a blind LLM eval harness (`evals/hearing-abx.mjs`) is ready too.
- **Help us test 🎧** Take the [late-snare listening test](https://ramigb.github.io/ramiwebdaw/listening-test/) in your browser (headphones, ~2 minutes) and send us your results. Every result makes the agents' ears more accurate.

The full psychoacoustic guide, JND tables, and agent playbook are in [docs/hearing.md](docs/hearing.md).

## A quick tour

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/02-step-sequencer.png" alt="Step sequencer"></td>
    <td width="50%"><img src="docs/screenshots/03-piano-roll.png" alt="Piano roll"></td>
  </tr>
  <tr>
    <td><b>Steps (F6).</b> Click a beat in. Swing it. Hit <b>Dice</b> for a fill, a busier groove, a half-time feel or a full remix.</td>
    <td><b>Piano (F7).</b> Chords and melodies with ghost notes and velocity. Dice can answer a phrase, change its rhythm or turn chords into arps.</td>
  </tr>
  <tr>
    <td><img src="docs/screenshots/04-live-mixer.png" alt="Mixer with live meters"></td>
    <td><img src="docs/screenshots/07-osmium-synth.png" alt="DVN-1 Osmium synth panel"></td>
  </tr>
  <tr>
    <td><b>Mixer (F9).</b> Live meters, sends to reverb and delay returns, a limiter on the master, and knobs for every effect in the docked strip.</td>
    <td><b>DVN-1 Osmium.</b> Our own synth: two oscillators, sub and noise, a ladder filter, envelopes and a mod matrix. Every knob can be automated and undone.</td>
  </tr>
  <tr>
    <td><img src="docs/screenshots/05-branching.png" alt="Branch picker"></td>
    <td><img src="docs/screenshots/06-agent-panel.png" alt="Agent panel"></td>
  </tr>
  <tr>
    <td><b>Branches.</b> <code>main</code>, <code>fill-1</code>, whatever you like. Switch, merge, or click <b>+ Fill Branch</b> to let the energy curve sketch an arrangement.</td>
    <td><b>The agent.</b> "Make a lo-fi beat at 85 BPM." Each reply is one undo step, so you can just try things.</td>
  </tr>
</table>

## Made for agents (and humans)

RamiWebDAW was built on one rule: **anything you can do, an agent can do, and the other way around.**

- **One command layer.** Every action is a `Command` in the Rust core. Each one turns into an agent tool and an MCP tool by itself, with a doc comment written so an LLM understands it. There are no UI-only features.
- **Errors that teach.** When a tool call is wrong, the error tells the model how to fix it: the valid IDs, the valid ranges.
- **One reply, one undo.** Whatever the agent did in a reply, `Ctrl+Z` takes it all back at once.
- **Bring your own brain.** The built-in chat works with your own key for Anthropic, OpenAI, Google, OpenRouter or a local OpenAI-compatible server. It can also run your own Claude Code or Codex through the app's MCP server.
- **Or drive it from outside.** Point Claude (or any MCP client) at `rdaw-headless --mcp-stdio` and make beats by just talking. A friend of the project who is neither a programmer nor a musician makes beats this way.
- **Agents can read your MIDI files.** Drop .mid files in a library folder and ask the agent to recreate or borrow a part: `read_midi_file` hands it the notes without importing anything.
- **Agents can hear.** `hear` runs a single-pass, human-JND perceptual audit (timing, masking, mud, tuning, stereo/phase, artifacts, and loudness-matched before/after diffs) for every model, and `listen` gives audio-input models a short stereo WAV snippet. See [docs/hearing.md](docs/hearing.md).
- **Built by agents, too.** Most of this code was written by AI coding agents (Claude Code, Devin, Gemini, Codex), each on its own branch with a handoff note, with Claude reviewing before anything lands on `main`. The rules are in [AGENTS.md](AGENTS.md).

## Everything else it does

**Explore**
- Stacks of alternatives on patterns and clips, switched on the next bar.
- **Dice:** named musical moves (Fill, Busier, Sparser, Groove, Half-time, Remix, Answer, Octave, Rhythm, Arp) with a strength slider. Offline, free, and it learns from your taste profile.
- Project branches and merging, plus a history you can scrub, hear and restore.

**Make music**
- Step sequencer (per-row lengths, swing, per-step velocity and pitch) and piano roll over the same notes.
- Play notes on your computer keyboard (Z, X, C...), chords included, or on a MIDI controller (with velocity).
- Instruments: Sampler, Melodic Sampler, Slicer, Basic Synth, DVN-1 Osmium, 808, a General MIDI set, and a built-in starter kit.
- Drag any sample from the browser onto a Steps pad, or open whole sample folders as a tree.
- VST3 plugins on Windows, with their own windows.
- Playlist with linked patterns, sections, zoom, and an energy curve that can fill out an arrangement.
- Recording and non-destructive audio editing: split, fade, normalize, strip silence. Your source files are never changed.
- Mixer with sends, EQ, reverb, delay, sidechain compressor, limiter, Pandora and automation.
- WAV and MP3 export.

**Local AI (all optional, all on your machine)**
- Search samples by vibe ("dusty snare") as well as by name.
- Split a song into stems.
- Hum a melody or beatbox a beat and get notes back.
- A taste profile that learns from what you keep. It stays on your machine and can be shared as a file with no paths or names in it.

**Together**
- Peer-to-peer sessions by invite link, with no account. The connection uses [iroh](https://www.iroh.computer/) and may go through relay servers.

## Download

Get the latest build from **[Releases](https://github.com/ramigb/ramiwebdaw/releases)**:

- **Windows:** `RamiWebDAW_<version>_x64-setup.exe`
- **macOS (Apple Silicon only, no Intel build yet):** `RamiWebDAW_<version>_aarch64.dmg`

**Your computer will warn you the first time. That is expected.** The builds are not *code-signed*. Signing means paying Microsoft and Apple (a yearly certificate or developer account) so they can vouch for who made the app. Without it, your system only knows the app comes from an unknown publisher, so it warns you. It does not mean the app is broken or harmful, and all the code is here for you to read. To get past the warning:

- **Windows:** if SmartScreen says "Windows protected your PC", click **More info**, then **Run anyway**.
- **macOS:** open the `.dmg` and drag the app to Applications. If macOS blocks it, open **System Settings → Privacy & Security** and click **Open Anyway**. If it says the app "is damaged", run this in Terminal:

  ```sh
  xattr -dr com.apple.quarantine /Applications/RamiWebDAW.app
  ```

Local AI models are not included; they download the first time you use them. MIDI controllers don't work on Mac yet.

## Run it from source

You need [Rust](https://rustup.rs/) (the version is pinned in `rust-toolchain.toml`), Node.js 20+ and a C compiler.

### Windows app

Use the MSVC Rust toolchain and have the WebView2 runtime installed.

```sh
npm install
npm run tauri dev
```

To build an installer (written to `src-tauri/target/release/bundle/nsis/`):

```sh
npm run tauri build
```

### macOS app

Needs the Xcode command line tools (`xcode-select --install`).

```sh
npm install
npm run tauri dev
```

To build the app and a disk image (written to `src-tauri/target/release/bundle/macos/` and `.../dmg/`):

```sh
npm run tauri build -- --bundles app,dmg
```

The build is unsigned: on first launch, right-click the app and choose Open.

### In a browser (development, Linux/WSL)

```sh
npm install

# terminal 1: the core
cargo run -p rdaw-headless -- --ws 127.0.0.1:8765

# terminal 2: the UI
npm --prefix ui run dev
```

Open <http://localhost:5173>. This mode is **silent by default**. For sound, add `--features audio-out` after `-p rdaw-headless` (on Linux this needs the ALSA development headers).

### From an MCP client

```sh
cargo build -p rdaw-headless
```

Then register the binary. For example, in Claude Code:

```sh
claude mcp add rdaw -- /absolute/path/to/target/debug/rdaw-headless --mcp-stdio --project /absolute/path/to/MySong.rdaw
```

### Local AI models (optional)

Models are never bundled. They are downloaded on first use and checked by hash. To fetch them all ahead of time (about 470 MB, plus ONNX Runtime on Linux):

```sh
bash scripts/fetch-models.sh
```

## Shortcuts

| Key | Action |
|---|---|
| `Space` | Play / stop |
| `F5` / `F6` / `F7` / `F9` | Playlist / Steps / Piano / Mixer |
| `[` `]` | Flip alternatives |
| `Shift+D` | Dice |
| `Ctrl+Shift+D` | Duplicate as alternative |
| `Ctrl+K` | Agent |
| `R` | Record |
| `Ctrl+Z` / `Ctrl+Y` | Undo / redo |
| `Ctrl+S` | Save |

## Known limits

- In the Windows app, multiplayer, the MCP switch, saved settings and the clean shutdown are wired up but **not yet checked on a Windows machine**. They are tested in `rdaw-headless`.
- The agent evals have only run with scripted replies, never with a real LLM.
- The in-app agent can't read or change the MCP server settings (so the token stays out of the chat). MCP clients can.
- Exporting to an existing file path overwrites it without asking.
- Audio uses WASAPI only (no ASIO), and local AI runs on the CPU only.
- VST3 plugins: an agent has driven FM8 on Windows over MCP (params, paging, undo); the full Windows checklist in `docs/windows-check.md` is not done yet. Known limits:
  - A plugin runs inside the app: if it crashes, the app crashes (the scan is safe, it runs each plugin apart).
  - Loading a heavy plugin (Kontakt) freezes the app until it is loaded (the "Loading the plugin" banner shows meanwhile).
  - No delay compensation: plugins with look-ahead or linear-phase sound slightly late.
  - Plugin knobs can't be automated. No sidechain into plugins, only the main stereo output, no per-note pitch (detune) into instruments.
  - What you change in a plugin's own window is stored when you do the next thing in the app. Changes the plugin doesn't announce (like picking a Kontakt library) are only caught when you close its window.
  - While the plugin's thread is busy (a plugin's own file dialog), its sliders and saving wait up to 3 s, then give up and retry later.
  - In a shared session, a plugin someone else adds stays silent until you click Allow. Opening a project file loads its plugins without asking.
  - Waves shells (and other files with several plugins and no `moduleinfo.json`) may list some instruments as effects.
  - VST2 and CLAP are not supported.
- MIDI controllers use Web MIDI: wired up but **not yet checked on a Windows machine**, and the Mac build has none (WebKit has no Web MIDI). A held key plays a fixed-length note, and recorded notes are one 16th long, like the computer keyboard. No MIDI clock, CC mapping, VST2/CLAP plugins, tempo changes or meters other than 4/4. Mac and Linux desktop builds are untested.
- An invite gives full edit rights. Share it only with people you trust.

## How it works

Every action is a `Command` in the Rust core, and each command becomes an agent and MCP tool. Reading or changing API keys is deliberately excluded. The project is a [Loro](https://loro.dev/) CRDT document, which provides undo, branches, history and multiplayer merging.

| Path | What |
|---|---|
| `crates/core` | Commands and project document |
| `crates/engine` | Real-time audio engine |
| `crates/analysis` | Audio analysis |
| `crates/ml` | Local AI models |
| `crates/net` | Peer-to-peer sync |
| `crates/headless` | WebSocket and MCP server, also used by tests |
| `src-tauri` | Desktop app |
| `ui` | SolidJS + TypeScript interface |

More in [docs/product.md](docs/product.md), [docs/architecture.md](docs/architecture.md) and [docs/milestones.md](docs/milestones.md).

## Development

```sh
(cd ui && npx playwright install chromium)   # once
bash scripts/check.sh --quick                # small iterations: fmt + compile + typecheck (seconds warm)
bash scripts/check.sh --fast                 # everything except Playwright; not a commit gate
bash scripts/check.sh                        # full commit gate: format, lint, all tests
bash scripts/milestones-check.sh [M<n>]      # each milestone's done-when tests (all, or one)
```

The full check runs independent Rust/UI/agent checks in parallel and shards Playwright across isolated headless+Vite instances (`RDAW_E2E_SHARDS`, default 3). Use `--serial` when debugging ordering or timing-sensitive failures.

Both need Linux or WSL, and neither builds `src-tauri`: the manual Windows steps are in [docs/windows-check.md](docs/windows-check.md).

Where the code differs from the plan is logged, with reasons, under "Deviations" in [docs/architecture.md](docs/architecture.md). The main ones: live output is WASAPI only (no ASIO), local AI runs on the CPU only, audio clips don't time-stretch, the limiter has no look-ahead, multiplayer is a host-relay star with a hand-rolled file transfer instead of `iroh-blobs`, and the project is rebuilt from the document on every call.

`evals/` can call paid LLM APIs; see [evals/README.md](evals/README.md) before running it. Notes from the autonomous agent harness are in `.epoptes/`.

## Disclaimer

This software is provided "as is", without warranty of any kind, express or implied. It is experimental. You use it at your own risk. The authors and contributors are not liable for any claim, damage or loss arising from its use, including lost or corrupted projects or files, damage to speakers, headphones or hearing, plugin or system crashes, or costs from third-party services (such as LLM APIs) you connect to it. You are responsible for having the rights to any samples, plugins or other material you use with it. See sections 15 and 16 of the [license](LICENSE) for the full terms.

## License

[AGPL-3.0-only](LICENSE). Third-party licenses are listed in [THIRD_PARTY.md](THIRD_PARTY.md).
