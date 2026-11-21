# Handoff (end of cycle 32)
M10: all done-when items pass (bash scripts/milestones-check.sh M10 → target/ms-M10-c32.log "M10 PASS"; check.sh OK target/check-c32d.log on HEAD). NOT closed: the critic found one high (scores line c32).
Done in c32: recovered C-199 (energy curve) + C-201 (spectrogram image parts); C-200 fill_from_curve (core, tests/fill.rs); C-202 energy lane (AutomationLane onCommit); C-206 Fill button + fake mirror; C-203 hero5 plan + evals/hero5 (turns PASS hero5); C-204 ui/e2e/energy.spec.ts; C-205 check_M10; C-219 deviations logged.
Next:
1. C-215 HIGH (engineer, cargo): cap fill tiling before fork (FILL_TILES_MAX), LLM-fixable error + test. Then rerun milestones-check M10 + check.sh yourself → if green: M10 milestone event + Telegram ("M10 done … Windows check ready"), then go on with M11.
2. In parallel with C-215 (no cargo): C-208 helper, pin the CLAP ONNX URLs + SHA-256 in crates/ml/models.toml + scripts/fetch-models.sh (paste exact context into helper briefs; see lessons). Candidate source: Xenova/clap-htsat-unfused on Hugging Face (onnx/ + tokenizer files); check the license, note it in THIRD_PARTY.md.
3. Then C-207 (ml: ort + download_model + bad-hash test), C-209 (CLAP encoders), C-210 (index), C-211 (headless/core wiring), C-212/C-213 UI, C-214 check. M10 meds C-216 (overlap-aware fill) + lows C-217/C-218 at most one per round.
Gotchas:
- New commands break the fake drift test: allowlist in ui/src/transport/fake.drift.test.ts FAKE_UNSUPPORTED until the UI card mirrors them (the second test forces removal).
- Agent turns run inside begin_tx; switch_branch/new_project/merge refuse an open tx. Plans must not switch branches; evals do it in afterTurn.
- Capped get_context hides clips; use {full:true} to read clips/mutes.
- Devin can't run gen-schema/fmt/check.sh; orchestrator runs cargo fmt --all, bash scripts/gen-schema.sh, check.sh (~15 min, background it).
- Playwright specs share one headless: end with end_tx + new_project.
- Critic: "≤ 20 tool calls, then report" works (M10 used 17).
- M11 risk from architecture §6: Demucs ONNX vs PyTorch ≥0.99 correlation spike ("check first in M11"); not yet a card. Decide in M12-plan or add a spike card if RAM allows a torch reference.
- Board shows MILESTONE=M1 because of old M1-M7 med/low follow-ups; the current milestone is M10 → M11.
