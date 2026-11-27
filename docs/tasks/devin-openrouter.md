# Task: OpenRouter as its own agent provider

- **Agent:** Devin · **Branch:** `devin/openrouter` from `main` · **Folder:** `../ramiwebdaw-devin-openrouter`
- **Status:** review
- **Size:** small (about 20 lines of code plus tests)

## Why
Rami only has an OpenRouter key right now. Today it works only through "OpenAI-compatible" with a hand-typed URL,
which a first-time user would never guess (product.md §4.11).

## What to build
Add an `openrouter` entry to `REAL_PROVIDERS` in `ui/src/agent/realProviders.ts`:
- label `OpenRouter`, `needsKey: true`, `needsBaseUrl: false`.
- In `createRealModel`, build it with `createOpenAICompatible` and base URL `https://openrouter.ai/api/v1`
  (honour a passed `baseURL` if given, like the other providers do).
- `suggestedModels`: 2–3 cheap tool-calling models. Verify every id exists in OpenRouter's public list
  (`GET https://openrouter.ai/api/v1/models`, no key needed). `defaultModel` = the first one.
- `vision`: use `VISION_MODEL_HINT` like `openai_compatible` (keep it simple).

The picker in `ui/src/AgentPanel.tsx` is built from `REAL_PROVIDERS`, so it should appear with a key field and no URL field
without UI changes. Check that, don't assume it.

## Done when
- `ui/src/agent/providers.test.ts` covers: `openrouter` is listed, missing key gives the "Missing apiKey" error,
  `createModel` returns a model with the OpenRouter base URL.
- A Playwright story in `ui/e2e/` (first-time user): open the agent panel, pick OpenRouter, see a key field, no URL field,
  and a suggested model. No real network calls.
- `scripts/check.sh` passes.

## Out of scope
- `evals/run.mjs` and anything in `evals/`. Never run real-LLM evals.
- Rust, Tauri, the key store, or other providers.
- A live model-list fetch in the app. Suggested models are a fixed list for now.
