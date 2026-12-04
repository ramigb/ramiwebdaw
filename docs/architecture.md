# RamiWebDAW: Architecture

> How it is built. Read `product.md` first. Library versions are pinned at M0 to current stable releases. If a named crate or package turns out to be dead or broken, pick the closest maintained alternative and log it in "Deviations" at the bottom.

## 1. The big picture

```
┌────────────────────────── Tauri app (Windows) ───────────────────────────┐
│  Webview: SolidJS UI + Agent loop (TS)                                    │
│     │ dispatch(Command) / query(Query)              ▲ change events       │
│     ▼                                               │                     │
│  Rust core: Loro document (project + history + branches + chat)           │
│     │  materialize → typed Project → compile          ▲ remote ops        │
│     ▼                                                 │                   │
│  engine (audio thread, cpal WASAPI/ASIO)     net: iroh P2P (doc + blobs)  │
│  analysis (DSP facts, spectrogram PNG)       ml: ONNX via ort (CLAP,      │
│  mcp (local HTTP)                                Demucs, Basic Pitch)     │
└───────────────────────────────────────────────────────────────────────────┘

┌──────────── rdaw-headless (Linux/WSL, tests) ────────────┐
│  same core + engine (offline/null device) + analysis + ml │
│  --ws <port>   → UI dev/Playwright + agent evals          │
│  --mcp-stdio   → Claude Code / any MCP client             │
│  --peer        → multiplayer tests (2 headless peers)     │
└───────────────────────────────────────────────────────────┘
```

**One rule holds everything together:** project state lives only in the Loro document inside Rust `core`. The UI is a view. The agent, MCP clients, and remote peers are clients. Local changes come only through `Command`s. Remote changes arrive as Loro ops and are validated when materialized.

## 2. Repo layout

```
Cargo.toml              workspace
crates/core/            Loro doc schema, typed materialized model, Command/Query, apply, undo,
                        branches, history, dice, fill-from-curve, taste, validation, JSON schema export
crates/engine/          DSP, instruments, effects, mixer, transport, scheduler, recorder, offline render
crates/analysis/        peaks, rms, lufs, silences, onsets, pitch, key, bpm, spectrum, spectrogram PNG
crates/ml/              ort runtime, model download/verify, CLAP, Demucs, Basic Pitch, embedding index
crates/net/             iroh endpoint, doc sync protocol, blob sync, invites, presence
crates/headless/        binary `rdaw-headless`
src-tauri/              app shell: device I/O, IPC, MCP HTTP, keychain
ui/                     SolidJS + Vite + TS
ui/src/agent/           agent loop, providers, tool adapter. NO DOM imports (runs in Node for evals).
ui/src/gen/             generated from Rust: tools.json, types.ts (never hand-edit)
assets/kit/             synthesized starter kit WAVs + generator
evals/                  hero-prompt evals (real LLM, on demand)
scripts/check.sh        runs every automated check
docs/
```

## 3. Core (`crates/core`)

### 3.1 The document (Loro)
The project is one `LoroDoc`. The containers mirror the model below: maps for entities keyed by ID, `MovableList` for ordered things (tracks, FX chains), and lists for notes/points.
- **Write path:** `Command` → `apply` validates against the materialized model → writes Loro ops in one Loro transaction, tagged with an **origin** (`user:<peer>` or `agent:<peer>`) and a **commit message** (used by the history scrubber labels).
- **Read path:** a typed `Project` struct is **materialized** from the doc (incrementally, from Loro diff events, per changed entity). Queries, the engine compiler, and the UI mirror all read the typed model, never raw Loro.
- **Materialize is the trust boundary for remote ops.** Out-of-range values get clamped. Dangling IDs and invalid structures are dropped from the typed model with a warning (the doc keeps them, so a later op can repair them). It never panics.

Typed model (what materialize produces):
```
Project { schema_version, name, tempo_bpm, key: {root: 0-11, scale}, sections: Vec<Section>,
          energy: Vec<(ticks, 0..1)>, tracks: Vec<Track>, patterns: Map<PatternId, Pattern>,
          slots: Map<SlotId, Slot>, audio: Map<AudioId, AudioFile>, returns: Vec<Strip>, master: Strip,
          loop_region, metronome, chat: Vec<ChatMsg> }
Track   { id, name, color, role: drums|bass|chords|lead|fx|vocal|other,
          kind: Instrument{instrument} | Audio{arm, monitor},
          clips: Vec<Clip>, strip: Strip, automation: Vec<AutomationLane>, mute, solo }
Slot    { id, variants: Vec<PatternId>, active: idx, keeper: Option<idx> }   // a stack of alternatives
Pattern { id, name, length_ticks, swing: 0..1, row_lengths: Map<key, steps>, notes: Vec<Note>,
          origin: manual|dice{seed,strength}|agent|hum|beatbox }
Note    { id, key: 0-127, start: ticks, len: ticks, vel: 0..1, detune: semitones f32 }
Clip    = PatternClip { id, slot, start, len, muted }                         // linked clips share a slot
        | AudioClip   { id, takes: Vec<Take>, active, start, len, gain_db, fade_in, fade_out, fade_curve, muted }
Take    { audio, src_offset_sec }
AudioFile { id, hash: blake3, name, sample_rate, channels, frames, derived_from: Option<(AudioId, "stem:drums"...)> }
Section { id, name, start, end }
Strip   { volume_db, pan, sends: Map<ReturnId, db>, fx: Vec<Effect>, mute, solo }
Effect  { id, kind, params: Map<ParamId, f32>, bypass, sidechain: Option<TrackId> }
Instrument = Sampler{mode: Kit{pads}|Melodic{sample, root}, params} | Slicer{audio, markers_sec, root_key, params} | Synth{params}
AutomationLane { id, target: ParamRef, points: Vec<(ticks, value)> }
```
- Time: **PPQ 960**, 4/4 only: 1 bar = 3840 ticks, 1 step (16th) = 240. Audio content is in seconds (no time-stretch).
- IDs: short random strings, stable across peers.
- Every param has a registered descriptor `{id, name, min, max, default, unit, automatable}`.
- **History hygiene:** continuous gestures (knob turns, drags) go to the engine's fast path and UI preview. Only the final value is committed as one op on release. Otherwise the history and the sync traffic explode.

### 3.2 Undo, history, branches (all Loro)
- **Undo:** Loro `UndoManager` per local peer, grouping by transaction. Agent turns use the user's undo manager with `begin_tx`/`end_tx`, so one turn = one undo step. In multiplayer, undo only reverts *your* ops (Loro's undo is local-peer-scoped).
- **Time travel:** the scrubber lists history moments (commit messages + timestamps + author). Preview = `fork_at(frontiers)` → materialize → read-only UI + engine can play it. **Restore** = write the old state back as new ops (history is append-only). **Branch from here** = fork at that point.
- **Branches:** a branch is a forked doc saved as `branches/<id>.loro` + an entry in `branches.json` (name, base frontiers). Switch = load that doc. **Merge** = import the branch's ops into the target. Loro merges automatically. Afterwards a "semantic conflict" pass flags the same entity being changed differently on both sides (e.g. the same note moved to two places) and offers pick-one in the UI.
- Save = Loro snapshot export. Load = import. Shallow snapshots (dropping very old history) are a later optimization, not Phase 0.

### 3.3 Commands and queries
- `enum Command` (tagged serde) = every mutation. `enum Query` = every read. `core.dispatch(cmd, origin)`.
- Errors are written for an LLM: what was wrong + the valid options (e.g. the existing pattern IDs on that track).
- Non-undoable commands (transport, view, settings, export, network) are flagged in their descriptor.

### 3.4 Command catalog (Phase 0)
Tool names = command names. Exact arg shapes are decided in code and exported to `tools.json`.

- **Project:** `new_project`, `open_project(path)`, `save_project(path?)`, `set_tempo(40–300)`, `set_key(root, scale)`, `rename_project`
- **Transport** *(not undoable)*: `play`, `stop`, `set_playhead`, `set_loop`, `set_metronome`, `start_recording`, `stop_recording`
- **Tracks:** `add_track(kind, instrument_preset?, name?, index?)`, `remove_track`, `rename_track`, `set_track_color`, `set_track_role`, `move_track`, `set_track_mute`, `set_track_solo`, `set_track_arm`, `set_track_monitor`
- **Instruments:** `set_instrument`, `set_instrument_param`, `add_pad`, `update_pad`, `remove_pad`, `set_slice_markers`, `auto_slice(method, sensitivity|count)`, `slicer_to_kit`
- **Patterns:** `create_pattern`, `rename_pattern`, `set_pattern_length`, `set_swing`, `set_row_length`, `duplicate_pattern`, `delete_pattern`
- **Notes:** `add_notes`, `update_notes`, `remove_notes`, `toggle_step(pattern, key, step, vel?, detune?)`
- **Variations:** `add_alternative(slot, from: copy_active|empty|pattern_id) → pattern_id`, `set_active_alternative(slot|clip, idx, quantize: now|beat|bar)`, `dice(slot, strength 0..1, seed?, focus?: rhythm|pitch|velocity|all) → pattern_id`, `set_keeper(slot, idx)`, `clean_stack(slot)`, `remove_alternative`, `set_active_take(clip, idx)`
- **Clips:** `add_pattern_clip(track, slot|pattern, start, len?)`, `add_audio_clip`, `move_clips`, `trim_clip`, `split_clip`, `duplicate_clips`, `delete_clips`, `set_clip_muted`, `make_slot_unique(clip)`
- **Audio edit:** `set_clip_gain`, `set_clip_fades`, `normalize_clips(ids, target_db=-1)`, `strip_silence(ids, threshold_db, min_silence_ms, pad_ms, fade_ms)`, `delete_range`
- **Arrange:** `add_section(name, start, end)`, `update_section`, `remove_section`, `set_energy_points(points[])`, `fill_from_curve(seed?) → branch_id`
- **Capture:** `hum_to_notes(track, audio → pattern_id | record_bars → job_id)`, `beatbox_to_pattern(track, audio → pattern_id | record_bars → job_id)`, `split_stems(audio, stems?: [drums,bass,vocals,other]) → job_id` (creates tracks when done), `job_status(job_id)`, `cancel_job(job_id)`
- **History/branches:** `undo`, `redo`, `begin_tx`, `end_tx`, `list_history(limit, branch?)`, `preview_moment(moment_id|null)` *(view)*, `restore_moment(moment_id)`, `create_branch(name, from_moment?)`, `switch_branch`, `merge_branch(from, into)`, `resolve_conflict(conflict_id, pick)`, `list_branches`
- **Files/library:** `import_audio(path) → audio_id`, `add_library_folder`, `remove_library_folder`, `preview_sample`, `search_samples(query, mode: name|vibe|both, kind?, limit)`
- **Mixer/FX:** `set_track_volume`, `set_track_pan`, `set_send`, `add_return`, `remove_return`, `add_effect`, `remove_effect`, `move_effect`, `set_effect_param`, `set_effect_bypass`, `set_compressor_sidechain`
- **Automation:** `add_automation_lane`, `set_automation_points`, `remove_automation_lane`
- **Taste:** `get_taste`, `add_taste_note(text)`, `remove_taste_note`, `export_taste(path)`, `import_taste(path)`, `set_active_taste(profile_id)`
- **Multiplayer** *(not undoable)*: `create_invite → ticket`, `revoke_invites`, `join(ticket)`, `leave`, `list_peers`, `follow_peer(peer|null)`
- **View** *(not undoable)*: `show(view, target?, mode?, range?)`, `select(entities[])`
- **Settings** *(not undoable)*: `set_audio_device`, `set_latency_offset`, `run_latency_calibration`, `set_mcp_server`, `download_model(name)`
- **Export** *(not undoable)*: `export_mix(path, wav|mp3, range?, options)`
- **Queries:** `get_context`, `get_track`, `get_pattern`, `get_slot`, `get_clips`, `list_instruments_and_presets`, `list_effect_kinds`, `list_param_descriptors`, `analyze_audio(source, features[])`, `render_and_analyze(range?, tracks?, features[], moment?|branch?)`, `view_spectrogram(source, range?) → image`, `scale_notes`, `chord_notes`, `list_audio_devices`, `undo_history`

**Parity test:** every `Command`/`Query` variant has a tool in `tools.json`. The UI calls only `dispatch`/`query` (lint: no writes to the mirror store outside the event handler).

### 3.5 Algorithms in core (no AI, deterministic, seeded)
- **Dice:** pure function `(pattern, instrument kind, key, taste, strength, seed) → pattern`. A pipeline of musical mutators (drum: ghost notes, hat swaps, open-hat accents, kick displacement, end fill, velocity humanize; melodic: rhythmic displacement, octave jumps, scale neighbor/passing tones, inversions, length changes). Strength sets how many mutators fire and how big they are. Output is always in key and in the pattern length.
- **Clip-context Dice:** Playlist rolls supply the clip id alongside the slot. Default-focus rolls select from bounded phrase-ending answers or additive kit fills. MIDI overlap uses the same swing warp as playback and the first visible pass of the selected clip. The roll writes to the shared slot stack. Slot-only and focused calls use the mutator pipeline.
- **Fill from curve:** for each section, take the mean energy → a target count of active roles (an ordered role ladder: drums → bass → chords → lead → fx, editable by taste) → create a branch with clips placed/muted to match.
- **Taste profile:** `taste.json` = stats (tempo histogram, swing mean, velocity ranges per role, kept-vs-discarded dice parameters, favored-sound CLAP embedding centroids per role, mix level offsets per role) + notes (strings). Updated incrementally from commands (keep/clean stack, set_keeper, final mix values on export). Lives in the app data dir, not the project. **The exported `.taste` must never contain paths, file names, or peer IDs** (a test enforces this).

### 3.6 Schema export
`rdaw-headless --dump-schema` writes `ui/src/gen/tools.json` (via `schemars`) + `ui/src/gen/types.ts` (via `json-schema-to-typescript`). `check.sh` fails if they're stale. Rust doc comments become tool descriptions: write them for an LLM (what it does, units, ranges, an example).

## 4. Engine (`crates/engine`)
- **I/O:** `cpal`, WASAPI by default. The `asio` feature needs the ASIO SDK (`CPAL_ASIO_DIR`) + LLVM. ASIO is GPL3-compatible since 2025. Default 48 kHz / 256.
- **Real-time rules:** no allocation, locks, I/O, or logging on the audio thread. The core compiles the typed model → `EngineProject` (sorted events, `Arc<[f32]>` sample buffers, ordered strip graph) and swaps it atomically. Old snapshots are freed off-thread. Param fast path through `rtrb`. Smooth params (~10 ms). Flush denormals.
- **Alternative switching:** `set_active_alternative(..., quantize: bar)` while playing → the engine receives the new compiled slot content + a switch tick, and swaps at that sample. It must be glitch-free (voices already sounding finish naturally).
- **History preview playback:** the engine can play a compiled snapshot of any moment/branch without touching the live doc.
- **Graph order:** instrument → inserts → strip → sends → returns → master fader/pan → master inserts. Sidechain sources render first (cycles rejected in `apply`).
- **Scheduler:** per block, ticks → note events (swing and pattern looping applied here), sample-accurate.
- **Voices:** sampler with linear interp `// shortcut: linear interp. Upgrade to polyphase sinc if pitched-up samples alias audibly.` Synth with PolyBLEP, SVF, ADSRs, pitch env, tanh drive, mono legato + glide. DVN-1 "Osmium" is a second synth voice model in the same schema: multi-oscillator PolyBLEP + sub/noise, nonlinear mixer drive, a zero-delay-feedback four-pole ladder, key-synced LFOs, a small modulation matrix and deterministic per-voice drift/spread.
- **FX:** RBJ biquads, FDN reverb, synced delay, feed-forward compressor with sidechain, look-ahead limiter.
- **Offline render:** the same engine with a fake clock. Deterministic. Used by export, `render_and_analyze`, previews of history/branches, and all tests.
- **Codec:** `symphonia` decode, `rubato` resample, `hound` WAV, `mp3lame-encoder` MP3 (LGPL).
- **Recording:** ring buffer → writer thread → WAV → hashed into `audio/`. Placed at record start minus the latency offset. Re-recording over a clip adds a take. Loopback calibration measures the offset.

## 5. Analysis (`crates/analysis`)
Pure functions on `&[f32]` + rate, each tested on synthesized signals with known truth:
`peaks`, `peak_db`, `rms_db`, `lufs_integrated` (BS.1770), `silences`, `onsets` (spectral flux), `pitch` (YIN), `key` (chroma + Krumhansl), `bpm`, `spectrum_bands` (10 octave bands), `duration`, and **`spectrogram_png`** (mel, log magnitude, a fixed perceptual colormap, an x axis labeled in bars/beats when tempo-aligned or seconds otherwise, a y axis labeled in Hz at 50/100/200/500/1k/2k/5k/10k, ≤ 1024×512).
Agent results are compact JSON: rounded numbers, lists capped at ~200, summary first.

## 6. Local ML (`crates/ml`)
- **Runtime:** `ort` (ONNX Runtime). DirectML on Windows when available, CPU fallback. Runs on worker threads, never the audio thread. Long jobs report progress events and can be cancelled.
- **Models**, downloaded on first use to the app data dir, with a pinned URL + SHA-256 in `crates/ml/models.toml`. A license column per model goes in `THIRD_PARTY.md`.
  - **CLAP** (LAION HTSAT-unfused ONNX export: audio encoder + text encoder, 512-dim). Reference implementation: Auracle (Tauri + ort + CLAP). Used for vibe search and zero-shot hit labeling (beatbox: "kick drum" / "snare drum" / "hi-hat").
  - **HT-Demucs** (4-stem ONNX export via the `demucs-onnx` approach; fixed-length input → chunk with overlap-add). Check `stem-splitter-core` first and reuse it if it fits.
  - **Basic Pitch** (Spotify's official `nmp.onnx`, Apache-2.0) + its note-event post-processing, ported to Rust.
- **Embedding index:** per library folder, `(blake3 of file) → f16[512]` in a cache file. Brute-force cosine search. `// shortcut: brute force over all vectors. Fine to ~200k samples. Upgrade to an ANN index if search exceeds 100 ms.`
- Index in the background, without blocking the UI. Name search works immediately.
- **Risk to check first in M11:** the Demucs ONNX graph runs in `ort` and matches the PyTorch output on a reference clip (≥ 0.99 correlation). If not, fall back to running Demucs on CPU via another export, and log it in Deviations.

## 7. Network (`crates/net`)
- **iroh 1.0** endpoint per app instance. Custom ALPN `rdaw/sync/1`: exchange Loro version vectors, then send missing ops (Loro `export(updates_from)`). Live updates are pushed as ops are committed.
- **Audio files:** `iroh-blobs`, content-addressed by BLAKE3. This matches `AudioFile.hash`, so a peer fetches missing audio by hash, and files are verified on arrival.
- **Presence** (cursor, selection, view, "is playing"): an ephemeral channel (Loro `EphemeralStore` or iroh-gossip). Not stored in the doc.
- **Invite ticket** = host node ID + relay info + project ID + a random secret. A peer must present the secret. `revoke_invites` rotates it and drops peers that joined with the old one.
- **Trust:** a peer can send doc ops (validated at materialize) and audio blobs (decoded with symphonia in a sandboxed worker thread; non-audio is rejected; size cap 2 GB per file). A peer can never trigger file paths, settings, keys, or the local agent. Only the doc syncs.
- Each person's agent runs locally on their own machine with their own key. Its ops sync like any other ops, with an `agent:<peer>` origin.

## 8. UI (`ui/`)
- SolidJS + Vite + TS. `TauriTransport` in the app, `WsTransport` (to headless) in dev/Playwright.
- Store: a read-only mirror updated from change events (re-query changed entities). A gesture preview is local until release.
- Canvas 2D for the piano roll, playlist, waveforms, automation, energy lane, velocity lane, and history scrubber. DOM for the step sequencer, mixer, browser, chat, and stack popover.
- Layout (fixed docking): top transport bar · left browser · center main view (Playlist home / Pattern editor / Mixer) · bottom: detail strip (instrument strip; the Slicer view lives here) + history scrubber · right: agent panel (collapsed by default) · peer avatars in the top bar.
- Theme tokens in one CSS file (`theme.css`). Dark only. Accents: `--accent` (cyan), `--accent-ai` (violet), plus amber/emerald/crimson for status. Compact 4 px grid (`--space-1` = 4 px), one control height (`--control-h` 26 px). Inter Variable, bundled (`@fontsource-variable/inter`), tabular numbers. Icons from `lucide-solid`; an icon-only button keeps its name in `aria-label` and `title`. Text ≥ 12 px. 12 track colors. Each peer gets a color for cursors and edits.
- Shared gestures live in `ui/src/trackActions.ts` (`focusTrack`, `addInstrumentTrack`, `newPatternOnTrack`, `addSlicerTrack`, `kindOf`, `freePadKey`). A gesture of several commands runs in one `begin_tx`…`end_tx` (one undo step).
- Selection: the selected track is `show`'s `view.target` (a track id); `openPatternTarget` resolves it. Clicking a Playlist track header or adding a track sets it.
- Menus and popovers: every `.region` has `overflow: hidden`, so anything that sticks out of its panel must render through a portal with `position: fixed` (`ContextMenu.tsx`) or lift its region (the transport bar is `overflow: visible; z-index: 20` for the branch menu).
- Performance target: 60 fps on the piano roll with 5,000 notes and the playlist with 500 clips. The history scrubber handles 100k ops.

## 9. Agent (`ui/src/agent/`)
- **Vercel AI SDK** (`ai` + `@ai-sdk/anthropic`, `/openai`, `/google`, `/openai-compatible`). In Tauri, pass `@tauri-apps/plugin-http`'s `fetch` (avoids CORS).
- Tools are built from `tools.json`. Each turn = `begin_tx("Agent: <prompt, 40 chars>")` … `end_tx`, origin `agent:<peer>`.
- `view_spectrogram` returns image content when the model supports images. Otherwise it returns a note to use `analyze_audio` instead.
- **System prompt** `ui/src/agent/system.md`: app concept, time units, C4 = 60, slot/stack model, **"rewrite = add_alternative, never overwrite unless asked"**, "use analysis/spectrograms to hear", "check your work with `render_and_analyze`", "respect the active taste profile (`get_taste`)", "a 1–3 line summary at the end", "never invent IDs".
- Auto-included per turn (API and both CLI adapters): `get_context` (≤ ~2k tokens) + the taste notes, from the shared `promptContext.ts` helper.
- 50 tool calls per turn max. A Stop button. Keys in the OS keychain (`keyring`), unreachable by tools.
- ~130 tools. `// shortcut: all tools sent every turn. If small local models struggle, add tool grouping/search.`

## 10. MCP
`rmcp`. The same tools + dispatch. `rdaw-headless --mcp-stdio --project <dir>` for Claude Code/build sessions. In the app: streamable HTTP on `127.0.0.1`, **off by default**, bearer token shown in Settings. Spectrograms are returned as MCP image content.

## 11. Testing (autonomous runs depend on this)
`scripts/check.sh` (full mode, the default) = fmt + clippy + `cargo test --workspace` + schema freshness + typecheck + vitest + agent-vs-headless turns + Playwright. **Must pass before every commit.** For iteration there are two cheaper modes: `--quick` (fmt + `cargo check --workspace --all-targets` + UI typecheck) and `--fast` (everything except Playwright); neither is a commit gate. Full/fast mode parallelizes the independent Rust, UI and scripted-agent checks. Full mode shards Playwright (default `RDAW_E2E_SHARDS=3`) across isolated headless+Vite instances with per-shard ports and scratch dirs; `--serial` returns to one-step-at-a-time execution for debugging. ML tests that need model files are skipped (with a printed warning) when the models are missing. `scripts/fetch-models.sh` downloads them, and the overnight runs do this once.

| Layer | How |
|---|---|
| core | Unit test per command. **Property tests:** (1) random command sequences → undo all → identical project; save → load round-trips. (2) **Two peers** apply random commands concurrently → exchange ops → both materialize to the *same* valid project. (3) Fork → edit both → merge → valid project. (4) Materialize survives garbage/out-of-range ops. Dice: same seed = same output, always in key and in range. |
| engine | Offline render assertions (onset times, swing offsets, silence, limiter ceiling, sidechain ducking, EQ attenuation, **alternative switch lands exactly on the bar sample**, a history moment renders like the original did). Tolerances, not hashes. |
| analysis | Synthesized truth fixtures. The spectrogram PNG has the right size, axes, and a bright band at a known sine frequency. |
| ml | CLAP: text "kick drum" ranks synthesized kicks above hats. Demucs: on a synthetic mix, the drum stem correlates ≥ 0.8 with the source drums. Basic Pitch: ≥ 90% of synthesized vowel tones transcribed correctly. |
| net | Two (or three) `rdaw-headless --peer` instances on localhost: join by ticket, concurrent edits converge, missing audio blobs transfer and verify, revoked tickets are rejected, a malformed op is dropped without crashing. |
| tools | Scripted ideal tool plans (no LLM) for every hero prompt pass their checkers. |
| UI | vitest for pure logic. Playwright (headless Chromium in WSL) against Vite + headless: each milestone's user story, written as a **first-time-user story**: start from the default project, use only visible controls (no direct engine calls for the steps under test), assert no tool-shaped error text is on screen. Menus/popovers are **hit-tested** with `document.elementFromPoint` before clicking: Playwright scrolls a clipped element into view, which hides clipping bugs. Look at screenshots of every view touched before closing a milestone. |
| agent (real LLM) | `evals/`, on demand only. State calls × model first and wait for Rami's OK. |
| Windows | Rami's per-milestone checklist. |

Fixtures are generated in test code. The only binary assets in the repo are the starter kit WAVs (regenerable).

## 12. Dev environment
- **Two clones, git as the bridge.** Agents work in a WSL-native clone (`~/code/ramiwebdaw`), because `/mnt/d` is slow and `node_modules`/native binaries can't be shared across OSes. Rami's Windows checkout (`D:\web\ramiwebdaw`) has the WSL repo as its `origin`: it pulls straight from WSL (no GitHub round trip) for checks and runs `npm run tauri build`. Multi-agent workflow: `AGENTS.md`.
- WSL runs don't build `src-tauri` (it needs webkit2gtk). Everything else builds and tests on Linux. Windows breakage is caught by Rami's per-milestone check. (Optional later: a GitHub Actions Windows job.)
- ONNX Runtime on Linux CPU for tests. DirectML is checked on Windows only.
- License: AGPL-3.0 `LICENSE`. Third-party + model licenses in `THIRD_PARTY.md`.

## Deviations
_(Build sessions: log any change from this doc here: date, what, why.)_
- 2026-11-20 · Core rematerializes the whole Project from the doc on every call instead of incrementally from Loro diff events (§3.1); upgrade when projects get big enough to make dispatch slow.
- 2026-11-20 · src-tauri links rdaw-headless and reuses its Dispatcher + tool table for IPC instead of a separate host layer.
- 2026-11-20 · src-tauri is kept out of the cargo workspace via `exclude` in the root Cargo.toml because WSL cannot build it.
- 2026-11-20 · The EngineProject compiler lives in rdaw-engine, which depends on core, rather than in core as §4 says; this keeps DSP/audio types out of core.
- 2026-11-20 · Transport runtime state (playing, playhead, audio device) is not in the Loro doc; loop region + metronome are in the doc but committed with origin prefix `transport:` excluded from undo.
- 2026-11-20 · cpal live output is behind the rdaw-engine cargo feature `audio-out`, off in check.sh because WSL has no ALSA headers; src-tauri enables it.
- 2026-11-20 · Library folders are canonicalized runtime-only Core state, not persisted in the project · filesystem paths are local to each machine.
- 2026-11-20 · Sample previews travel over the engine control ring rather than as EngineProject events · transient preview playback stays separate from compiled project events.
- 2026-11-20 · PC-keyboard Rec arming and piano octave are UI-local signals, not Commands · they are interaction state; recorded notes still use `add_notes`.
- 2026-11-20 · New-project defaults are seeded before the undo manager binds · defaults form the initial state, not an undo step.
- 2026-11-20 · The agent hides begin_tx/end_tx/undo/redo/new_project/open_project/add_chat_message tools · the turn loop owns transactions and chat, and lifecycle actions remain UI/MCP tools.
- 2026-11-20 · Provider/model choice is stored in localStorage as a UI preference, not a Command · it is not project state.
- 2026-11-20 · API-key get/save/remove use Tauri host commands backed by the OS keychain, not Commands or agent/MCP tools · credentials remain outside the project and agent tool surface.
- 2026-11-20 · PatternClip gets an `offset` field (ticks into the pattern loop where the clip begins, default 0, wrapped into the pattern length at materialize) so `split_clip` and left `trim_clip` keep the sound; compile honours it (§3.1).
- 2026-11-20 · Project media files are stored as `<media_dir>/<blake3hex>` with no extension (decoders sniff content); an unsaved project uses a temp dir `rdaw-media-<id>/` until the first `save_project` copies them to `<dir>/audio/` (§3.1, §6 recording).
- 2026-11-20 · Audio clips play at 1x (no time-stretch in Phase 0), mono mixdown + linear resample on load instead of `rubato`; the playhead "chases" into a sounding clip on seek/play/loop wrap · smallest thing that plays an imported file in time; stereo and quality resampling come with the M9 mixer (moved from M7: M7 shipped no mixer).
- 2026-11-20 · The codec (`symphonia` MP3 + `hound` WAV decode) lives in `crates/core/src/media.rs`, not the engine; the engine's `decode_mono` calls it · `import_audio` and `audio_peaks` in core need it, and engine depends on core.
- 2026-11-21 · Playlist snap mode (bar/beat/step/off) is a UI view preference, not project state, so it is not a Command · it never changes the project; the commands it feeds (move_clips, trim_clip…) carry the snapped ticks.
- 2026-11-21 · core depends on rdaw-analysis · normalize_clips/strip_silence need peak_db + silences on the clip's source region inside the Command so UI, agent and MCP share one implementation
- 2026-11-21 · Latency compensation drops the first offset×sr frames at write time and lands the take at the engine-stamped tick of the first captured frame (§144 says 'record start minus the offset') · equivalent, but frame-exact (no ms→tick rounding) and never needs a negative start tick. The offset is a runtime setting (not persisted across launches yet).
- 2026-11-21 · The live mic input (cpal_in) captures only at the engine rate — a device that cannot run at 48 kHz is skipped with an error, no input resampling (same `shortcut:` as kit buffers) · one resampler serves both directions later if needed.
- 2026-11-21 · The Slicer view lives in the docked detail strip (InstrumentPanel → SlicerView), not the center main view (§8 layout) · core's `show` has no "slicer" view, and Steps must stay visible so slices can be played from steps.
- 2026-11-21 · `Track.mute`/`Track.solo` stay the source of truth for track mute/solo (§3.1 `Strip` keeps mute/solo fields) · `Track.strip.mute/solo` only mirror them at materialize; the strip's own mute/solo are authoritative on returns and master only.
- 2026-11-21 · Metronome, previews and input monitoring bypass the mixer graph · these transient/non-track signals are added directly to the final output (`DIRECT_BUS` voices and the host's input-monitor mix), so a muted master never kills the click and none of them is governed by strip/master gain or sends.
- 2026-11-21 · The Phase 0 limiter is zero-latency (instant-attack, stereo-linked peak limiter with exponential release and a hard clamp at the ceiling), not look-ahead (§4 FX) · a look-ahead delay without engine-wide latency compensation shifted mixed audio against the metronome and recording alignment; look-ahead + PDC comes later.
- 2026-11-21 · Fill from curve uses a fixed role ladder (drums → bass → chords → lead → fx → vocal, `other` last) instead of a taste-editable one (§3.5) · taste profiles don't exist yet; the ladder becomes editable when taste lands.
- 2026-11-21 · `fill_from_curve` takes an optional `name` besides `seed` (§3.4) · lets an agent name the branch it creates ("chorus-heavy") instead of only getting "fill-N".
- 2026-11-21 · `rdaw-ml` loads ONNX Runtime as a shared library at runtime (ort `load-dynamic` on Linux) instead of ort's statically linked prebuilt (§6) · the prebuilt static archive needs glibc ≥ 2.38 and the WSL build box has 2.31. Lookup: `ORT_DYLIB_PATH` → `<data dir>/ramiwebdaw/onnxruntime/` → OS loader. C-220: dynamic on Linux only (Windows/macOS link ort's prebuilt statically); scripts/fetch-models.sh installs a pinned ONNX Runtime 1.32 dylib on Linux.
- 2026-11-22 · `stop` returns the playhead to where the last `play`/`start_recording` began (it used to keep the playhead where it stopped) · Rami expects play → stop → play to repeat the same passage (FL behavior); `set_playhead` before `play` picks the start. Runtime-only `play_start_ticks` in core.
- 2026-11-22 · A Browser instrument click is `add_track` + `create_pattern` + `add_pattern_clip` at bar 1 in one transaction (one undo step, three history moments); the Slicer is `add_track` + `set_instrument {slicer, audio}` + pattern/clip · a track with no pattern or clip made no sound and left a first-time user stuck.
- 2026-11-22 · UI rework done outside the autonomous run (Rami + an interactive Claude session), commits 10eab0b, b071fd5, b1185d3, fbeafbc, 53b1130 and the docs commit · the app was hard to use and navigate for a person even though check.sh was green. See product.md §4 principle 11 and milestones.md "UI rework".
- 2026-11-22 · Stem splitting does not reuse `stem-splitter-core` (§6 "reuse it if it fits"); `rdaw_ml::Demucs` runs the htdemucs ONNX itself · it pins ort =2.0.0-rc.11 (we use rc.15; two ort-sys cannot link), pulls reqwest/ndarray/rayon + CUDA/CoreML defaults, keeps the session in global statics, and its model has no license.
- 2026-11-22 · Each `audio/<id>` entry stores an `order` (u64, a monotonic import sequence set by `import_audio`, exposed in `get_context`; missing or out-of-range values from old projects or peers read as 0 with a warning) (§3.1) · Loro map keys have no order, so the Browser's "latest import" and the hero4 plan could not tell which file was imported last (C-304).
- 2026-11-22 · `audition_note` works on every instrument track (kit pad, synth/808 params, melodic sampler pitched to the key, slicer slice at the key), not only kits (§3.4) · the piano-roll keyboard column and "PC keyboard as piano" need it on melodic tracks (C-100).
- 2026-11-23 · Missing audio travels over a hand-rolled blob stream on the authenticated `rdaw/sync/1` connection (`BlobWant` → `BlobHeader` + raw bytes on a new bi stream, BLAKE3-verified, 2 GiB cap, audio-probed by the store), not `iroh-blobs` (§5) · no new dependency or version-alignment risk with iroh 1.5, and only peers that passed the invite hello can fetch (C-276).
- 2026-11-23 · Presence (§7) is a `Frame::Presence` JSON frame on the authenticated `rdaw/sync/1` link, not Loro `EphemeralStore` or iroh-gossip, and sessions are a host-relay star (the host forwards ops, blobs and presence; peers never connect to each other). One authenticated link per peer keeps revoke and the trust checks in one place; the cost is that the session ends when the host leaves (guests keep their synced copy). Upgrade to a mesh or gossip if host hand-off is needed.
- 2026-11-23 · The MCP streamable HTTP server lives in rdaw-headless (`mcp_http.rs`, host-supplied dispatch handle), not src-tauri (§2) · it is testable in WSL; src-tauri attaches the `McpBackend` through `host::start_host` → `attach_net` like the other transports (C-333, wired in C-348).
- 2026-11-23 · App settings (devices, rate, buffer, latency, sample folders) persist in `<app data>/ramiwebdaw/settings.json` (`rdaw-headless::settings`), outside the Loro doc · per-machine state that must never sync or export; src-tauri loads them at launch through `host::start_host` (`set_settings_dir` + `load_settings` before `start_audio`, C-348).
- 2026-11-23 · MP3 encoding (LAME) sits behind the default-on `mp3` feature of rdaw-headless, not in the engine codec list (§4) · C code must stay optional so the WSL msvc type check keeps working (C-331).
- 2026-11-23 · No ASIO cargo feature in Phase 0 (§4 I/O): cpal uses its default host (WASAPI on Windows) · `cpal/asio` needs the ASIO SDK (`CPAL_ASIO_DIR`) + LLVM on a Windows build machine, which WSL can't build or test. Add `asio = ["audio-out", "cpal/asio"]` in rdaw-engine and forward it from src-tauri when a Windows session can verify it (C-45).
- 2026-11-23 · ML inference runs CPU-only in Phase 0 (§6): `rdaw-ml`'s `directml` feature exists but no host enables it · DirectML can only be built and checked on Windows. To enable: forward a `directml` feature through rdaw-headless and turn it on for Windows in src-tauri (C-227).
- 2026-11-24 · `record_bars` (`hum_to_notes`/`beatbox_to_pattern`) runs as a dispatcher job (`capture-<n>`) polled through `job_status`/`cancel_job` instead of blocking the dispatch for the whole take · ws serves one request per connection and src-tauri holds the dispatcher mutex for the call, so a multi-bar take queued every `stop` behind it; a finished take lands on the next command or `job_status` poll (one undo step, unchanged). The `audio` path stays synchronous and keeps returning `pattern_id` (hero 6).
- 2026-11-24 · get_mcp_server/set_mcp_server hidden from the in-app agent · the MCP token must not reach its LLM provider; the MCP transport still lists both.
- 2026-11-25 · VST3 hosting uses the `vst3-host` crate (MIT, pinned =0.11.1) instead of the SDK over FFI (product.md §9); CLAP is not started. `crates/engine/src/plugin.rs` is the only thing the engine knows (a trait), `crates/headless/src/plugins.rs` is the rack (one live instance per slot, kept across project swaps), `vst3.rs` holds all native code. All plugin control calls and windows run on one dedicated `rdaw-plugins` thread, not the Tauri main thread.
- 2026-11-25 · Plugins and the audio-thread rules (§4): the engine try-locks a plugin (never waits) and passes audio through for that block when a control call holds it; `vst3-host` takes one uncontended metering lock per block; what the plugin's own code does is out of our hands. No crash isolation at run time (scanning is isolated in child processes), no delay compensation, main output bus only, no automation, per-note detune or sidechain into plugins. Offline renders load separate instances.
- 2026-11-25 · Plugin data in the doc is a class id + name + normalized params + an opaque base64 state (≤ 32 MiB), never a path. The state is skipped in every tool/UI reply. What a plugin's own window changes is stored as one undo step just before the next command. A plugin or state that arrives from a peer is not loaded until the user clicks Allow (`allow_plugin`, hidden from the in-app agent); opening a project file does not ask. The user-facing list of plugin limits lives in README.md "Known limits".
- 2026-11-26 · DVN-1 "Osmium" is `synth_model` 1 inside the existing `Instrument::Synth` schema rather than a new instrument enum or external plugin · every control stays a portable/undoable/automatable synth param in the Loro doc, while `list_param_descriptors` presents either the compact Basic panel or the full Osmium panel. The Faust Rust backend was spike-tested but not embedded: the available compiler's generated Rust needs trait-object patching and freezes UI controls for a whole compute block, which fights Osmium's per-sample modulation. The zero-delay-feedback ladder is therefore hand-written Rust using Faust `vaeffects.lib`'s MIT-licensed `moogLadder` topology as the DSP oracle.

- 2026-11-27 · Built-in General MIDI stores semantic identities (`Instrument::Gm` program/percussion) while the first backend pre-renders notes at compile time from bundled CC0 JNS-GM 2.0 through a vendored MIT rustysynth copy · notes remain portable across future synth/VST/sample backends, and compile-time rendering preserves the audio-thread no-allocation rule. `third_party/rustysynth` carries a small robustness patch because upstream rejects JNS-GM 2.0 for malformed loop metadata; the patch disables impossible loops instead. Known cost: GM note tails are bounded/cached rather than streamed by a live SoundFont voice; replace with a streaming backend when the realtime integration is designed.
- 2026-11-27 · Master fader/pan runs before master inserts (`run_mixer` in `crates/engine/src/engine.rs`) rather than after them (§4 Graph order) · raising master volume previously pushed the signal past the stock master limiter and clipped exports; putting the master fader before master inserts makes the master limiter the last stage before output while keeping track and return order unchanged.
- 2026-11-28 · CLI agents (Claude Code `claude -p`, Codex `codex exec`) are agent-panel backends run by the host (`rdaw-headless::cli_agent`, Tauri commands `cli_agents`/`cli_agent_start`/`cli_agent_stop`), not a `Command` · they are host session state like `set_mcp_server` (the user's own installed CLI and subscription), and keeping them out of the tool list means an agent can never launch another (no quota recursion). Parity holds: the CLI edits only through our MCP server, and the tools the in-app agent hides (tx, undo, MCP token, `allow_plugin`) are denied to it too. Claude Code runs with built-in tools off (strict MCP config, no disk or shell). Codex is experimental: `codex exec --sandbox read-only` has no switch for its own shell, so it can still read files (and its env, which holds the session's MCP token); its MCP auto-approval in `exec` is unverified. Then the UI wraps the run in one agent `begin_tx`/`end_tx` so a reply is one undo step. Desktop app only; Playwright can't reach it, so its UI is covered by vitest with a fake runner and the runner by Rust tests with a fake CLI. Provider API keys moved from the agent panel to Settings → AI Provider Keys.
- 2026-11-28 · Pandora programmable DSP effect (`EffectKind::Pandora`, crate `rdaw-pandora`) uses a pure-Rust, zero-allocation, fuel-metered bytecode VM with C/Rust-like DSP syntax, persistent scalar/array state, and built-in radix-2 `fft`/`ifft` intrinsics instead of embedding `libfaust` or Cmajor · avoids C++/LLVM native build dependencies on WSL and Windows MSVC, compiles off-thread in <1 ms with exact `line:col` diagnostics, enforces hard memory/fuel/output-safety limits, passes `assert_no_alloc` on the audio thread, and crossfades smoothly (~15 ms raised-cosine) across live program swaps. Source code and declared parameter values persist in the Loro doc (`pandora_source`/`pandora_name`/`pandora_preset_id` + `params`), participating in undo, branches, and multiplayer; reusable programs live in `<app data>/ramiwebdaw/pandora/` (`$RDAW_PANDORA_DIR`).
- 2026-11-29 · Added `Instrument::Resynth { model: ResynthModel }` (§3.1) — a compact parametric sinusoidal + band-noise note model (capped at 48 partials × 16 envelope points + 10 noise bands, defensively validated/clamped at materialize) with spectral-envelope (formant) preservation across pitches and an optional derived ~30 ms attack audio blob (`derived_from: "resynth_attack"`), played by a fixed-size zero-allocation `ResynthPool` in `rdaw-engine`.
- 2026-11-29 · MIDI controller input (Rami asked for it; it was in product.md §8 "Not in Phase 0") reads Web MIDI in the UI (`ui/src/midiInput.ts`) and feeds the PC-keyboard path (`audition_note`, `add_notes` when recording) instead of a native `midir` input in the host · smallest change that keeps command parity, no native code WSL can't build. Cost: no Mac (WebKit lacks Web MIDI), no note-off sustain, WebView2 permission behavior unverified; move to a host input when those matter.
- 2026-11-30 · User SoundFonts: `Instrument::SoundFont { font, bank, preset, .. }` stores the `.sf2` blob's BLAKE3 hash directly in the instrument (not a `project.audio` entry, which is decoded audio), so the missing-blob scan (`missing_blob_hashes`) also walks SoundFont instruments. The host parses fonts into a bounded process-wide rustysynth table (`rdaw_engine::load_font`) and notes pre-render at compile time through the same cache as GM (key now includes font + bank). Presets are listed by a header-only `phdr` reader in core (`crates/core/src/soundfont.rs`), so big fonts are never fully loaded just to list them. Free fonts are only recommended in the Browser (name, license, credit, source link), never downloaded by the app. Cost: rustysynth keeps a whole font in RAM (MuseScore General ≈ 215 MB) and SF3 is unsupported.
- 2026-11-29 · Long jobs lock the UI through one transport wrapper (`ui/src/busyLock.ts`) around every dispatch from the window (panels and the in-app agent) · per-component busy flags missed the agent and died with their view. Jobs an external MCP client starts are not announced (the host has no job list to watch).

- 2026-11-30 · CLI prompt parity: Codex loads the DAW rules from a per-run `system.md` via `model_instructions_file` (replaces its default coding instructions); Claude continues to append the same rules to its system prompt. Stdin contains only current project/taste context, chat history and the user request. This fixes instruction placement without changing MCP permissions, authentication or model selection.
- 2026-11-30 · Added top-level read-only `hear` query (`crates/core`, `crates/headless/src/hear.rs`, `crates/analysis/src/{timing,auditory,masking,tuning,stereo,diff}.rs`, `crates/engine::render_offline_stems`) as a recommended perceptual check for all models · separates physical measurement (Gammatone P-center microtiming decomposed into MIDI/swing/physical-lag/acoustic attack, cross-voice flams, single-pass stereo BS.1770-4/LRA/pumping, 38-ERB Moore–Glasberg / ISO 532-2 loudness, exact partial-loudness masking with track/return culprit attribution, low-mid mud / presence harshness, per-note MIDI/audio tuning & cross-track unison beating, stereo/low-end mono phase compatibility, clipping/DC/click artifact detection, and loudness-matched `compare_moment`/`compare_branch` edit diff with per-track deltas and collateral-regression flags) from human-JND judgment (`audibility_ratio`, `d_prime`, `tier`), keeping `render_and_analyze`'s schema clean; plus optional read-only `listen` query (max 30 s stereo 16-bit WAV, MCP `ContentBlock::audio`, gated by `audioInput` capability in the UI agent loop) for audio-input models.

- 2026-12-01 · Continuous mixer/effect/synth gestures use the runtime-only `preview_param` Command as the engine fast path promised in §3.1: core validates against the matching committed setter but never writes or syncs intermediate values; the dispatcher resolves ids to compiled bus/slot/patch indices and sends fixed-size `LiveParam` writes over the control ring, where they mutate the same allocation-free `LiveGraph` automation uses. Only the release setter commits history. Unsupported plugin/Pandora-owned params still validate but wait for the release recompile.
- 2026-12-01 · Performance layer (docs/ideas/player-plan.md; outside the milestone order at Rami's request): `Pattern.performance` = `{on, notes: note id → NotePerformance}` (shift_ms ±2000 for phrase rubato, gate 0.05–16 for let-ring, bend curve, vibrato, expr curve), stored per pattern as `perf_on` + a `perf` map of note id → gesture JSON string (per-note keys so peers editing different notes both win; JSON parsed and clamped at materialize, 16 KiB cap per entry, ids of deleted notes dropped). `set_performance` writes it; the written notes never change and `on: false` renders byte-identical to no performance. Every engine follows shift_ms/gate; GM/SoundFont also follow bend/vibrato/expr inside the per-note pre-render (RPN bend range ±24, CC11, 64-frame control steps), with the exact gestures in the GM cache key. Synth/Osmium/Resynth voices follow them live (phase 2): `SynthEvent` carries a boxed fixed-size `Gestures` that the voice copies at trigger (no heap on the audio thread, survives project swaps); the synth voice pool lives on the heap since voices grew to ~3 KB. VST3 copies the same gestures into its held voices and sends 64-frame note-expression updates, with MIDI pitch bend/CC11 as a single-note fallback. Patterns rebuilt from new notes (capture, dice) start without a performance. Cost: `hear` judges timing against the written grid, so shifts read as early/late; conflict views ignore gesture-only changes; >32 performed notes outgrow the GM render cache, so recompiles re-render them.
- 2026-12-03 · Slurs (performance phase 3): `NotePerformance.slur` joins a note into the one before it at compile time (`rdaw_core::phrase::slurs`): a one-note line with at most a 16th rest becomes one sounding note whose `bend` steps (30 ms ramp) to each joined pitch, so GM/SoundFont renders a slurred line as one note (no longer strictly one render per written note), and Synth/Osmium/Resynth get it through the same bend (VST3 too where the plugin takes per-note Tuning; the single-note MIDI fallback only bends ±2 semitones). Slurs only join notes inside the clip's window (split/trimmed clips keep their notes). Pattern events never chase, so starting playback inside a slurred line is silent until the next attack. Chords, longer rests and lines past the curve limits (32 points, 12 s, ±2400 cents) keep their own attacks; kits and samplers ignore slurs. Offsets use the written grid (swing and the joined notes' own shift/vibrato are ignored).
- 2026-12-04 · The in-app agent sends each tool's summary paragraph + `Example:` and only the `$defs` its schema uses (same shape as the MCP `tools/list`), not the full `tools.json` text (§ agent); the model calls `describe_tool` for full rules. Cuts ~420 KB to ~120 KB per request.

### Agent Studio workspace and A2UI (2026-11-30)

An alternate layout of the existing SolidJS shell, not a new agent or music
engine. `App` retains one mounted `AgentPanel` as users switch between Studio
and the full DAW. Its chat, model/provider setup, streaming, cancellation and
undo transactions continue through the existing transport. The session panel
reads the same context and transport mirrors and uses the existing
`list_history`, `preview_moment`, and `restore_moment` commands.

For generative UI, the Studio prompt advertises a deliberately limited A2UI
v0.9.1 Basic catalog (https://a2ui.org/specification/v0.9-a2ui/).
`agent/a2ui.ts` validates paired `createSurface` and `updateComponents` JSONL
messages embedded in fenced assistant replies; `AgentStudioReply` renders only
literal Text, Card, Row, Column and Button components as native Solid nodes.
The only event, `suggestPrompt`, fills the existing composer without submitting
or dispatching a command. The original reply (including its optional surface)
is persisted by the existing chat command. Invalid/partial surfaces degrade to
plain chat; no scripts, HTML, network resources, dynamic bindings or arbitrary
commands are accepted. This is a scoped protocol adapter rather than a claim of
full A2UI renderer conformance. Future components should extend this allowlist
with explicit typed interactions.
