# Evals

Run scripted (no LLM, free): `cd ui && npm run eval -- --eval hero3-part1 --provider scripted --model hero3` — hero2 likewise: `cd ui && npm run eval -- --eval hero2 --provider scripted --model hero2` — hero5 likewise: `cd ui && npm run eval -- --eval hero5 --provider scripted --model hero5`
Real evals cost Rami money — the runner refuses unless `RDAW_EVAL_OK=1`.
Example: `RDAW_EVAL_OK=1 ANTHROPIC_API_KEY=… npm run eval -- --eval all --provider anthropic --model claude-sonnet-5-5`
OpenRouter: `RDAW_EVAL_OK=1 OPENROUTER_API_KEY=… npm run eval -- --eval all --provider openai_compatible --base-url https://openrouter.ai/api/v1 --model deepseek/deepseek-chat`
Keys come from env only: `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GOOGLE_GENERATIVE_AI_API_KEY`, `OPENROUTER_API_KEY` — the last is read only when `--base-url` points at `openrouter.ai` (or a subdomain) and is never sent to another host.
`--provider openai_compatible` requires `--base-url <url>`: `http://localhost:1234/v1` for LM Studio/Ollama (no key needed), `https://openrouter.ai/api/v1` for OpenRouter.
`--max-usd <n>` (default 1): with an OpenRouter base URL the runner reads `GET <base-url>/key` before and after each eval, prints `usd_spent` per JSON line (`usd: unknown` when the call fails or its shape is a surprise — the run goes on), and stops once total spend passes the cap.
`--trials N` repeats each eval; `--dry-run` prints the plan; `--ws <url>` reuses a running headless.
Exit codes: `0` all pass, `1` an eval failed, `2` refused before any LLM call (set `RDAW_EVAL_OK=1`), `3` the batch stopped early on an auth/usage-limit error (HTTP 401/402/403/429, "insufficient credits", "rate limit", "quota") or the `--max-usd` cap.
`turns.mjs` proves against real `rdaw-headless` that a turn (5 tool calls, or stopped mid-turn) lands as exactly one undo step, and that the scripted hero2 + hero3-part1/part2 evals pass.
Run it: `cd ui && node ../evals/turns.mjs` — no LLM, free; also runs inside `scripts/check.sh`.
