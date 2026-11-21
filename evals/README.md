# Evals

Run scripted (no LLM, free): `cd ui && npm run eval -- --eval hero3-part1 --provider scripted --model hero3` — hero2 likewise: `cd ui && npm run eval -- --eval hero2 --provider scripted --model hero2` — hero5 likewise: `cd ui && npm run eval -- --eval hero5 --provider scripted --model hero5`
Real evals cost Rami money — the runner refuses unless `RDAW_EVAL_OK=1`.
Example: `RDAW_EVAL_OK=1 ANTHROPIC_API_KEY=… npm run eval -- --eval all --provider anthropic --model claude-sonnet-5-5`
Keys come from env only: `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GOOGLE_GENERATIVE_AI_API_KEY`.
`--trials N` repeats each eval; `--dry-run` prints the plan; `--ws <url>` reuses a running headless.
`turns.mjs` proves against real `rdaw-headless` that a turn (5 tool calls, or stopped mid-turn) lands as exactly one undo step, and that the scripted hero2 + hero3-part1/part2 evals pass.
Run it: `cd ui && node ../evals/turns.mjs` — no LLM, free; also runs inside `scripts/check.sh`.
