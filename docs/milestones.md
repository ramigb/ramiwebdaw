# RamiWebDAW: Phase 0 Milestones

> Do them in order. A milestone is **done** only when `scripts/check.sh` passes, including its Playwright story. Then Rami runs the Windows checklist. Don't build the next milestone's features early. Small fixes to earlier milestones are fine.
> New commands automatically become agent + MCP tools. From M3 on, every milestone's user story also needs a scripted tool-plan test.
> Hero prompts are in `product.md` §7.

| # | Milestone | Why here |
|---|---|---|
| M0 | Foundation on Loro | Everything (undo, branches, multiplayer) rests on it |
| M1 | Sound out | |
| M2 | Beat in 60 seconds | First real use, no agent |
| M3 | Agent v1 | The agent grows with every later milestone |
| M4 | Piano roll + Synth + 808 | |
| M5 | Arrangement + sections | |
| **M6** | **Explore: stacks, dice, history, branches** | **The north star, as early as it makes sense** |
| M7 | Recording + audio editing + analysis | |
| M8 | Slicer | |
| M9 | Mixer + effects + automation | |
| M10 | Agent senses + energy curve | |
| M11 | Local AI runtime + vibe search | |
| M12 | Stem splitting | |
| M13 | Hum + beatbox | |
| M14 | Taste memory | Needs M11 embeddings + M6 keep/discard signals |
| M15 | Multiplayer | The doc is already mergeable since M0, so this is mostly networking |
| M16 | Ship Phase 0 | |

---

## M0: Foundation on Loro (the pipe)
**Goal:** one command travels UI → core (Loro) → event → UI, with undo, save/load, branches-ready history, and MCP.
- Cargo workspace (`core`, stubs for `engine`, `analysis`, `ml`, `net`, plus `headless`), `src-tauri`, `ui`, `scripts/check.sh`, AGPL `LICENSE`, `.gitignore`, git repo.
- The Loro doc schema + materialize into the typed `Project`, with origins and commit messages.
- Commands: `set_tempo`, `rename_project`, `undo`, `redo`, `begin_tx`/`end_tx`, `new_project`, `save_project`, `open_project`, `list_history`. Query: `get_context`.
- Schema export → `ui/src/gen/` + a staleness check. `rdaw-headless --ws` / `--mcp-stdio`. `TauriTransport` + `WsTransport`.
- UI: the empty docked shell, a tempo field, undo/redo, theme tokens.

**Done when:**
- Property tests: undo round-trip, save/load round-trip, **two peers editing concurrently converge** (in-memory op exchange), **fork + edit both + merge** yields a valid project, and materialize survives garbage ops.
- Playwright: tempo 120 → shows 120 → Ctrl+Z → 90.
- MCP stdio smoke test: list tools, `set_tempo`, then `get_context` reflects it.

**Windows check:** `npm run tauri dev` opens, tempo + undo work.

---

## M1: Sound out
- Engine: cpal output (WASAPI; ASIO behind a feature flag), transport, scheduler, metronome, offline render.
- Sampler Kit voice. `Track`, `Slot`, `Pattern`, `Note`, `PatternClip`.
- Commands: `add_track`, `create_pattern`, `add_notes`, `remove_notes`, `update_notes`, `add_pattern_clip`, `set_audio_device`, `list_audio_devices`, transport commands.
- The starter kit generator (`assets/kit/generate`): kick, 808 kick, snare, clap, rim, closed/open hat, shaker, tom, 2 percs, crash. 48 kHz 24-bit.
- UI: transport bar, playhead, Settings → audio device.

**Done when:** 4-on-the-floor at 120 BPM → onsets at 0/0.5/1.0/1.5 s (±1 ms). Loop wraps. Metronome on the beats. No allocations in the audio callback (`assert_no_alloc`).

**Windows check:** pick a device (ASIO if available), a kick loop plays clean at buffer 256.

---

## M2: Beat in 60 seconds
- Step sequencer (`toggle_step`, per-step velocity + pitch, `set_row_length`, `set_swing`, `set_pattern_length`).
- Sampler pads (`add_pad`, `update_pad`, `remove_pad`, choke groups, one-shot/gated).
- Browser: instruments/presets, starter kit, user folders, name search (`search_samples` mode `name`), preview, drag onto a pad/row.
- PC keyboard as piano. The default new project (90 BPM, Drums track, starter kit on 8 rows, a 16-step pattern open). `Space`, `F6`.

**Done when:** swing 50% timing is exact. Polymeter 12-over-16 writes the right ticks. Choke works. Playwright: click a basic beat → play → `get_pattern` matches. `search_samples("kick")` ranks kit kicks first.

**Windows check:** launch → a beat you like in < 60 s (stopwatch).

---

## M3: Agent v1
- Agent panel (collapsed, `Ctrl+K`), provider/model picker, keys in the keychain, streaming, tool chips, Stop, chat stored in the doc.
- Tools from `tools.json`. Transaction per turn with `agent:` origin. Context injection. `system.md`.
- `scale_notes`, `chord_notes`, `list_instruments_and_presets`, `list_param_descriptors`, `undo_history`, `set_key`, `show`, `select`.
- `evals/` runner (Node + `WsTransport` + headless).

**Done when:** the scripted plan for hero 3 part 1 passes. A turn with 5 tool calls = 1 undo step, and Stop mid-turn = still 1 step. The parity test passes. An eval exists for hero 3 part 1.

**Windows check:** a Claude key → the boom-bap prompt → a beat appears live → one Ctrl+Z removes it.

---

## M4: Piano roll + Synth + 808
- Piano view (F7) of the same pattern: draw/select/move/resize/delete/duplicate, snap, velocity lane, ghost notes, scale highlight.
- Synth + presets, the 808 preset, Sampler Melodic. `set_instrument`, `set_instrument_param`. PC keyboard recording.

**Done when:** synth A4 → 440 Hz ±1. The 808 glides on overlapping notes without a retrigger onset. Playwright: draw in Piano → shows in Steps. The scripted plan for hero 3 part 2 passes.

**Windows check:** a hand-written 808 line, glide sounds right.

---

## M5: Arrangement + sections
- Playlist home view (F5): tracks, pattern clips (linked via slot, `make_slot_unique`, looping), move/trim/split/duplicate/delete/mute, snap, ruler loop.
- Audio tracks + `import_audio` (copy + BLAKE3 hash) + waveforms.
- Track ops + `set_track_role`. **Sections** (`add_section`/`update_section`/`remove_section`, click to loop).

**Done when:** mute/solo/looping/audio placement render-tested. A linked slot edit changes all clips, and after unique only one. Playwright: an 8-bar arrangement with 2 patterns + 1 WAV + 2 sections.

**Windows check:** drag an MP3 from Explorer, it plays in time.

---

## M6: Explore (north star)
- **Stacks:** `add_alternative`, `set_active_alternative` (quantized while playing), `set_keeper`, `clean_stack`, `remove_alternative`. Stack badge + popover with mini previews, `[` `]`.
- **Dice:** the mutator pipeline (drums + melodic), strength, seed, `Shift+D`.
- **History scrubber:** `list_history`, `preview_moment` (read-only view + playback of that moment), `restore_moment`, auto-labels from commit messages.
- **Branches:** `create_branch` (incl. from a moment), `switch_branch`, `merge_branch`, semantic conflict detection, `resolve_conflict`, a branch picker in the top bar.
- Agent: system prompt rule "rewrite = add_alternative". The tool plan for "another bassline" adds to the stack.

**Done when:**
- Engine: an alternative switch requested mid-bar lands exactly on the next bar's sample. No clicks (no sample discontinuity > threshold at the switch).
- Dice: same seed → identical output. 1,000 random seeds → all in key, all inside the pattern, none empty. Strength 0.1 changes fewer notes than strength 0.9 (on average).
- History: render of a previewed moment = render taken at that time. Restore → the project equals that moment, and history only grew.
- Branches: fork → edit both → merge → expected union. A conflicting same-note move → 1 conflict reported → resolve → valid.
- Playwright: make a beat → Dice ×3 → flip with `]` while playing → keep #2 → clean stack → scrub history back → hear the old version → restore.

**Windows check:** flip alternatives while the beat plays. It must feel instant and always in time. Dice should make useful variations more often than not (report a rough hit rate to tune the mutators).

---

## M7: Recording + audio editing + analysis
- Recording (arm, monitor, takes stack on re-record, `set_active_take`), latency offset + loopback calibration.
- `split_clip`, `trim_clip`, `set_clip_fades`, `set_clip_gain`, `normalize_clips`, `strip_silence`, `delete_range`.
- The full `analysis` crate, `analyze_audio`, `render_and_analyze`.

**Done when:** analysis truth tests pass (onsets ±5 ms, YIN ±10 cents, LUFS ±0.5, BPM ±1). The hero 2 scripted plan passes on the tone-burst fixture. A fake-input recording lands at the right tick after compensation. Recording twice over a range → 2 takes.

**Windows check:** record your voice, calibrate, ask the agent to clean it up.

---

## M8: Slicer
- Slicer instrument + view, `set_slice_markers`, `auto_slice`, `slicer_to_kit`. Slices appear as step rows.

**Done when:** the hero 1 scripted plan passes (markers ±5 ms, every slice triggers). An eval exists for hero 1.

**Windows check:** drop a breakbeat, auto-slice, play slices from steps.

---

## M9: Mixer + effects + automation
- Mixer (F9): strips, sends, 2 default returns, insert chains, meters. EQ, Reverb, Delay, Compressor (+ sidechain), Limiter (master default).
- Automation lanes + drawing.

**Done when:** EQ low-cut attenuates 50 Hz ≥ 12 dB. Delay at the synced time. Reverb decays. Limiter ≤ ceiling. Sidechain ducks. A volume ramp lowers RMS. A sidechain cycle is rejected with a helpful error. Playwright: reverb send + meter moves.

**Windows check:** mix a beat, a smooth filter sweep with no zipper noise.

---

## M10: Agent senses + energy curve
- `spectrogram_png` + `view_spectrogram` (image to vision models, MCP image content).
- Energy lane (`set_energy_points`) + **Fill from curve** (`fill_from_curve` → a new branch).

**Done when:** the spectrogram test (size, axes, a bright band at a known sine). Fill from curve: high-energy sections have more active roles than low ones, and it always goes in a new branch. The hero 5 scripted plan passes. An eval exists for hero 5.

**Windows check:** ask the agent "what's muddy in my mix?" with a vision model. Draw a curve → Fill → listen to the branch.

---

## M11: Local AI runtime + vibe search
- `crates/ml`: `ort`, `models.toml` (URL + SHA-256), `download_model` with progress, DirectML/CPU.
- CLAP audio + text encoders. A background embedding index per folder. `search_samples` modes `vibe` + `both`.
- `scripts/fetch-models.sh`.

**Done when:** a bad hash is rejected. Text "kick drum" ranks synthesized kicks above hats/pads. Search over 10k fake embeddings < 100 ms. The UI stays responsive while indexing (Playwright: interact during indexing).

**Windows check:** index your real sample library, try 5 vibe searches, rate the results.

---

## M12: Stem splitting
- HT-Demucs via `ort` (check `stem-splitter-core` first), chunked with overlap-add, background job + progress + cancel. `split_stems` creates linked audio tracks.

**Done when:** the ONNX output matches the reference within ≥ 0.99 correlation on a reference clip. On the synthetic mix, drum stem correlation ≥ 0.8. Cancel leaves no half-made tracks. The hero 4 scripted plan passes. An eval exists for hero 4.

**Windows check:** split a real song (GPU and CPU), time it, then slice the drums.

---

## M13: Hum + beatbox
- Basic Pitch ONNX + note post-processing in Rust → `hum_to_notes` (quantize + optional key snap → a new alternative).
- `beatbox_to_pattern`: onsets → CLAP zero-shot label + spectral fallback → kit pads → a new alternative.
- Hum / Beatbox buttons that record N bars from the input.

**Done when:** the hero 6 fixture ≥ 90% of notes correct. A synthesized beatbox fixture (kick-like / snare-like / hat-like hits) → ≥ 85% labeled correctly. The hero 6 scripted plan passes. An eval exists for hero 6.

**Windows check:** hum a melody and beatbox a beat into a real mic.

---

## M14: Taste memory
- `taste.json` stats + notes, updated from keep/clean/keeper/export signals. Dice and the agent use the active profile. Settings → Taste (view stats, edit notes). `export_taste` / `import_taste` / `set_active_taste`.

**Done when:** keeping high-swing dice results shifts the profile's swing mean. Dice with a profile is statistically closer to the profile than without (over 500 seeds). **An exported `.taste` contains no paths, file names, or peer IDs** (test scans the file). Import → active → the agent's `get_taste` returns it.

**Windows check:** after a week of real use, does "with my taste" sound like you?

---

## M15: Multiplayer
- `crates/net`: iroh endpoint, `rdaw/sync/1` op sync, iroh-blobs audio by hash, presence (cursors, selection, playing), invites/revoke/join/leave/follow.
- UI: Share button, peer avatars, colored cursors and edit highlights, "Sam's agent" labels.

**Done when:** 3 headless peers on localhost: join by ticket, random concurrent edits converge, missing audio transfers and verifies, a revoked ticket is rejected, a malformed op/blob is dropped without a crash, undo only affects the local peer's ops. Playwright with 2 browser contexts: one edits, the other sees it within 500 ms.

**Windows check:** jam with a friend over the internet (different networks), both with agents.

---

## M16: Ship Phase 0
- `export_mix` WAV + MP3. Complete Settings. The MCP HTTP server (off by default, token).
- First-run: the default project + the hint "Click steps to make a beat · Shift+D to roll the dice · Ctrl+K to ask the agent".
- Tooltips everywhere, theme polish, the Windows installer.

**Done when:** an exported WAV is sample-identical to the offline render. The MP3 duration is ±1 frame. **All 6 hero evals pass on Claude** (with Rami's OK), and hero 3 passes on one other provider. `check.sh` green. Installer built.

**Windows check:** a fresh install on a clean user → make a track with and without the agent, use dice + history + a branch, invite a friend, export, share.
