# Handoff (end of cycle 33)
M10 CLOSED (milestone event + Telegram sent; narrow critic re-review c33: resolved, no high). check.sh OK on HEAD after all c33 cards: target/check-c33b.log. Current: M11 (local AI runtime + vibe search). M11 done-when items: none filled in milestones-check yet; foundations in.
Done in c33: C-215 fill tile cap (check.sh OK target/check-c33.log, M10 PASS); C-208 models.toml (CLAP int8 ONNX, rev c28f288, 7 files, SHA-256); C-207 crates/ml (manifest, download_model w/ progress/cancel/verify/atomic rename, ort session, MlError, models_dir); C-217 Fill switch-failure msg; C-220 ort load-dynamic Linux-only + pinned ORT 1.32 dylib in fetch-models.sh.
Models + ORT are installed at ~/.local/share/ramiwebdaw/{models,onnxruntime} (fetch-models.sh, idempotent).
Next:
1. C-209 (engineer, cargo): CLAP encoders. Read ~/.local/share/ramiwebdaw/models/clap/preprocessor_config.json for mel params (HTSAT: 48 kHz, 10 s, fusion off for unfused) and tokenizer.json (Roberta BPE; `tokenizers` crate is Apache-2.0, check it builds with onig off / fancy-regex). Inspect onnx input/output names via an ort session first. Test: "kick drum" ranks synth kicks above hats/pads (kit generator in assets/kit/generate can make the samples).
2. Then C-210 index, C-211 core/headless wiring (download_model command, search_samples vibe/both; remember gen-schema + fake drift allowlist), C-212/C-213 UI, C-214 check.
3. In a no-cargo slot: C-216 (med) needs cargo, so pair frontend lows (C-191 flaky rename, C-194 view switcher) with cargo cards instead.
Gotchas:
- Devin sandbox refuses: bash -n, running scripts, env-prefixed cargo, npx vitest/tsc for some sessions. Orchestrator verifies those itself.
- `rm -rf` in a command got denied for the orchestrator; use fresh temp dir names.
- Glibc here is 2.31: anything needing a prebuilt binary may need glibc ≥2.38 (ort static failed). Prefer pure-Rust or dynamic builds.
- Luna helper can't read files: paste exact text + last lines for appends (C-208 needed 1 fix round for this).
- New commands break the fake drift test: allowlist in ui/src/transport/fake.drift.test.ts until the UI card mirrors them.
- Demucs ONNX vs PyTorch ≥0.99 risk (architecture §6) — decide in M12-plan.
