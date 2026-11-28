# RamiWebDAW

An open source DAW (music studio app) for hip hop and electronic music, built around one idea: **explore, don't edit.** Keep several versions of an idea and flip between them while the beat plays, scrub back through the whole session, and let an AI agent use the same commands you do, or ignore the agent entirely.

![RamiWebDAW home view](docs/screenshot.png)

> **Status: early (0.1.0).** It is in active development, targets Windows first, and has no release builds yet. Expect rough edges. See [Known limits](#known-limits).
>
> "RamiWebDAW" is a working name.

## Features

**Explore**
- Stacks of alternatives on patterns and clips. While playing, a switch lands on the next bar.
- **Dice:** instant musical variations, offline and free.
- Project branches and merging, plus a history you can preview, hear and restore.

**Make music**
- Step sequencer (per-row lengths, swing, per-step velocity and pitch) and piano roll over the same notes.
- Sampler, Slicer, Synth and 808, with a built-in starter kit.
- Playlist with linked patterns, sections and an energy curve that can fill out an arrangement.
- Recording and non-destructive audio editing: split, fade, normalize, strip silence.
- Mixer with sends, EQ, reverb, delay, sidechain compressor, limiter, [Pandora programmable DSP effects](docs/pandora.md), and automation.
- WAV and MP3 export.

**AI (all optional)**
- Built-in chat agent using your own key: Anthropic, OpenAI, Google, OpenRouter or an OpenAI-compatible local server.
- MCP server, so Claude or another MCP client can drive the DAW.
- Local models for searching samples by description, splitting stems, and turning humming or beatboxing into notes.
- A taste profile that learns from what you keep, stored on your machine and shareable as a file.

**Together**
- Peer-to-peer sessions by invite link, with no account. The connection uses [iroh](https://www.iroh.computer/) and may go through relay servers.

## Run it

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
  - Loading a heavy plugin (Kontakt) freezes the app until it is loaded.
  - No delay compensation: plugins with look-ahead or linear-phase sound slightly late.
  - Plugin knobs can't be automated. No sidechain into plugins, only the main stereo output, no per-note pitch (detune) into instruments.
  - What you change in a plugin's own window is stored when you do the next thing in the app. Changes the plugin doesn't announce (like picking a Kontakt library) are only caught when you close its window.
  - While the plugin's thread is busy (a plugin's own file dialog), its sliders and saving wait up to 3 s, then give up and retry later.
  - In a shared session, a plugin someone else adds stays silent until you click Allow. Opening a project file loads its plugins without asking.
  - Waves shells (and other files with several plugins and no `moduleinfo.json`) may list some instruments as effects.
  - VST2 and CLAP are not supported.
- No MIDI controllers, VST2/CLAP plugins, tempo changes or meters other than 4/4. Mac and Linux desktop builds are untested.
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

`evals/` can call paid LLM APIs; see [evals/README.md](evals/README.md) before running it. Most of the code was written by AI coding agents (Claude Code and Devin) in an autonomous harness. Its notes are in `.epoptes/`.

## License

[AGPL-3.0-only](LICENSE). Third-party licenses are listed in [THIRD_PARTY.md](THIRD_PARTY.md).
