# RamiWebDAW: Product Spec (Phase 0)

> Working name. A real name is picked before the public release.
> Source of truth for *what* we build. `architecture.md` says *how*, `milestones.md` says *in what order*.
> The original brain-dump is `idea.md`. If this file and `idea.md` disagree, this file wins.

## 1. One-line pitch

An open source DAW for hip hop and electronic music where you **explore instead of edit**: every idea can have alternatives you flip through while the beat plays, the whole session is a timeline you can scrub back through, and a built-in AI agent can do **everything** you can do. You can still do everything without it.

## 2. Why this wins

Competitors in 2026 all add AI *on top of* a DAW built for humans:
- **FL Studio 2026 (Gopher):** an agent that can do *some* actions.
- **Jamu:** sits next to Ableton.
- **Veena CoProducer:** browser DAW, generation-first, $10/mo.
- **Claude connectors / AbletonMCP:** remote control of Ableton, macOS-centric.

Their agents hit walls: features they can't reach, state they can't see.
Our edge is structural: **the agent's tool list *is* the app's command list.** There is no feature the agent can't use, because a feature only exists as a command. That is the product.

Second edge: **Explore, don't edit (the north star).** Classic DAWs are built on one timeline, destructive decisions, and linear undo. Making music is really trying things. So here:
- Any pattern or clip holds a **stack of alternatives**. Flip through them while the beat plays, and the switch lands on the next bar.
- The **Dice** button makes a new musical variation instantly, offline, and free.
- The whole project can **branch** ("try a trap version") and merge back.
- **Time travel:** scrub through the whole session history and hear any past moment.
This rests on a CRDT document (Loro), which also makes the next edge almost free:

Third edge: **multiplayer with agents.** Send an invite link and a friend joins peer-to-peer (no server, no account). Everyone brings their own agent.

Fourth edge: **open source (AGPL-3.0) + bring-your-own-model + local AI.** No subscription. It works with Claude, OpenAI, Gemini, OpenRouter, or local models. The heavy AI (vibe search, stem splitting, hum-to-notes) runs on your machine.

## 3. Who it's for

Someone who **wants to make music**. Not "a pro", not "a total beginner". The only thing we assume is that they know how to use an LLM chat.

Consequences:
- Plain-language labels. Every control has a tooltip saying what it does in one sentence.
- Good defaults everywhere. A new project already has a drum track with the starter kit loaded, 90 BPM, and an empty 1-bar pattern open in the step sequencer.
- First beat in under 60 seconds, without touching the agent.

## 4. Core principles (build sessions must not break these)

1. **Parity.** Every user action is a `Command` in the Rust core. Every command is automatically an agent tool. If the agent can't do it, the user can't do it, and the other way round.
   - Documented exceptions (agent cannot): reading or changing API keys/secrets, and quitting the app.
2. **The agent is optional.** The chat panel is collapsed by default and opens with `Ctrl+K` or a button. Nothing in the UI depends on it. The app is 100% usable with no API key.
3. **The agent's ears are analysis tools.** The LLM can't hear. Rust analysis turns audio into facts it can read (silences, onsets, loudness, pitch, key, BPM, spectrum bands). It can also render its own work offline and analyze the result.
4. **Live edits, one undo.** Agent edits apply live and you watch them happen. One agent turn = one undo step. After each turn the agent writes a short summary of what it changed.
5. **Non-destructive audio.** Source audio files are never modified. Cut, trim, fade, normalize, and gain are all clip settings.
6. **Calm, compact UI.** Dark obsidian look: cyan main accent, violet for AI, amber/emerald/crimson for status; subtle glows and gradients only where they show state (Rami, 2026-11-26). Compact, consistent spacing on a 4 px grid: a creative tool, not a web page (FL Studio-ish density). Icons where they help, with the name in the tooltip. Docked panels only: **no floating windows**, except a VST plugin's own window (Rami, 2026-11-25). No hidden right-click-only features (a right-click menu can only be a shortcut for a visible control).
7. **Track = instrument + mixer strip.** No separate channel-to-mixer-insert wiring (Rami's FL pain point).
8. **Simple piano roll.** Draw, select, move, resize, delete, velocity. No tool bloat in Phase 0.
9. **Explore, don't edit.** Nothing is ever really lost: alternatives stack, history scrubs, branches fork. Prefer "add an alternative" over "overwrite" wherever it's natural (the agent's rewrites of an existing pattern go into the stack as a new alternative by default).
10. **Local first.** Your project, your history, your taste profile, and the AI models live on your machine. The network is only used for the LLM provider you choose and for peers you invite.
11. **Usable by a first-time user.** Every feature can be reached from the default project by clicking visible controls. The UI always shows the next step (e.g. the Instrument panel says what to do with the selected instrument). Tool-shaped errors (JSON, command names, ids) never appear in the UI: the UI avoids sending a call the core would reject and explains in plain words instead. Added 2026-11-22 after Rami's first hands-on test.

## 5. Decisions log

| Topic | Decision |
|---|---|
| Distribution | Open source, **AGPL-3.0** |
| Platform | **Windows first.** Mac after Phase 0. |
| Shell | Tauri 2 |
| Audio engine | **Native Rust** (cpal, WASAPI + ASIO). The webview never processes audio. |
| UI | **SolidJS + TypeScript**, canvas for grids |
| Song model | **Hybrid:** each track = one instrument. Clips on a track are reusable patterns (linked by default, "make unique" to fork). |
| Step seq vs piano roll | **Same notes, two views** of one pattern |
| Mixer | Track strips + send/return buses + master |
| Automation | **In Phase 0:** lanes for any parameter, linear breakpoints |
| LLM | **Any provider** (Anthropic, OpenAI, Google, OpenRouter, OpenAI-compatible local such as Ollama/LM Studio). Claude is the recommended default. |
| Agent edits | Live, one undo step per turn |
| Agent hearing | Analysis tools only (no audio-input models in Phase 0) |
| MCP | **Phase 0.** Same tools exposed over MCP (stdio headless + local HTTP in the app). |
| Input | Audio recording, PC keyboard as piano, drag-and-drop files. **No MIDI keyboard in Phase 0.** |
| Instruments | Sampler (kit + melodic), Slicer, Synth, 808 (a dedicated synth preset with glide), DVN-1 Osmium (advanced virtual-analog synth), built-in General MIDI (all 128 melodic programs + standard percussion) |
| Effects | EQ, Reverb, Delay, Compressor (with sidechain), Limiter |
| Export | WAV + MP3 mixdown. No stems or MIDI export in Phase 0. |
| Starter kit | **Synthesized in code** with our own engine (license-clean). Replaced by a better CC0 kit later. |
| Tempo / meter | One fixed tempo per project, 4/4 only, in Phase 0 |
| Note numbering | Tools use MIDI numbers. UI shows names with **C4 = 60**. |
| Build mode | Autonomous overnight runs in WSL + Rami's manual Windows check per milestone |
| Look | Dark obsidian, calm, **compact** (FL Studio-ish density): Inter font, Lucide icons, 4 px grid (2026-11-22); cyan + violet-for-AI accents (2026-11-26) |
| Selection | Click a track header to select the track. The Instrument panel, Steps and Piano follow the selected track (2026-11-22) |
| Transport | **Stop returns to where Play began.** Click the Playlist ruler to move the playhead; drag it to set the loop (2026-11-22) |
| **North star** | **Explore, don't edit.** Ambition: **all in**, so every item below is in Phase 0. |
| Project data | **Loro CRDT document.** Undo, branches, time travel, and multiplayer merging all come from it. |
| Variations | **Both levels:** stacks of alternatives on any pattern/clip + whole-project branches |
| Making variations | **Dice** (algorithmic, offline, free) + the agent adding **one alternative per request** (no parallel fan-out). Manual "duplicate as alternative" exists for parity. |
| Home view | **Timeline + stacks:** the arrangement timeline, with stack badges on clips and a history scrubber along the bottom |
| Multiplayer | **P2P invite link** over iroh 1.0. No server, no accounts. Audio syncs automatically. |
| Agents in multiplayer | **Everyone brings their own agent.** Edits are labeled per person/agent. Undo only undoes your own (and your agent's) edits. |
| Taste memory | Learns your style. **Shareable profile file**, and you can load a friend's. |
| Agent vision | Spectrogram images for models that can see images. Text analysis for the rest. |
| Local AI | ONNX models run on your machine: CLAP (vibe search, beatbox hit labels), HT-Demucs (stems), Basic Pitch (hum to notes). Downloaded on first use. |
| Arranging aid | Song **sections** + a drawn **energy curve**. Arrange to it by hand, with an algorithmic button, or with the agent. |

## 6. Phase 0 scope (exact)

### 6.1 Composition
**Pattern editor:** one panel with a toggle `Steps | Piano`. Both edit the same notes.

**Step sequencer**
- Rows = the instrument's pads (Sampler kit or Slicer: one row per pad/slice). Melodic instruments (Synth, 808, melodic Sampler) get one row that plays the pattern's root note.
- Grid = 16th notes. The pattern length is set in steps (default 16).
- Click toggles a step. **Per-step velocity and pitch** (pitch = semitone offset) are edited in a small per-step popover/strip.
- **Polymeter:** each row can have its own step count (e.g. 12 over a 16-step pattern). Editing step *s* on a row of length *L* writes or removes the note at every position ≡ *s* (mod *L*) across the pattern.
- **Swing:** one knob per pattern (0–100%). It delays every 2nd 16th note at playback. It is not baked into the notes.

**Piano roll**
- Draw (click), select (click/drag box), move, resize, delete, duplicate (`Ctrl+D`), snap to grid (1/4…1/32, triplets, off).
- **Velocity lane:** a thin strip of bars under the grid. Drag to edit.
- **Ghost notes:** other tracks' notes in the same time range, faded and not editable.
- **Scale highlight:** rows inside the project key/scale are tinted. Key is a project setting (root + major/minor/dorian/phrygian/mixolydian/harmonic minor/pentatonics/blues/chromatic).
- **PC keyboard as piano:** two QWERTY rows play notes (FL layout: `Z S X D C V G B H N J M` = one octave, `Q 2 W 3 E R 5 T 6 Y 7 U` = the next). In record mode, these notes write into the pattern at the playhead, quantized to grid.

### 6.2 Arrangement (Playlist)
- Tracks stacked vertically. Each track has a name, color, mute, solo, record-arm (audio tracks), and an instrument (instrument tracks).
- Track kinds: **Instrument** (has pattern clips) and **Audio** (has audio clips).
- **Pattern clips** reference a pattern. Editing a pattern updates every clip that uses it. "Make unique" forks it. If a clip is longer than its pattern, the pattern loops (this is "loop track").
- **Audio clips** reference an audio file in the project.
- Move, resize (trim), split, duplicate, delete, mute clips. Snap to bar/beat/step/off.
- Transport loop region (drag on the ruler) + metronome. **Click the ruler to move the playhead**; a playhead line spans the timeline. **Stop returns the playhead to where Play began**, so play → stop → play repeats the same passage.
- **Click a track header to select the track:** the header is highlighted and the Instrument panel, Steps and Piano show that track.
- Add/remove/reorder/rename/recolor tracks.
- **Sections:** named ranges on the ruler (Intro, Verse, Hook, Bridge, Outro, or custom). Click a section to loop it.
- This is the **home view**. Clips with alternatives show a stack badge (`3`). The history scrubber sits along the bottom (§6.13).

### 6.3 Audio editing (all non-destructive, on clips)
- Split at playhead or click, trim edges, fade in/out (with a curve shape), clip gain, **normalize** (sets clip gain so the peak hits a target, default -1 dBFS), mute clip, delete range.
- **Strip silence:** threshold, minimum silence length, padding, fade length. It splits the clip and removes the silent parts. This is a real user button, so the agent's "cut the empty spaces" uses the same feature.

### 6.4 Recording
- Arm audio tracks, then press record. Records the input from the selected device onto armed tracks as new WAV files in the project folder.
- Optional input monitoring per track.
- **Latency compensation:** a manual offset in Settings + a one-click **loopback calibration** (plays a click, records it, measures the delay). Needed so recordings line up on real hardware.

### 6.5 Instruments

**General MIDI:** the browser includes the standard GM vocabulary — `gm_000`…`gm_127` for all 128 melodic programs (0-based MIDI numbering) plus `gm_percussion_standard` for the standard key map. A project stores only that portable musical identity, never the current sound backend; the first bundled backend uses the public-domain/CC0 JNS-GM 2.0 SoundFont so the instruments work offline and can be commercially redistributed. Better synths, VSTs or sample libraries can replace individual identities later without rewriting notes.

**SoundFonts:** any `.sf2` file can play on an instrument track (`set_soundfont`): click it in Your folders, then pick one of its sounds (bank/preset) in the instrument panel. Unlike GM, this is a specific sound: the font is copied into the project by content hash like imported audio, so the song plays the same on other machines and syncs to peers. Settings → Free Sounds recommends free fonts with their license, credit and source page, and says how to add one (the Browser's folder section points there): MuseScore General (full GM set, MIT) and YDP Grand Piano (CC-BY 3.0). The app never downloads or bundles them (Rami, 2026-11-30: links can move), so nothing breaks if a source page changes. Sources: `assets/soundfonts.md`.

- **Sampler**
  - *Kit mode:* pads mapped to keys. Each pad has a sample, gain, pan, pitch, start/end, ADSR (envelope), choke group, and one-shot vs gated.
  - *Melodic mode:* one sample pitched across the keyboard, with a root key.
- **Slicer:** an audio file + slice markers. Slice *i* plays at key `root + i`. It has a waveform view with markers you can add, move, or delete, plus **auto-slice** (by transients with a sensitivity setting, or by an even grid). "Convert to kit" turns slices into Sampler pads.
- **Synth:** 2 oscillators (sine, saw, square, triangle) + noise, detune, low-pass/high-pass/band-pass filter with resonance, amp ADSR, filter ADSR, pitch envelope, drive, poly (16 voices) or mono with legato and glide.
- **808:** a curated Synth preset (sine, pitch envelope, drive, mono, glide), shown in the browser as its own instrument. Glide happens when notes overlap (legato). There are no special "slide notes" in Phase 0.
- **DVN-1 Osmium:** a virtual-analog synth engine inspired by classic Moog signal flow rather than a clone: two PolyBLEP oscillators with octave/detune/pulse width/sync, a sub oscillator and noise, a nonlinear mixer into a resonant four-pole ladder, amp/filter envelopes, two key-synced LFOs, a three-slot modulation matrix, poly/mono legato glide, deterministic analog drift and stereo voice spread. Ships as DVN-1 Osmium, Osmium Bass and Osmium Pad presets.
- Each instrument ships with 3–8 presets.

### 6.6 Mixer
- One strip per track + send/return buses + master. A strip has volume, pan, mute, solo, an insert FX chain (max 8), sends (one level per return), and a peak meter.
- A new project has 2 returns: "Reverb" and "Delay", already loaded.
- **Effects:** EQ (4 bands: low shelf, 2 peaks, high shelf, plus HPF/LPF), Reverb (algorithmic: size, decay, damping, pre-delay, mix), Delay (tempo-synced or ms, feedback, ping-pong, filter, mix), Compressor (threshold, ratio, attack, release, makeup, knee, **sidechain source = any track**), Limiter (ceiling, release).
- The master strip has a Limiter by default (ceiling -0.3 dBFS).

### 6.7 Automation
- Per-track lanes. A lane can target any automatable parameter: track volume/pan/send, instrument parameter, or effect parameter.
- Breakpoints with linear segments. Draw, move, delete points.

### 6.8 Browser and files
- Left panel: **Instruments** (types + presets), **Starter kit**, **Your folders** (user-added sample folders, indexed by filename and basic descriptors).
- Click a sample to preview it. Drag it onto a pad, a track, or the empty playlist (creates a track).
- **Click an instrument** to add a track that is ready to play: the instrument, a one-bar pattern and its clip at bar 1 (one undo step); the new track is selected. The Slicer loads the latest imported audio, or explains in plain words how to import one.
- **Right-click** an instrument or sample for actions that fit the selected track (add as a new track, replace the selected track's instrument, add as a pad, load into the selected sampler, new Slicer from a file…). Items that don't fit stay visible, disabled, with the reason. Every item is a shortcut for a visible control (folder samples have a `+` button that adds them to the Playlist).
- Drag-and-drop WAV/MP3/FLAC/OGG from the OS. Files are **copied into the project folder**.
- Project = a folder `Name.rdaw/` with `project.loro` (the document + full history + chat) and `audio/` (files named by content hash).
- **Vibe search:** type "dusty vinyl snare" or "dark pad with movement". It ranks samples across the starter kit and your folders with a local CLAP model. Filename search still works and is instant.

### 6.9 Export and settings
- Export mixdown to **WAV** (16/24-bit, 44.1/48 kHz) or **MP3** (128–320 kbps), for the whole song or the loop region.
- Settings: audio driver (WASAPI/ASIO), output device, input device, sample rate, buffer size, latency offset + calibration, sample folders, LLM providers (API keys stored in the OS keychain), MCP server on/off.

### 6.10 Agent
- Right-side chat panel, collapsible. Pick a provider and model in the panel header.
- The agent sees: a compact project summary, the **current selection**, the open view, playhead, and loop region. So "make *this* louder" works.
- Streaming replies. Tool calls show as compact one-line chips ("Added 12 notes to *Drums 1*"). Stop button.
- One turn = one undo transaction. Stopping keeps what was already applied, still as one undo step.
- When asked to rewrite something that exists ("another bassline", "make the hats busier"), the agent adds a **new alternative to the stack** and makes it active. It doesn't overwrite. The user can flip back.
- **Agent vision:** with an image-capable model, the agent can request a labeled spectrogram (bars on the x axis, frequency on the y axis) of any clip, track, or render, and *look* at the audio.
- Chat history is stored in the project (shared in multiplayer).

### 6.12 Variations (stacks)
- Any **pattern clip slot** and any **audio clip** can hold a stack of alternatives. One is active. Linked pattern clips share one stack.
- Flip with `[` / `]` or by clicking the stack badge (a small popover shows the alternatives as mini previews). **While playing, a flip lands on the next bar** (or next beat, as a setting), so it's always in time.
- **Dice** (`Shift+D`): adds a new alternative made by seeded musical algorithms, offline and instant. Same seed = same result. A strength slider (subtle → wild). Named **moves** you can hear (Rami, 2026-11-28): drums get Fill, Busier, Sparser, Groove, Half-time, Remix; pitched tracks get Answer, Busier, Sparser, Groove, Octave, Rhythm, Arp, Remix. The Dice button (and `Shift+D`) rolls a surprise move. The Dice bar sits in the stack popover and the Steps and Piano toolbars, with ‹ › to flip between rolls; each roll is named after its move ("Beat · Fill").
  - *Drums:* ghost notes, hat pattern swaps, open-hat accents, kick displacement, end-of-pattern fill, velocity humanize.
  - *Melodic:* rhythmic displacement, octave jumps, neighbor/passing tones in scale, inversions, note-length changes.
  - All results stay in the project key.
- **Duplicate as alternative** (`Ctrl+Shift+D`): copy the active one into the stack, to edit by hand.
- **Keep:** mark one as the keeper. "Clean up stack" removes the rest (it's still in history).
- Recording over the same range stacks takes on the audio clip (a natural take stack).

### 6.13 Time travel and branches
- **History scrubber** along the bottom of the home view: the whole session as a strip. Auto-labeled moments ("Added bassline", "Agent: dusty boom-bap", "Sam joined"). Drag to preview any past moment, read-only, **and press play to hear it**.
- From a past moment: **Restore** (brings that state back as a new change, so nothing is lost) or **Branch from here**.
- **Branches:** "New branch" (e.g. "trap version"), switch branches, **merge** a branch into another (patterns, clips, and settings combine; real conflicts are shown with a pick-one choice).
- Undo/redo still works as usual inside the current branch.

### 6.14 Sections + energy curve
- An **energy lane** under the ruler: draw a curve 0–1 over the song.
- **Fill from curve** button (algorithmic): with sections + curve + each track's role (drums/bass/chords/lead/fx/vocal, guessed and editable), it activates more tracks where energy is high and fewer where it's low. The result goes in a new branch.
- The agent reads the same curve and can do it more musically (fills, drops, risers) with normal commands.

### 6.15 Hum and beatbox
- A **Hum** button on any melodic track: record from the mic → Basic Pitch (local model) → notes, quantized to grid and snapped to the project key (optional). The result goes in as a new alternative.
- A **Beatbox** button on a kit track: record → onsets → each hit labeled kick/snare/hat (CLAP zero-shot + spectral fallback) → mapped to the kit's pads. The result is a new alternative.

### 6.16 Stem splitting
- Right-click → "Split stems" (also a visible button on audio clips): a local HT-Demucs splits into drums/bass/vocals/other as new audio tracks, linked to the source. Runs in the background with progress. Uses the GPU (DirectML) when available.
- Typical next step: send the drums stem to the Slicer.

### 6.17 Taste memory
- The app learns a **taste profile** from what you *keep*: alternatives you keep vs. discard, swing, tempo, velocity ranges, sounds you favor (stored as sound descriptors/embeddings, **never file paths**), and mix habits (relative levels, typical FX).
- Plus short **taste notes** written by you or the agent ("likes hats at ~60% velocity, hates bright reverbs"), editable in Settings → Taste.
- The agent and Dice both use the active profile as a default.
- **Share:** export/import a `.taste` file. Pick which profile is active ("with Rami's taste").

### 6.18 Multiplayer
- **Invite:** "Share" → copies an invite link/ticket. A friend opens it → joins directly peer-to-peer (iroh). The project + history + missing audio files sync automatically.
- Live: see each other's cursors/selection and edits (colored by person). Each person has their own transport (you can play while they edit). "Follow" a person's view is optional.
- **Each person brings their own agent and key.** Every edit is labeled "Sam" or "Sam's agent". Undo only touches your own and your agent's edits.
- An invite = full edit rights in Phase 0. The host can **revoke** (new invite secret).
- Works while the host is online. Every peer keeps a full copy, so anyone can continue offline and merge later.

### 6.11 Keyboard shortcuts (FL-flavored)
`Space` play/stop · `Ctrl+Z / Ctrl+Y` undo/redo · `F5` playlist · `F6` pattern editor (steps) · `F7` pattern editor (piano) · `F9` mixer · `Ctrl+K` agent · `Ctrl+S` save · `Ctrl+D` duplicate · `Del` delete · `R` record · `[` `]` flip alternatives · `Shift+D` dice · `Ctrl+Shift+D` duplicate as alternative · `H` toggle history scrubber

## 7. Hero prompts (must work at release; they are the acceptance tests)

1. **Sample → instrument.** "Chop this loop into a playable kit."
   The agent analyzes onsets, places slice markers on the Slicer, and maps slices to keys/pads. *Pass:* markers within ±5 ms of real transients on the fixture, every slice playable from the step sequencer.
2. **Clean up recording.** "Cut the silence and normalize my vocal take."
   Uses strip silence, then normalize. *Pass:* silent sections removed, clip peaks at -1 dBFS ±0.1, fades ≥ 5 ms on every cut, nothing audible lost.
3. **Co-write a beat.** "Give me a dusty boom-bap drum pattern at 90 BPM with swing." Then "add a bassline that follows these chords."
   *Pass:* tempo 90, swing > 0, kick/snare/hat rows used, snare on beats 2 and 4. The bass is on a Synth/808 track, all notes in the project key, and roots match the given chords on the downbeats. "Another bassline" adds a 2nd alternative to the stack. It doesn't overwrite.
4. **Flip a song.** "Take the drums from this song and make me a kit."
   Stem split → drums stem → Slicer auto-slice → playable from steps. *Pass (fixture = a synthetic mix of a known drum loop + bass + pad):* drums stem correlates with the source drum loop (≥ 0.8), and slices sit within ±10 ms of the known hits.
5. **Shape the song.** "Arrange my loops into a full song following this energy curve."
   *Pass:* happens in a new branch. Every section exists. High-energy sections have more active tracks than low ones. Intro and outro are thinner than the hook.
6. **Hum it.** "Turn my humming into a synth lead."
   *Pass (fixture = synthesized sung-like vowel tones at known pitches):* ≥ 90% of notes have the right pitch and onset within one grid step, and land in the project key as a new alternative on a Synth track.

## 8. Not in Phase 0

CLAP plugins · AI mastering (Phase 1) · stems and MIDI export · tempo changes and other time signatures · time-stretching audio · slide notes · piano roll quick tools (chord stamp, strum, arp, humanize) · hi-hat rolls/ratchets · audio-input LLMs · audio generation · light theme · Mac/Linux builds · accounts · a sync server (P2P only) · voice commands / jam mode by voice · parallel agent variations · "evolve from favorites" · per-person permissions in multiplayer.

## 9. Later phases (from idea.md)
- **Phase 1:** VST3 hosting (first version built 2026-11-25, see architecture.md Deviations) + CLAP hosting (VST3 SDK is MIT since v3.8, Oct 2025; Rust hosting: `clack-host` for CLAP, VST3 via the SDK over FFI), AI mastering, MIDI keyboard, Mac build.
- **Someday:** audio generation (cloud or local), audio-to-audio.

## Agent Studio (alternate workspace)

An optional conversation-first workspace for the same editable project. The
classic DAW stays the default and remains one click away. Agent Studio puts the
shared chat, live project playback and real history previews first; it uses the
existing Project menu for new/open/save. Listening to a past moment is
read-only until the user restores it. Model replies can optionally present
interactive musical suggestions; the user chooses whether to send a suggestion.
No separate audio generation service or duplicate project format.
