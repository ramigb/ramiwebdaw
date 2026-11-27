# Handoff: OpenRouter as its own agent provider (`devin/openrouter`)

## What changed and why

OpenRouter is now a first-class agent provider in `ui/src/agent/realProviders.ts`. A first-time user can pick **OpenRouter** in the agent panel, paste their key, and use the fixed default base URL without guessing the OpenAI-compatible endpoint.

The provider:

- uses `createOpenAICompatible` with `https://openrouter.ai/api/v1`;
- still honours a passed `baseURL` override;
- requires a key but no visible URL field;
- uses the existing conservative `VISION_MODEL_HINT` heuristic;
- suggests `openai/gpt-4o-mini` (default), `deepseek/deepseek-chat-v3.1`, and `google/gemini-2.5-flash`.

I verified those three ids against `GET https://openrouter.ai/api/v1/models` without a key: the endpoint returned 200 OK, every id existed, and every model listed `tools` in `supported_parameters`.

`ui/src/agent/providers.test.ts` now covers the provider list entry, key/base-URL requirements, vision heuristic, missing-key error, default OpenRouter base URL, and a `baseURL` override.

`ui/e2e/openrouter.spec.ts` adds the first-time-user story: dismiss the first-run hint, open the agent panel with the visible Agent button, pick OpenRouter, see the key field and suggested model, see no URL field, and make no OpenRouter network request. I reviewed `ui/test-results/screens/M14.5/openrouter-provider.png`; the panel shows OpenRouter, `openai/gpt-4o-mini`, the API-key field, and no base-URL field.

## How it was tested

Full commit gate run in `/home/ramigb/code/ramiwebdaw-devin-openrouter`:

- Final result: `check.sh: OK`
- vitest: **64 files / 768 tests passed**
- scripted agent-vs-headless turns: all 13 passed
- Playwright: **38/38 passed** in three shards (16/16, 10/10, 12/12), including the new OpenRouter story
- fmt, clippy, Rust tests, schema freshness, UI typecheck: passed

Focused checks before the full gate:

- `npm test -- providers.test.ts --maxWorkers=2`: 6/6 passed
- `npm run typecheck`: passed
- `npm run e2e -- openrouter.spec.ts` with the already-built headless binary: 1/1 passed

## What was not done / known risks

- No real-LLM evals were run, and nothing under `evals/` was changed, per the brief. The eval runner's existing OpenRouter key/spend path still expects the older `openai_compatible` + explicit base-url route.
- No live OpenRouter model call was made; the Playwright story asserts that picking the provider makes no network request.
- No Windows or Tauri validation; WSL cannot build `src-tauri`, so Rami still needs the normal Windows check.
- The suggested model list is fixed by design. If OpenRouter retires one of the ids, the picker will need a small update.
