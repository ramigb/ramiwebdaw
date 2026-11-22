# Decisions
Append-only. Each entry: date · decision · why. To change one, add an entry that supersedes it.

## 2026-11-19 · Kickoff (from the interview with Rami)
- Open-ended run (goal.json timebox.total_min null, a new Epoptes mode): no time box; progress = milestones done + done-when tests passing · Rami wants focus on progress and parity, not time
- One job covers all of Phase 0, M0→M16 · Rami's choice
- Pause for Rami's review after M0 only; other milestones continue straight on, each sends a Telegram "Windows check ready" · the Loro foundation is the riskiest decision
- Team: orchestrator Claude Opus/high; engineer + frontend Devin SWE-2 High; helper Devin GPT-6 Luna medium; qa Devin GPT-6 Luna low; critic Claude Opus/high at milestones · Rami's choice
- Devin out of usage → block + wait, no fallback engine · Rami's choice
- No per-cycle budget cap; soft cap 60 min, timeout 120 min · Rami's choice; Rust builds are slow
- Repo lives in WSL at ~/code/ramiwebdaw (git checkpoints, never pushed); Rami's Windows side clones it for checks · /mnt/d was slow and flaky in past runs
- One heavy process (cargo or Playwright) at a time · 7 GB RAM in WSL; past runs flaked with parallel builds
- cpal (audio device I/O) behind a cargo feature enabled only by src-tauri; Linux tests use the offline/null device · WSL has no ALSA dev headers and tests must not need audio hardware
- Approval list: money/paid APIs/real-LLM evals, non-AGPL-compatible deps, docs/product.md changes, sending anything out (Telegram + package/model downloads pre-approved) · Rami's choice
- Milestone ids M0..M16 match docs/milestones.md; scripts/milestones-check.sh takes an optional milestone id and is the progress gate (D2)

## 2026-11-19 · cycle 1
- 2026-11-19 · Crate names fixed: rdaw-core, rdaw-engine, rdaw-analysis, rdaw-ml, rdaw-net, rdaw-headless; src-tauri package = rdaw-app (not a workspace member in WSL) · later cards and check.sh rely on them
- 2026-11-19 · A minimal scripts/check.sh (fmt, clippy -D warnings, cargo test) ships with C-1; C-10 extends it · CLAUDE.md requires check.sh before every commit, C-10 is nine cards away
- 2026-11-19 · C-1 runs alone (no parallel M0-7): M0-7 needs npm installs, gen types (C-5) and the WS wire format (C-6). Split C-7 later: (a) scaffold + theme + docked placeholders + Transport interface with a fake + vitest, after C-1; (b) WsTransport + tempo field + undo/redo, after C-5/C-6 · avoids building against an invented protocol
- 2026-11-19 · Workers adding crates (loro, rmcp, schemars...) must take versions from `cargo add`/`cargo search`, not memory · architecture.md pins "current stable" at M0
- 2026-11-19 · rust-toolchain.toml pins 1.93.0 (the installed stable) with rustfmt + clippy
- 2026-11-19 · Wire format: Command/Query are adjacently tagged serde enums {"cmd"|"query": name, "args": {...}}, all struct variants · one shape for WS, MCP and the UI
- 2026-11-19 · A project on disk is a directory holding project.loro (later branches/, audio/) · architecture §3.2 stores branches as branches/<id>.loro next to it
- 2026-11-19 · list_history stays a Command (non-undoable, read-only) as milestones.md lists it · follows the spec's wording
- 2026-11-19 · Verified C-1..C-3 by running scripts/check.sh myself instead of a qa dispatch · Devin's gate refuses `bash scripts/check.sh` (qa would hit it too) and the full check takes ~3 min; checked test names + exit codes in target/check-c1-*.log
- 2026-11-19 · C-4: one command = one history entry, even when repeated with the same value (delete+insert forces an op; envelope carries a counter so peers don't merge changes) · history must match across peers for convergence
- 2026-11-19 · tools.json = {version, tools:[{name, kind, description, input_schema}]} generated from Command/Query doc comments; MCP + agent read the same list · single source for parity
- 2026-11-19 · WS protocol: `{id,cmd|query,args}` → `{id,ok,value,changed}` / `{id,ok:false,error{code,message}}`; push `{"event":"project_changed"}` to all clients · matches ui Transport DispatchResult
- 2026-11-19 · Default new-project tempo changed 120 → 90 BPM (orchestrator one-line fix) · product.md line 39 + the M0 story "120 → Ctrl+Z → 90" starts at 90
- 2026-11-19 · Ran C-7 and C-4's check.sh concurrently (npm ci + vitest beside cargo) · C-4 had finished installing deps; vitest is light
- 2026-11-20 · src-tauri is excluded from the workspace (root Cargo.toml `exclude`) and reuses rdaw_headless::dispatch::Dispatcher for IPC · no duplicate command parsing; dep weight logged as card C-28
- 2026-11-20 · No cpal in M0 src-tauri (engine is a stub until M1); comment marks where M1 enables it · avoid "for later" code
- 2026-11-20 · Playwright webServer for rdaw-headless waits on its "listening ws://" stdout line, not `port` · the ws server rejects HTTP probes, which cost 4.5 min per run
- 2026-11-20 · Root package.json holds @tauri-apps/cli; `npm install` at root postinstalls ui · `tauri` CLI must run where src-tauri is found
- 2026-11-20 · Fixed critic med "Enter keeps focus so Ctrl+Z edits the text" myself (commit + blur on Enter) before Rami's M0 Windows check · 3-line fix, verified by vitest + e2e
- 2026-11-20 · M1 crate direction: rdaw-engine depends on rdaw-core; `rdaw_engine::compile(&Project, &SampleBank) -> EngineProject` lives in engine (arch §4 says "core compiles") · core stays free of DSP/audio types; logged as a Deviation
- 2026-11-20 · Runtime state NOT in the Loro doc: play/stop, playhead, playing flag, audio device. They are still `Command`s (parity, non-undoable) that core accepts without doc writes; the host (headless Dispatcher / src-tauri) owns the Engine and applies them. `get_transport` query reports them · would sync to peers and pollute history
- 2026-11-20 · loop_region + metronome ARE in the doc (Project model §3.1, saved with the project) but committed with origin prefix `transport:` excluded from the UndoManager, so undo skips them (§3.4 "not undoable") · honors both doc sections
- 2026-11-20 · cpal behind cargo feature `audio-out` on rdaw-engine, off by default; check.sh never uses --all-features. WSL lacks ALSA headers (pkg-config alsa=1) and installing system packages is out of scope · src-tauri enables the feature; live output is verified only in Rami's Windows check
- 2026-11-20 · Kit voices map GM keys (36 kick, 35 808 kick, 38 snare, 39 clap, 37 rim, 42 closed hat, 46 open hat, 70 shaker, 45 tom, 60/61 percs, 49 crash); kit samples referenced as `kit:<name>` · M2 pads build on it
- 2026-11-20 · Kit freshness test byte-compares regenerated WAVs; uses platform libm sin/exp, so a Windows `cargo test` could differ in rare LSBs · accepted: Windows check doesn't run cargo test; switch to a tolerance compare if it ever fails there
2026-11-20 · Kit WAVs are embedded (include_bytes!) and decoded with hound, not symphonia · kit is our own 48k/24-bit WAV; symphonia comes with user-sample import (M7).
2026-11-20 · Retriggering a kit pad overlaps (new voice), no choke groups yet · simplest; open/closed-hat choke can come with M4 sampler work.
2026-11-20 · Split C-37: engine host side (C-37) vs headless/src-tauri wiring (C-41) · too big for one ~45 min card.
2026-11-20 · cpal device id = device name · cpal has no stable cross-session id in 0.18; names are what users see.
2026-11-20 · Verify cpal code in WSL via `cargo check/clippy --target x86_64-pc-windows-msvc --features audio-out` (target installed c5) · WSL has no ALSA; Linux build of the feature impossible.
2026-11-20 · Project swaps keep voices sounding (voices hold Arc<[f32]>; kit/click buffers OnceLock-pinned so never freed on audio thread) · arch §4 glitch-free swaps; M7 user samples need off-thread buffer retire.
2026-11-20 · Verified C-35/36/37 by running full check.sh myself instead of a qa dispatch · check.sh covers each card's commands and only one cargo process may run at a time.
2026-11-20 · Engine::set_project returns the retired Arc; CpalOutput::close waits ≤ 2 s, then returns a fresh (disconnected) renderer · keeps dealloc off the audio thread; a wedged device must not hang the host.
2026-11-20 · #[allow(clippy::result_large_err)] on CpalOutput::open · Err carries the ~2 KB renderer back for fallback; called once per open.
2026-11-20 · c6: C-41 split; cpal/devices/src-tauri became C-42 · >45 min as one card
2026-11-20 · c6: Dispatcher takes `playing` from its last sent intent, not EngineHandle::is_playing · is_playing lags until the renderer drains; play→stop could lose the stop
2026-11-20 · c6: device switch always builds a fresh engine channel; failed named device → system default → NullOutput, selection reset to null, error audio_device_unavailable · avoids the CpalOutput::close timeout/disconnected-renderer gotcha; a bad pick never silences Windows
2026-11-20 · c6: without audio-out, set_audio_device with a named id now errors (audio_device_unavailable) · honest: that build has no devices
2026-11-20 · c6: orchestrator ran check.sh itself instead of a qa worker for C-41/C-42 · check.sh is needed before every commit anyway; Devin can't run it
2026-11-20 · c6: Windows M1 kick loop = scripts/kick-loop.mjs over ws using only real Commands (C-43) · M1 has no note UI; keeps parity (no UI-only or host-only demo path)
2026-11-20 · c6: C-30 seeded src-tauri/Cargo.lock by copying the root lock · cargo keeps shared pins, adds tauri deps on Windows
2026-11-20 · c7: kick-loop.mjs sets tempo 120 itself · default project tempo is 90 (product), the Windows check expects 120.
2026-11-20 · c7: M1 closed with 2 med + 3 low critic fixes as cards (C-45..C-49) · no high fixes; ASIO flag deferred to C-45 (can't build ASIO in WSL).
2026-11-20 · c7: polymeter is write-time only · set_row_length changes how toggle_step writes; notes stay the single source of truth, engine just plays notes.
2026-11-20 · c7: set_pattern_length is non-destructive · notes beyond the end stay in the doc and are skipped by the compiler; growing back restores them.
2026-11-20 · c7: swing curve · amount 1.0 = triplet feel (the 2nd 16th of each 8th moves from 240 to 320 ticks, delay = amount × 80 ticks), like Ableton; applied as a piecewise-linear warp per 8th note at compile time (doc notes untouched). 50% = 40 ticks.
2026-11-20 · c8: split C-52 → C-59 (core pads) + C-60 (engine choke/gated/ADSR); C-54 keeps library+search, preview/audition → C-62 · cards were >45 min and core+engine at once
2026-11-20 · pad `sample` in the doc = "kit:<name>" or (later) an AudioId; local folder paths are never written to the doc · peers must never receive local paths (architecture §trust); folder samples reach pads via import_audio (copy+hash)
2026-11-20 · starter kit hat_closed + hat_open share choke group 1 · standard drum-machine behaviour, makes "choke works" audible by default
2026-11-20 · PC keyboard uses KeyboardEvent.code (physical keys), FL layout, Z row = base (C3=48), Q row = base+12, Minus/Equal shift octave · layout-independent, matches FL muscle memory
2026-11-20 · c9: in M2 the browser drags only kit samples onto pads; folder samples are listed + previewable (.wav via hound) but not droppable until import_audio (M5) · doc never stores local paths; preview_sample path must sit under a library folder
2026-11-20 · c9: preview_sample/audition_note are Commands (changed:false, no doc write); core validates, headless Dispatcher sends the engine a preview voice · parity: every user action is a Command, core owns no audio
2026-11-20 · c9: split C-57 → C-63 (keys→audition_note, Rec mode, browser preview click; vitest) + C-57 (Playwright beat story) · C-57 needs Playwright (heavy) and the C-53 default project; C-63 can run beside C-53
2026-11-20 · c9: Rec arm + octave are UI-local state; recorded notes go through add_notes · arming is not project state (like panel focus); parity holds because every written note is a Command
2026-11-20 · c9: default project seeded as normal commits before the UndoManager binds (not an excluded origin); add_track keeps 12 pads, the default Drums uses DEFAULT_PADS (8) · undo can't remove the defaults; reuses add_track/create_pattern/add_pattern_clip internals
2026-11-20 · c9: M2 closed with 3 med + 3 low critic fixes as cards (C-64..C-69) · no high fixes; per-step pitch (C-64) is a real gap but not a done-when item
2026-11-20 · c10 · M3 split into C-70..C-81 (12 cards); show/select + list_instruments/list_param_descriptors merged into C-72 · keep cards ≤45 min, last = M3-check
2026-11-20 · c10 · Default project key = C minor · set_key needs a default; minor fits the beat-first default project
2026-11-20 · c10 · Same-value set_key/set_tempo/rename_project are no-ops (changed:false, no commit) · a zero-diff commit left an empty undo item (undo returned false); found by properties undo_round_trip
2026-11-20 · c10 · Agent origin = optional top-level "origin":"user"|"agent" on WS frames and Tauri dispatch request objects (default per transport) · the in-UI agent shares the user's transport; free strings rejected
2026-11-20 · c10 · begin_tx/end_tx/undo/redo/new_project/open_project/add_chat_message hidden from the model's tool set (still in tools.json, parity holds) · the loop owns the one-tx-per-turn rule; a model calling them could break it
2026-11-20 · c10 · API keys = host KeyStore (Tauri keychain cmds get/set/delete_api_key; memory-only in browser dev), not Commands · §9 "keys unreachable by tools"; provider/model choice = host pref in localStorage "rdaw.agent.model", not project state
2026-11-20 · c10 · Chat = add_chat_message command with an undo-excluded origin prefix, skipped by list_history · "chat stored in the doc" but Ctrl+Z must not remove chat
2026-11-20 · c10 · Scripted (no-LLM) provider uses MockLanguageModelV4 from ai/test inside the shipped UI · lets the Playwright story + evals runner exercise the real loop with no network; only shown in dev
2026-11-20 · c10 · Orchestrator verified C-70/71/73/74/75/79 itself (vitest/typecheck/eval runs + full check.sh) instead of qa workers · qa can't run check.sh/gen-schema anyway; full check.sh ran twice, logs target/check-c10*.log
2026-11-20 · c10 · src-tauri/src/lib.rs origin edit (C-73) is blind (not compiled in WSL) · name it in the M3 Windows-check notice with C-76's keychain/plugin-http edits
2026-11-20 · c11: get_context gets `full?: bool` (default false = capped at ~8000 chars, pattern notes → note_count + hint; full = everything but chat, used by the UI mirror in store.ts) · the UI mirror needs every note, the agent injection needs ≤ ~2k tokens; one query, two budgets.
2026-11-20 · c11: `show(view, target?, range?)` ships without `mode` · nothing in product.md defines show modes yet; add when a milestone needs it.
2026-11-20 · c11: show/select are runtime Core state (not in the Loro doc), changed:true so the mirror re-reads; exposed under get_context.view · architecture lists View as not undoable; peers should not share each other's view.
2026-11-20 · c12: M3 closed with 3 med + 2 low critic fixes (C-93..C-97), no high · every done-when item has a passing test in milestones-check M3; ownerless tx (C-93) is a robustness risk, not a done-when gap.
2026-11-20 · c12: M4 split into 11 cards C-82..C-92; synth params are one registry `rdaw_core::SYNTH_PARAMS` (18 params) read by the engine by id · one source of truth for descriptors, validation and DSP defaults.
2026-11-20 · c12: piano view switching = core `show {view}` state (F7 piano, F6 steps), selection stays UI-local for M4 · parity: view is already a Command; `select` can carry piano selection later.
2026-11-20 · c12: C-82 worker choices accepted: melodic track with a missing sample is dropped at materialize (warning), missing root defaults to 60 · invalid remote data must not panic; a melodic sampler without a sample can't play.
2026-11-20 · c12: synth SVF cutoff clamped at 0.45·sample_rate (not 0.45·Nyquist) · keeps 10.8–20 kHz cutoffs meaningful; TPT prewarp is stable there.
2026-11-20 · c13: a tx whose ops net to zero leaves a Loro undo item with an empty inverse; undo/redo now loop past such items (C-98) instead of reporting undone:false · every Ctrl+Z must visibly act; the proptest found it.
2026-11-20 · c13: hero 3 part 2 pass excludes "Another bassline → 2nd alternative" (needs the alternatives stack of a later milestone; TODO in evals/hero3/check.ts) · M4 done-when only says the scripted plan passes.
2026-11-20 · c13: melodic sampler resolves only kit: sample refs; other refs compile to silence (import_audio arrives in M5) · no imported-audio path exists yet; never panic on it.
2026-11-20 · Playlist becomes the default view only in M5-8 (C-108), not C-106 · existing e2e + vitest expect Steps by default; flip once those stories are updated
2026-11-20 · M5 audio decoding: hound (WAV) + symphonia (MP3, MPL-2.0, AGPL-compatible) + blake3 (CC0/Apache-2.0) · licences clearly AGPL-compatible, no approval needed
2026-11-20 · make_slot_unique copies ALL of the slot's variants (same active + keeper), not just the active one · a uniqued clip keeps its alternatives stack, which M6 flips rely on
2026-11-20 · PatternClip gets an offset field (ticks into the pattern loop) · split_clip/left trim must not change the sound; logged as architecture Deviation in C-102
2026-11-20 · REVERSED: Playlist is the default view now (C-106 fix round), not in C-108 · core already defaulted to playlist (home view per product); updating 3 e2e stories to press F6 was cheaper than diverging UI from core
2026-11-20 · c15 · Project media: files copied to `<media_dir>/<blake3hex>` (no extension, decoders sniff). Unsaved project → temp dir `rdaw-media-<id>/`; save_project copies referenced files into `<dir>/audio/`; open → `<dir>/audio/`. Materialize drops AudioFiles whose hash isn't 64 hex (path safety) · simplest scheme, hash = path so no ext field; remote doc data must never shape a path.
2026-11-20 · c15 · C-104 split: (a) C-104 audio files + tracks (WAV), (b) C-118 AudioClip + add_audio_clip + gestures, (c) C-117 MP3 + audio_peaks · original card was ~2× the 45-min limit.
2026-11-20 · c15 · Verified C-116 myself: qa (Luna) sandbox rejected the `cd ui ; …` command chain · cheaper than a qa fix round; future qa briefs use cargo-from-root single commands.
2026-11-20 · c15 · C-118: split/left-trim advance ALL takes' src_offset_sec by the same seconds; gain/fades model-only until M7; get_context shows the active take flat (audio, src_offset_sec) · smallest shape the UI and agent need now.
2026-11-20 · c15 · C-104 + C-118 verified by orchestrator's own check.sh (new test names in target/check-c15b.log, check-c15c.log), not qa · qa sandbox issue, check.sh covers more.
2026-11-20 · c16 · C-105 audio clips: 1x playback, no time-stretch; clip len in ticks, audio cut at clip end or silent after file end; mono mixdown + linear resample (not rubato) · smallest thing that plays in time; stereo/clip fades/gain with M7 mixer.
2026-11-20 · c16 · Audio chase on set_playhead / play / loop wrap, NOT on project swap (voices hold their own Arc and survive) · avoids double playback; an edit that moves a sounding clip lets the old voice finish (shortcut comment in engine.rs).
2026-11-20 · c16 · Clip voices get a reserved tail of the voice pool; the headless audio cache never evicts (keyed by hash+sample rate) so audio-thread Arc drops are refcount-only · no-alloc rule with non-pinned user buffers.
2026-11-20 · c16 · C-115 split: (a) sections lane + audio clip blocks (done), (b) C-119 waveforms after C-117's audio_peaks. fake.ts refuses trim/split of audio clips (C-108 covers on real headless) · keep fake from guessing core math.
2026-11-20 · c16 · symphonia 0.5 (MPL-2.0, AGPL-compatible via MPL §3.3) added to core for MP3, named in architecture §5 codec · not an approval case.
2026-11-20 · c16 · Verified C-105, C-115, C-117, C-119, C-109 with the orchestrator's own check.sh / milestones-check runs (target/check-c16*.log), not qa · Devin sandboxes refuse redirects and tsc; check.sh covers more.
2026-11-20 · c16 · The audio decoder lives in crates/core/src/media.rs (core needs it for import_audio + audio_peaks; engine depends on core, so engine's decode_mono calls it) · one decoder, no dependency cycle.
2026-11-21 · c17 · M5 declared done with med/low critic cards open (C-121..C-124), same as M1-M4; C-120 (MP3 timing) done first since the Windows check depends on it.
2026-11-21 · c17 · C-108 e2e sends the Tauri drop's exact command sequence via ws (browser drops carry no file path); one drop = one tx "Drop audio". ui/e2e/node.d.ts declares the 3 node builtins structurally (no @types/node dep).
2026-11-21 · c17 · tone.mp3 fixture regenerated with a synthetic LAME/Info tag (make_tone_mp3.py, no ffmpeg); tag-less MP3s still decode untrimmed (inherent to tag-based gapless).
2026-11-21 · c17 · M6 split: core stacks → engine quantized switch → dice → history → branches → conflicts (engineer), stack UI / scrubber+branch picker / agent rule / Playwright (frontend), check (helper).
2026-11-21 · set_active_alternative on an audio clip is an error pointing at set_active_take (M7); audio-clip stacks = takes · Phase 0 data model has slots only for pattern clips; takes arrive with recording.
2026-11-21 · add_alternative always copies (copy_active / from pattern_id), never shares a pattern between slots; clean_stack/remove_alternative delete the dropped patterns (history keeps them) · avoids aliasing where editing one stack silently changes another.
2026-11-21 · A pending quantized switch is applied immediately on stop/seek · the doc already says the new alternative; quantize only matters while the timeline runs continuously.
2026-11-21 · Dice uses an in-crate splitmix/xorshift PRNG (no rand dependency); omitted seed is derived from the id counter and returned · determinism across platforms, no new dependency.
2026-11-21 · c19 · preview_moment is a view command (no doc write); an edit that changes the doc while previewing CLEARS the preview instead of being refused; transport commands keep it · "read-only view" = the UI shows no edit affordances; refusing agent edits would add a whole command classification for little gain.
2026-11-21 · c19 · restore_moment rewinds only the project state: chat posted after the moment survives (diff(now→moment) minus chat, applied as one commit) · a plain whole-doc revert_to would wipe chat, breaking "undo never removes messages".
2026-11-21 · c19 · moment id = list_history id (a change's start op); fork_at uses that change's LAST op · Loro frontiers name the last op of a version.
2026-11-21 · c19 · switch_branch resets undo/redo (not per-branch undo stacks) · simplest correct rule; switching is not an undoable edit.
2026-11-21 · c19 · while previewing, the UI shows the LIVE project dimmed + a banner and the engine plays the moment (get_context keeps the live project, adds `previewing`) · done-when 5 is "hear the old version"; showing the moment's visuals needs a query, left for later if the critic asks.
2026-11-21 · c19 · merge conflicts are Core runtime state (not synced, cleared on switch/open/new) · conflicts are a post-merge UI prompt, not project data.
2026-11-21 · c19 · SUPERSEDES the 'live project dimmed' line: while previewing, get_context will return the moment's project (card C-138) · milestones.md:107 + architecture §3.2 ask for a read-only VIEW of the moment, and the agent must see what it previews.
2026-11-21 · c20 · BranchPicker = dropdown panel anchored under the top-bar control (closes on Esc/outside click, not draggable) · same pattern as the StackPopover product.md allows; not a floating window (critic M6 agreed).
2026-11-21 · c20 · all read queries (get_context/get_track/get_pattern/get_slot/get_transport loop+metronome) answer from the previewed moment; commands always write the live doc · the story found Steps stuck on "Loading…" for a moment whose pattern was later deleted.
2026-11-21 · c20 · orchestrator fixed explore.spec.ts's read-only assertion itself (1 line): it read the live keeper pattern while previewing, which C-139 correctly makes invisible; now checks the moment's pattern + that previewing survives the click.
2026-11-21 · M7 split into 12 cards (C-142..C-153); spectrogram_png stays in M10 (milestones.md M10 owns it) · M7 done-when needs no PNG.
2026-11-21 · normalize_clips/strip_silence/analyze_audio live in core, which gains a dep on rdaw-analysis (pure, no deps); render_and_analyze lives in headless (needs the engine, which depends on core) · keeps commands in core for parity without a core→engine cycle. Log in architecture Deviations when C-146 lands.
2026-11-21 · clip gain range -60..+24 dB (was clamped ≥ 0) · normalize to -1 dBFS must be able to lower a hot take.
2026-11-21 · take stack rule: a recording whose range overlaps an existing audio clip on the armed track adds a take to that clip (else a new clip) · "recording over the same range stacks takes" (product.md:181); done-when only needs same range → 2 takes.
2026-11-21 · rustfft (MIT/Apache) for onsets/key · AGPL-compatible, no approval needed; add to THIRD_PARTY.md.
2026-11-21 · delete_range is no-ripple: later clips keep their absolute positions · simplest, matches "delete" (not "ripple delete") in most DAWs; ripple can be a later flag.
2026-11-21 · C-150 split in 3 parts (gain/fades → normalize/strip → take picker) · each part only needs commands that already exist; part 3 waits on C-148.
2026-11-21 · render_and_analyze is a core Query intercepted by the headless dispatcher (core returns engine_required) · core has no engine dep; the Query still auto-becomes a tool. moment/branch args deferred to a later card.
2026-11-21 · fake.ts normalize/strip_silence have no samples: deterministic stand-in success · real behaviour is covered by core tests + hero 2 on real headless.
2026-11-21 · take stack refined: a recording stacks a take only on a clip whose START it covers (start_tick ≤ clip.start < rec_end); a mid-clip punch-in lands as a new clip · the take model has no negative src offset, so stacking it would play early.
2026-11-21 · c23: R key = audio record (start/stop_recording) only while ≥1 audio track is armed, else stays the FL piano key; Rec button follows the same rule (else UI-local note-record) · product.md:111 and :216 both claim R; this keeps both without a product change. Headless lands recordings at the ENGINE-stamped first-captured-frame tick, not the core's dispatch-time playhead (stale while playing). · cpal mic input + monitoring split to C-156, latency UI to C-157.
2026-11-21 · c23: latency compensation = the recorder skips the first D=offset frames and the take lands at the engine-stamped tick (equivalent to architecture §144 'record start minus offset', but frame-exact and never a negative tick); set_latency_offset shown in list_audio_devices.latency_offset_ms; offset not persisted across launches yet · exactness + no new query.
2026-11-21 · c24: M1 windows clippy gate runs with CARGO_FEATURE_PURE=1 · blake3 (core, since c15) builds MASM needing ml64.exe, absent in WSL; pure mode is a type check only, real build stays MSVC on Windows
2026-11-21 · c24: live mic (C-156) has no resampling: input device must run at the engine rate, else readable error and record captures silence · smallest working path; upgrade if Rami's Windows mic differs
2026-11-21 · c24: flaky done-when test (C-158) filed high, keeps M7 open · a gate that fails 1/15 runs breaks D2
2026-11-21 · auto_slice transients sets markers = detected onsets only (no forced 0.0 marker) · hero 1 requires every marker within ±5 ms of a real transient; leading audio before the first hit is unused
2026-11-21 · Slicer slices compile through pad_params (frac × len, floored) and slicer_to_kit stores start/end as marker/duration with SLICER_EDGE_MS attack/release · so Convert to kit renders bit-identical (<1e-6) to the slicer
2026-11-21 · Doc-comment 'Example:' must be the LAST line of a command's doc (parity test takes everything after it); extra examples go above as inline text · parity failure on auto_slice
2026-11-21 · C-169 Slicer view lives in the docked detail strip (InstrumentPanel → SlicerView), not a new main view · core's show has no 'slicer' view; keeps Steps visible to play slices; no Rust change
2026-11-21 · M8 stays open on the critic's high fix (no UI path to create a slicer) · parity is a non-negotiable; the Windows check 'drop a breakbeat, auto-slice' needs it
2026-11-21 · M9: meters reach the UI through a new get_meters query (not in architecture §query list) · the mixer needs live peak levels and every UI read must be a query (parity)
2026-11-21 · M9 model: Track.mute/solo stay the source of truth; Strip.mute/solo only matter for returns/master · avoids two fields for one fact
2026-11-21 · set_track_volume/set_track_pan accept track "master" or a return id · one command per param instead of separate master/return commands, fewer tools for the agent
2026-11-21 · C-175 split into model (C-175) + commands (M9-1b); full effect param table moved to C-176 · card was well over 45 min
2026-11-21 · c28: split C-183 (Mixer strips/sends now) from C-188 (insert chains + meters, after C-176/C-178) · strip commands already existed; lets UI run in parallel with core.
2026-11-21 · c28: split C-178 (bus graph, fx slots passthrough) from C-189 (peak meters + get_meters) · C-178 alone is a large engine refactor; keeps cards ≤ 45 min.
2026-11-21 · c28: effect param table (C-176): eq 12 params (hpf/lpf, low/high shelf, 2 peaks with q), compressor threshold/ratio/attack/release/makeup/knee, ranges in crates/core/src/effects.rs; set_effect_param rejects out-of-range (no clamp); materialize clamps.
2026-11-21 · c28: sidechain cycle = compressor on track X with source S means X depends on S; only tracks are sources, so return/master compressors never close a cycle. Merged cycles broken at materialize on the later track (project order).
2026-11-21 · c28: C-178 pan = balance law (center unity), metronome/previews/monitoring bypass the mixer graph (Deviation line in architecture.md).
2026-11-21 · c28: sends are post-fader (inserts → vol/pan → sends) · DAW convention; C-178 brief's test wrongly implied pre-fader, fixed in fix1.
2026-11-21 · c28: Phase 0 limiter is zero-latency (instant-attack peak limiter + hard clamp at ceiling), no look-ahead · a 5 ms look-ahead without engine latency compensation shifted all mixed audio vs the metronome and broke recording alignment; look-ahead + PDC is later work. Logged in architecture Deviations.
2026-11-21 · get_meters = peak-since-last-read polled by the UI (atomics, 256-bus cap, floor -96 dB), not a pushed event stream · simplest lock-free design; architecture.md never specified meters
2026-11-21 · Mixer gets `playing` from App instead of polling get_transport · avoid 10 queries/s while stopped
2026-11-21 · hero2 eval saves the project into its temp dir before import so the media blob path is known, then hashes it before/after · proves the real stored blob is untouched without a core change
2026-11-21 · automation lanes are per track; targets = volume | pan | send{return_id} | instrument_param{param} | effect_param{effect,param} on that track; one lane per target; set_automation_points rejects (never clamps), materialize clamps · product.md §6.7 "per-track lanes"
2026-11-21 · C-181 sidechain key = source track bus post-insert, pre-fader; Mixer.track_order topo-sorts sidechain sources first (cycles → index order, self-keyed) · "sources render first" from the card; consistent key regardless of bus index.
2026-11-21 · C-184 automation lanes drawn as SVG, not canvas · jsdom can hit-test SVG points, so gestures get real vitest coverage.
2026-11-21 · C-182 automation applies only while playing/rendering; gains ramp per-sample between the curve values at each sub-chunk's start and end (exact piecewise-linear tracking, no lag); fx params update per sub-chunk · meets "no zipper" without per-sample coefficient recompute.
2026-11-21 · C-185 found live Mixer meters never polled (effect tracked a per-rAF transport object); fixed in Mixer.tsx with createMemo + regression vitest, inside C-185 · the done-when e2e could not pass otherwise; a real user-visible bug.
2026-11-21 · c31 M10: hand-rolled PNG (stored deflate, crc32, adler32) in crates/analysis, no png/base64 crates · keeps round parallel (no dep installs), image ≤1024×512 so size is fine; upgrade to a compressor later if model upload size matters.
2026-11-21 · c31 M10 fill_from_curve design: role ladder drums→bass→chords→lead→fx→vocal→other (only roles present count); per section n = clamp(round(mean_energy × ladder_len), 1, ladder_len), mean = piecewise-linear curve averaged over the section (hold ends); the n lowest-rank tracks are active · spec lists drums..fx only; vocal/other appended last.
2026-11-21 · c31 M10 fill_from_curve clips: in the new branch, each track's section span is cleared and active tracks get one linked clip of their loop (first clip's slot / audio take) tiled to cover the section; inactive tracks get none; no sections → error "call add_section first", empty curve → "call set_energy_points first"; does NOT switch (UI Fill button dispatches switch_branch after) · matches create_branch semantics, live doc + undo untouched.
2026-11-21 · c31 M10 view_spectrogram: raw audio id → seconds axis; clip/track/mix render → bars axis; image never stored in chat/Loro, non-vision models get a "use analyze_audio" note.
2026-11-21 · c32 · hero 5 fixture holds loops + sections + the drawn energy curve; plan = get_context → fill_from_curve, no switch_branch (refused inside the agent's tx); eval switches in afterTurn · "this energy curve" means the user drew it; switch_branch requires no open tx
2026-11-21 · c32 · split C-202: Fill button moved to C-206 · fill_from_curve was not in gen yet, so the energy lane could run in parallel with C-200
2026-11-21 · c32 · M10 kept open: critic high C-215 (unbounded fill tiling → OOM from one huge section); M10 closes after C-215 + rerun of milestones-check M10 · untrusted-input non-negotiable
2026-11-21 · c32 · M11 expanded into C-207..C-214 before M10 closed (planning only) · M10's last open item is one engineer fix; M11 can start alongside it next cycle
2026-11-21 · c33 · CLAP for M11: Xenova/clap-htsat-unfused int8-quantized ONNX (audio 34 MB + text 127 MB) pinned to rev c28f288, not fp32 (619 MB) · 7 GB RAM box and smaller download; Apache-2.0; quality check is C-209's kick-vs-hat ranking test
2026-11-21 · c33 · M10 closed without a second critic pass · its only high (C-215) is fixed and covered by fill_rejects_huge_section_without_oom; med/low follow-ups C-216..C-218 stay open like M1-M9's
2026-11-21 · c33 · accepted ort load-dynamic deviation (C-207) · static ORT prebuilt needs glibc ≥2.38, WSL has 2.31; follow-up C-220 makes it Linux-only and pins the dylib download so fresh machines/check.sh work
2026-11-21 · c33 · narrow critic re-review of C-215: resolved, no new high (scores c33) → M10 close now matches the rule
2026-11-21 · CLAP audio >10 s uses fixed offset 0 instead of HF rand_trunc · deterministic embeddings for the cache/index
2026-11-21 · C-210 index stores f16 via the half crate (MIT/Apache) · card asks for f16 on disk; hand-rolled f16 rounding is error-prone
2026-11-21 · split C-211: search_samples vibe/both moved to new card C-222 · C-211 alone (download/status/indexing) was already ~45 min
2026-11-21 · C-222: vibe 'kick drum' real-model test asserts kick #1, kick_808 in top 3, both kicks above hats/shaker/crash (not 'top 2 are kicks') · CLAP ranks the tom between the kicks; the done-when says 'kicks above hats/pads', which holds; kind:'kick' filter case checks top 2 = kicks
2026-11-21 · M11 closed with 2 med critic cards open (C-226 download byte cap, C-227 DirectML) · neither makes a done-when item false; DirectML matters for Rami's Windows check, so do C-227 early in M12
- 2026-11-22 · M12: stem-splitter-core NOT reused · it pins ort =2.0.0-rc.11 (we use rc.15; two ort-sys cannot link), pulls reqwest/ndarray/rayon + CUDA/CoreML defaults, keeps the session in global statics, and its gentij/htdemucs-ort model has no license.
- 2026-11-22 · M12 model: smank/htdemucs-onnx `htdemucs.onnx` @ fb1fd25aa6260c253d86bbb4aa26b73aebc79f10, sha256 d2b401f3…80c0, 304321552 B, MIT (Meta demucs weights + Mixxx ONNX-exportable fork). Contract: `mix` [1,2,N] f32 → `sources` [1,4,2,N] (drums,bass,other,vocals), STFT in-graph · simplest Rust side, clear license.
- 2026-11-22 · M12 risk probe (c36): one 343980-sample segment, PyTorch demucs 4.0.1 htdemucs (955717e8) vs this ONNX in onnxruntime 1.26 CPU: corr 1.0 on all 4 stems; drums vs a synthetic source kick 0.9997; 2.4 s per segment, peak RSS 1.1 GB · arch §6 risk retired, no Deviation needed.
- 2026-11-22 · M12: cancel_job is a new command (not in arch §3.4 catalog) · cancelling is a user action, so parity needs a command. Stem results are applied by the host on the next dispatch / job_status poll as one commit (one undo step).
- 2026-11-22 · M12 API contract: split_stems {audio, stems?} → {job_id}; job_status {job_id} → {job_id, kind, state running|done|cancelled|error, progress, error?, result?.tracks[{stem,track_id,audio_id,clip_id}]}; cancel_job {job_id}; stem tracks named "<source name> <stem>", clips at the source clip start · fixed up front so Rust + TS cards run in parallel.
- 2026-11-22 · Settings "Download AI models" now fetches every missing manifest model (clap + htdemucs, +304 MB) in one click · with 2 models the old first-missing-only behavior left stem splitting unusable after one click; the stem error row also offers a htdemucs-only download.
- 2026-11-22 · C-231: Demucs::separate's short tail chunk is now centered with real preceding context like demucs 4.0.1 TensorChunk.padded + center_trim (was zero-padded at the end) · read from apply.py; ONNX vs PyTorch min corr went to 1.00000 on a 12 s clip. Reference made by scripts/demucs-reference.sh into the data dir (no repo binaries); it stubs torchaudio when the installed wheel is ABI-incompatible (unused by apply_model).
- 2026-11-22 · C-239: onset flux_peaks keeps the STRONGER peak inside the 30 ms gap (was first-wins) · Demucs drum stems carry faint pre-echo/bleed 20–30 ms before hits; first-wins put hero4 kick markers 25 ms early (= a late kick on the grid). Fixed in analysis, not by loosening hero4's ±10 ms check.
- 2026-11-22 · C-236: hero4 plan calls auto_slice transients with sensitivity 0.1 · a separated stem keeps faint bass/pad bleed that 0.5 slices as hits; a real agent would lower sensitivity after seeing too many slices. Scripted plans may set `repeat` + `delayMs` (scripted provider only, abort-aware) to poll job_status.
- 2026-11-22 · C-237: stems.spec.ts synthesizes its own song inline · Playwright compiles evals/ as CJS where fixture.ts's import.meta.url won't parse; any song proves the UI story.
