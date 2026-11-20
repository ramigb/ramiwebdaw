# Evals

Run scripted (no LLM, free): `cd ui && npm run eval -- --eval hero3-part1 --provider scripted --model hero3`
Real evals cost Rami money — the runner refuses unless `RDAW_EVAL_OK=1`.
Example: `RDAW_EVAL_OK=1 ANTHROPIC_API_KEY=… npm run eval -- --eval all --provider anthropic --model claude-sonnet-5-5`
Keys come from env only: `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GOOGLE_GENERATIVE_AI_API_KEY`.
`--trials N` repeats each eval; `--dry-run` prints the plan; `--ws <url>` reuses a running headless.
