# Evals

Run scripted (no LLM, free): `cd ui && npm run eval -- --eval hero3-part1 --provider scripted --model hero3` — hero2 likewise: `cd ui && npm run eval -- --eval hero2 --provider scripted --model hero2` — hero5 likewise: `cd ui && npm run eval -- --eval hero5 --provider scripted --model hero5`
Real evals cost Rami money — the runner refuses unless `RDAW_EVAL_OK=1`.
Example: `RDAW_EVAL_OK=1 ANTHROPIC_API_KEY=… npm run eval -- --eval all --provider anthropic --model claude-sonnet-5-5`
OpenRouter: `RDAW_EVAL_OK=1 OPENROUTER_API_KEY=… npm run eval -- --eval all --provider openai_compatible --base-url https://openrouter.ai/api/v1 --model deepseek/deepseek-chat`
Keys come from env only: `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GOOGLE_GENERATIVE_AI_API_KEY`, `OPENROUTER_API_KEY` — the last is read only when `--base-url` is `https://openrouter.ai` (or a subdomain) and is never sent to another host or over plain http.
`--provider openai_compatible` requires `--base-url <url>`: `http://localhost:1234/v1` for LM Studio/Ollama (no key needed), `https://openrouter.ai/api/v1` for OpenRouter.
`--max-usd <n>` (default 1): only OpenRouter has a dollar cap — the runner reads `GET <base-url>/key` before the first model call and after each trial, prints `usd_spent` per JSON line, and stops once the run's total passes the cap. It fails closed: a read that fails or surprises (`usd: unknown`) stops the run too, before the first call and after any trial — a paid batch never continues with unknown cost. The cap is checked between trials, so one trial can overshoot.
`--trials N` repeats each eval; `--dry-run` prints the plan; `--ws <url>` reuses a running headless.
Exit codes: `0` all pass, `1` an eval failed, `2` refused before any LLM call (set `RDAW_EVAL_OK=1`), `3` the batch stopped early on an auth/usage-limit error (HTTP status 401/402/403/429 carried on the error, or message phrasing like "insufficient credits", "x-api-key", "usage limit", "rate limit", "quota"), the `--max-usd` cap, or an unreadable spend check.
`turns.mjs` proves against real `rdaw-headless` that a turn (5 tool calls, or stopped mid-turn) lands as exactly one undo step, and that the scripted hero2 + hero3-part1/part2 evals pass.
Run it: `cd ui && node ../evals/turns.mjs` — no LLM, free; also runs inside `scripts/check.sh`.
