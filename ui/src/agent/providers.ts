/**
 * Provider registry and model factory for the agent.
 *
 * `createModel` turns a `{provider, model, baseURL?}` picker choice (see
 * `ui/src/keys.ts`) plus an API key from the host key store into an AI
 * SDK `LanguageModel` for `runTurn`. In Tauri the host passes
 * plugin-http's `fetch` so requests skip CORS.
 *
 * The "scripted" provider needs no key and no network: its model id is a
 * plan name in `SCRIPTED_PLANS`, replayed by `./scripted`. It lives
 * behind `createModel` for tests and evals only — the app panel imports
 * `./realProviders` instead so `ai/test` never reaches the shipped
 * bundle.
 */
import type { LanguageModel } from "ai";
import {
  AUDIO_INPUT_MODEL_HINT,
  createRealModel,
  REAL_PROVIDERS,
  VISION_MODEL_HINT,
  type CreateModelOptions,
  type ProviderInfo,
} from "./realProviders";
import { SCRIPTED_PLANS, scriptedModel } from "./scripted";

export type { CreateModelOptions, ProviderInfo } from "./realProviders";

export const PROVIDERS: ProviderInfo[] = [
  ...REAL_PROVIDERS,
  {
    id: "scripted",
    label: "Scripted (test plans)",
    needsKey: false,
    needsBaseUrl: false,
    get suggestedModels() {
      return Object.keys(SCRIPTED_PLANS);
    },
    defaultModel: "demo",
    // Scripted plans are text-only unless the plan name says otherwise.
    vision: (model) => VISION_MODEL_HINT.test(model),
    audioInput: (model) => AUDIO_INPUT_MODEL_HINT.test(model),
  },
];

export const providerById = (id: string): ProviderInfo | undefined =>
  PROVIDERS.find((p) => p.id === id);

/**
 * Turn a picker choice into a LanguageModel. Throws an Error naming the
 * exact missing field (`model`, `apiKey`, `baseURL`) or the unknown
 * provider/plan, so callers — including LLM tool callers — can fix the
 * call without guessing.
 */
export function createModel(options: CreateModelOptions): LanguageModel {
  const info = providerById(options.provider);
  if (info === undefined) {
    throw new Error(
      `Unknown provider "${options.provider}". Valid providers: ${PROVIDERS.map(
        (p) => p.id,
      ).join(", ")}.`,
    );
  }
  if (options.provider === "scripted") {
    const modelId = options.model ?? info.defaultModel ?? "";
    if (modelId === "") {
      throw new Error(
        `Missing "model" for provider "scripted": pass a plan name (e.g. ${info.suggestedModels.join(", ")}).`,
      );
    }
    const plan = SCRIPTED_PLANS[modelId];
    if (plan === undefined) {
      throw new Error(
        `Unknown scripted plan "${modelId}". Valid plans: ${Object.keys(
          SCRIPTED_PLANS,
        ).join(", ")}.`,
      );
    }
    return scriptedModel(plan, modelId);
  }
  return createRealModel(options);
}
