# Evals

Run scripted (no LLM, free): `cd ui && npm run eval -- --eval hero3-part1 --provider scripted --model hero3` — hero2 likewise: `cd ui && npm run eval -- --eval hero2 --provider scripted --model hero2` — hero5 likewise: `cd ui && npm run eval -- --eval hero5 --provider scripted --model hero5`
Real evals cost Rami money — the runner refuses unless `RDAW_EVAL_OK=1`.
Example: `RDAW_EVAL_OK=1 ANTHROPIC_API_KEY=… npm run eval -- --eval all --provider anthropic --model claude-sonnet-5-5`
OpenRouter: `RDAW_EVAL_OK=1 OPENROUTER_API_KEY=… npm run eval -- --eval all --provider openai_compatible --base-url https://openrouter.ai/api/v1 --model deepseek/deepseek-v4.1-flash`
Keys come from env only: `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GOOGLE_GENERATIVE_AI_API_KEY`, `OPENROUTER_API_KEY` — the last is read only when `--base-url` is `https://openrouter.ai` (or a subdomain) and is never sent to another host or over plain http.
`--provider openai_compatible` requires `--base-url <url>`: `http://localhost:1234/v1` for LM Studio/Ollama (no key needed), `https://openrouter.ai/api/v1` for OpenRouter.
`--max-usd <n>` (default 1): only OpenRouter has a dollar cap — the runner reads `GET <base-url>/key` before the first model call and after each trial, prints `usd_spent` per JSON line, and stops once the run's total passes the cap. It fails closed: a read that fails or surprises (`usd: unknown`) stops the run too, before the first call and after any trial — a paid batch never continues with unknown cost. The cap is checked between trials, so one trial can overshoot — and OpenRouter's usage figure can lag behind real spend, so also set a credit limit on the key itself. Passing `--max-usd` to a provider it can't track (anything but https `openrouter.ai` with a key) refuses with exit 2; an untracked paid provider just prints `no dollar cap for this provider` once.
`--trials N` repeats each eval; `--dry-run` prints the plan; `--ws <url>` reuses a running headless.
Exit codes: `0` all pass, `1` an eval failed, `2` refused before any LLM call (set `RDAW_EVAL_OK=1`, or `--max-usd` on an untracked provider), `3` the batch stopped early on an auth/usage-limit/billing error (ANY 4xx status carried on the error, or message phrasing like "insufficient credits", "api key", "billing", "usage limit", "quota"), the `--max-usd` cap, or an unreadable spend check.
`turns.mjs` proves against real `rdaw-headless` that a turn (5 tool calls, or stopped mid-turn) lands as exactly one undo step, and that the scripted hero2 + hero3-part1/part2 evals pass.
Run it: `cd ui && node ../evals/turns.mjs` — no LLM, free; also runs inside `scripts/check.sh`.

## Blind Hearing Eval (`hearing-abx.mjs`)
Compares **text ears** (anonymized `hear` JSON reports only) vs. **raw ears** (loudness-matched stereo WAVs only) on Astra's blind late-snare 2AFC stimulus pairs (`docs/ideas/machine-hearing.md` §4c):
1. Generate stimuli + `hear` reports (offline, free):
   `cargo run -p rdaw-headless --example gen_abx_timing -- site/listening-test/stimuli`
2. Verify the harness offline with the scripted baseline (no LLM, free):
   `node evals/hearing-abx.mjs --mode text-ears --provider scripted --condition all --trials 10`
3. Real-LLM runs (refused unless `RDAW_EVAL_OK=1`; use `--dry-run` first to inspect call count):
   - Text ears: `RDAW_EVAL_OK=1 ANTHROPIC_API_KEY=… node evals/hearing-abx.mjs --mode text-ears --provider anthropic --model claude-sonnet-5-5 --condition groove_90 --trials 10`
   - Raw ears: `RDAW_EVAL_OK=1 GOOGLE_GENERATIVE_AI_API_KEY=… node evals/hearing-abx.mjs --mode raw-ears --provider google --model gemini-2.5-pro --condition groove_90 --trials 10`
