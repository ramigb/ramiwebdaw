# Third-party licenses

RamiWebDAW is licensed AGPL-3.0-only (see `LICENSE`).

This file lists every third-party crate, package, and model the project uses,
with its version, license, and which part of the project uses it. Keep it up to
date when adding dependencies or pinned model downloads.

| Name | Version | License | Used by |
|------|---------|---------|---------|
| loro | 1.18 | MIT | crates/core (project document CRDT) |
| serde | 1.0 | MIT OR Apache-2.0 | crates/core (typed model), crates/ml (models.toml manifest), crates/net (tickets + wire frames) |
| serde_json | 1.0 | MIT OR Apache-2.0 | crates/core (commit message envelopes), crates/headless (schema dump) |
| schemars | 1.2 | MIT OR Apache-2.0 | crates/core, crates/headless (Command/Query → JSON Schema for tools.json) |
| tempfile | 3.27 | MIT OR Apache-2.0 | crates/core (dev-only: save/open tests), crates/headless (dev-only: --project tests), crates/ml (dev-only: download tests) |
| proptest | 1.12 | MIT OR Apache-2.0 | crates/core (dev-only: property tests) |
| tokio | 1.54 | MIT | crates/headless (async runtime for --ws / --mcp-stdio), crates/net (accept loop, handshake timeouts) |
| iroh | 1.5 | MIT OR Apache-2.0 | crates/net (P2P QUIC endpoint, ALPN rdaw/sync/1, invite handshake) |
| postcard | 1.1 | MIT OR Apache-2.0 | crates/net (binary wire encoding for frames and tickets) |
| base64 | 0.22 | MIT OR Apache-2.0 | crates/net (rdaw1 ticket text, base64url) |
| base64 | 0.23 | MIT OR Apache-2.0 | crates/headless (plugin state in the project) |
| vst3-host | 0.11.1 | MIT | crates/headless (VST3 plugin hosting) |
| vst3 | 0.3 | MIT OR Apache-2.0 | via vst3-host (bindings over the MIT VST3 SDK headers) |
| winapi | 0.3 | MIT OR Apache-2.0 | crates/headless (Windows only: plugin thread message loop) |
| getrandom | 0.3 | MIT OR Apache-2.0 | crates/net (32-byte invite secrets) |
| log | 0.4 | MIT OR Apache-2.0 | crates/net (warnings for dropped untrusted sync frames) |
| tokio-tungstenite | 0.30 | MIT | crates/headless (WebSocket server for --ws, dev-only client for tests) |
| futures-util | 0.3 | MIT OR Apache-2.0 | crates/headless (WebSocket stream/sink) |
| rmcp | 3.11 | Apache-2.0 | crates/headless (MCP stdio server for --mcp-stdio) |
| blake3 | 1.8 | CC0-1.0 OR Apache-2.0 | crates/core (content-addressed audio blob names in the media dir), crates/ml (index file names + per-file content hashes) |
| hound | 3.5.1 | Apache-2.0 | assets/kit/generate (writes kit WAVs), crates/engine (dev-only: test WAVs), crates/core (import_audio WAV decode), crates/ml (dev-only: CLAP rank test WAV decode) |
| symphonia | 0.5.5 | MPL-2.0 | crates/core (MP3 decode in media.rs for import_audio / audio_peaks), crates/headless (dev-only: export_mix .mp3 tests decode) |
| mp3lame-encoder / mp3lame-sys (LAME 4.0) | 0.3.0 / 0.2.0 | LGPL-3.0 (crates); LGPL-2.0+ (bundled LAME C, statically linked) | crates/headless (export_mix `.mp3` encoding behind feature `mp3`) |
| rustfft | 6.4 | MIT OR Apache-2.0 | crates/analysis (FFT for onsets/key), crates/ml (CLAP log-mel STFT frontend) |
| rustysynth | 1.3.8, vendored with a small robustness patch | MIT | crates/engine (built-in General MIDI and user SoundFont rendering); local copy in `third_party/rustysynth` with upstream `LICENSE.txt` |
| rtrb | 0.4.1 | MIT OR Apache-2.0 | crates/engine (lock-free SPSC control + retired-project rings) |
| cpal | 0.18.2 | Apache-2.0 | crates/engine (optional `audio-out`: live device output; ASIO not enabled) |
| assert_no_alloc | 1.1.2 | BSD-1-Clause | crates/engine (dev-only: no-alloc test of process()) |
| Faust `vaeffects.lib` `moogLadder` algorithm | 2.20.2 library reference | MIT-style STK-4.3 | crates/engine (DVN-1 Osmium's zero-delay-feedback ladder filter, hand-written Rust implementation of Eric Tarr's published topology) |
| tauri | 2 | MIT OR Apache-2.0 | src-tauri (desktop shell, IPC) |
| tauri-build | 2 | MIT OR Apache-2.0 | src-tauri (build script) |
| tauri-plugin-http | 2.9 | MIT OR Apache-2.0 | src-tauri (CORS-free fetch for agent providers) |
| tauri-plugin-dialog | 2.8 | MIT OR Apache-2.0 | src-tauri (native open-file/folder picker for Import audio and Add folder) |
| keyring | 3.6 | MIT OR Apache-2.0 | src-tauri (provider API keys in the OS keychain) |
| ort | 2.0.0-rc.15 | MIT OR Apache-2.0 | crates/ml (ONNX Runtime sessions for CLAP/Demucs/Basic Pitch) |
| ONNX Runtime | 1.32 | MIT | crates/ml (inference runtime; loaded at runtime via ort `load-dynamic` on Linux from `<data dir>/ramiwebdaw/onnxruntime/` or `ORT_DYLIB_PATH`; statically linked elsewhere). Linux dev builds load it from the pinned PyPI wheel via scripts/fetch-models.sh; Windows/macOS link ort's prebuilt. |
| toml | 0.9 | MIT OR Apache-2.0 | crates/ml (models.toml manifest parsing) |
| sha2 | 0.10 | MIT OR Apache-2.0 | crates/ml (SHA-256 verify of downloaded model files) |
| ureq | 3.5 | MIT OR Apache-2.0 | crates/ml (blocking HTTPS downloads in download_model) |
| half | 2.7 | MIT OR Apache-2.0 | crates/ml (f16 embedding storage in the on-disk index) |

## UI (npm)

| Name | Version | License | Used by |
|------|---------|---------|---------|
| solid-js | 1.9.20 | MIT | ui (UI framework) |
| lucide-solid | 1.77.0 | ISC | ui (icons: transport, view tabs, track headers, Browser) |
| @fontsource-variable/inter | 5.3.0 | OFL-1.1 | ui (Inter variable font, bundled so the app works offline) |
| vite | 8.3.8 | MIT | ui (dev server + build) |
| vite-plugin-solid | 2.11.17 | MIT | ui (Solid transform for Vite) |
| typescript | 7.0.2 | Apache-2.0 | ui (`tsc --noEmit` typecheck) |
| vitest | 5.1.1 | MIT | ui (dev-only: unit tests) |
| @solidjs/testing-library | 0.8.10 | MIT | ui (dev-only: component tests) |
| jsdom | 31.0.1 | MIT | ui (dev-only: DOM for component tests) |
| json-schema-to-typescript | 16.0.0 | MIT | ui (dev-only: generates ui/src/gen/types.ts from schema.json) |
| @tauri-apps/api | 2.12.5 | MIT OR Apache-2.0 | ui (TauriTransport: invoke + listen) |
| @tauri-apps/cli | 2 | MIT OR Apache-2.0 | repo root (dev-only: `npm run tauri dev/build`) |
| @ai-sdk/anthropic | 4.0.106 | Apache-2.0 | ui/src/agent (LLM providers / tool loop) |
| @ai-sdk/google | 4.0.122 | Apache-2.0 | ui/src/agent (LLM providers / tool loop) |
| @ai-sdk/openai | 4.0.121 | Apache-2.0 | ui/src/agent (LLM providers / tool loop) |
| @ai-sdk/openai-compatible | 3.0.93 | Apache-2.0 | ui/src/agent (LLM providers / tool loop) |
| @tauri-apps/plugin-http | 2.9.0 | MIT OR Apache-2.0 | ui (Tauri fetch without CORS) |
| @tauri-apps/plugin-dialog | 2.8.4 | MIT OR Apache-2.0 | ui (native open-file/folder picker) |
| ai | 7.0.177 | Apache-2.0 | ui/src/agent (LLM providers / tool loop) |
| zod | 4.6.7 | MIT | ui/src/agent (LLM providers / tool loop) |
| CLAP HTSAT-unfused (Xenova ONNX export of laion/clap-htsat-unfused) | rev c28f288 | Apache-2.0 | crates/ml (vibe search audio/text embeddings; downloaded on demand by download_model / scripts/fetch-models.sh, not bundled) |
| HT-Demucs v4 (smank/htdemucs-onnx ONNX export of facebookresearch/demucs) | rev fb1fd25 | MIT | crates/ml stem splitting (M12); downloaded on demand by download_model / scripts/fetch-models.sh, not bundled — https://huggingface.co/smank/htdemucs-onnx |
| Basic Pitch nmp.onnx (Spotify basic-pitch, official ICASSP 2022 ONNX export) | tag v0.4.0 | Apache-2.0 | crates/ml hum/note transcription (M13); downloaded on demand by download_model / scripts/fetch-models.sh, not bundled — https://github.com/spotify/basic-pitch |
| rustls | 0.23 | Apache-2.0 OR ISC OR MIT | crates/ml (TLS for ureq model downloads) |
| tokenizers | 0.23 | Apache-2.0 | crates/ml (RoBERTa byte-level BPE for CLAP text embeddings; `default-features=false, features=["fancy-regex"]` avoids the onig/esaxx C/C++ builds) |
| ring | 0.17 | Apache-2.0 AND ISC | crates/ml (crypto backend for rustls) |
| rustls-webpki / untrusted | 0.103 / 0.9 | ISC | crates/ml (certificate verification for rustls) |
| webpki-roots | 1.0 | CDLA-Permissive-2.0 | crates/ml (Mozilla root certificates for model downloads) |
| demucs (facebookresearch/demucs, PyPI) | 4.0.1 | MIT | scripts/demucs-reference.sh (dev-only: generates the PyTorch reference fixture for the crates/ml ONNX-parity test in a python venv; not bundled) |

## Bundled media assets

| Name | Version | License | Used by |
|------|---------|---------|---------|
| JNS-GM 2.0 (`assets/gm/Jnsgm2.sf2`) | 2.0, SHA-256 `dc48cb5c…137d` | Public domain / CC0 1.0 (commercial use and redistribution allowed) | crates/engine (built-in GM melodic instruments and standard percussion); provenance in `assets/gm/README.md` |

## Media downloaded on request (not bundled)

| Name | Version | License | Used by |
|------|---------|---------|---------|
| MuseScore General (`MuseScore_General.sf2`) | 0.2, SHA-256 `ee51d2c4…bbf3` | MIT (FluidR3 by Frank Wen; FluidR3Mono by Michael Cowgill; MuseScore_General by S. Christian Collins; Temple Blocks by Ethan Winer; Drumline Cymbals by Michael Schorsch) | Browser → SoundFonts download; provenance in `assets/soundfonts.md` |
| YDP Grand Piano (`YDP-GrandPiano-20160804.sf2`) | 2016-08-04, SHA-256 `8757076a…ad21` | CC-BY 3.0 (FreePats project, from the Zenph Studios Yamaha Disklavier Pro samples for OLPC) | Browser → SoundFonts download; provenance in `assets/soundfonts.md` |
