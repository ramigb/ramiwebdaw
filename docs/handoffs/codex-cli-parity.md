# CLI instruction and context parity

## What changed

The Agent Panel used the same DAW instructions for Claude Code and Codex, but
Claude appended them to its system prompt while Codex received them as user
text. Both CLI adapters also skipped the context and taste injection used by
the API turn loop, despite its instructions expecting those blocks.

- Both CLIs now read the shared DAW instruction file. Claude still appends it
  using `--append-system-prompt-file`; Codex uses its documented
  `model_instructions_file` configuration, replacing its coding-specific base
  instructions. Stdin is reserved for the user request and its context.
- API and CLI turns use one helper to fetch the current project snapshot
  and active taste name/notes, with best-effort fallbacks.
- Both CLI adapters receive the fresh blocks before their chat history.
  A Stop during context loading does not launch the CLI.
- Tests check instruction-file contents, the Codex argument (including a
  path with spaces), exact stdin separation, both CLI payloads, query
  failure, and stopping before launch.

## Verification

- UI typecheck and 51 focused Vitest tests (CLI, API turn loop, DOM-free
  boundary, Agent Panel) passed.
- `scripts/check.sh --fast` passed (exit 0), including all Rust test
  binaries, schema freshness, TypeScript, 862 Vitest tests, and scripted
  agent-vs-headless checks:
  ```
  check.sh: OK (fast mode; Playwright skipped, not a commit gate)
  ```
  The first build needed the local XCB linker name; the retry pointed
  `LIBRARY_PATH` at a local symlink to the installed libxcb.so.1.
  No source changes were needed. Optional ONNX/ML-model-dependent
  cases were skipped by the existing harness (no models downloaded).

## Not checked

- No paid or subscription-backed real-LLM evals were run. This corrects
  the inputs, not proof of improved beat quality.
- Windows/macOS desktop execution and musical audition are pending. The
  installed Linux Codex CLI recognized the instruction-file setting, but
  its offline prompt inspection could not complete in this container
  (sandbox helper failed to create a netlink socket). Replacing the default
  Codex base prompt is deliberate; check real tool use and instructions
  adherence after the change.
- The model/default reasoning effort, CLI-native tool availability, MCP
  allowlists, auth and transaction ownership are unchanged.

## Added in review (Claude)

- Effort picker for CLI agents (Agent panel → Effort): Default sends
  nothing; low/medium/high/xhigh/max go to Claude as `--effort` and to
  Codex as `-c model_reasoning_effort=`. Without it, Opus/Haiku ran at
  medium and Sonnet at high, so model comparisons were not fair.

Suggested follow-up: run identical fresh-project prompts on both CLIs,
record the exact models/settings, and score tempo, key, track roles,
rhythm/notes, clip coverage, requested length and audibility from
`get_context`, `get_pattern` and `render_and_analyze`, before judging taste.
Use multiple trials and compare tool errors/retries as well as final state.
