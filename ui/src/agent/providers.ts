/**
 * Provider registry and model factory for the agent.
 *
 * The picker stores a `{provider, model, baseURL?}` choice (see
 * `ui/src/keys.ts`); `createModel` turns it plus an API key from the host
 * key store into an AI SDK `LanguageModel` for `runTurn`. In Tauri the
 * host passes plugin-http's `fetch` so requests skip CORS.
 *
 * The "scripted" provider needs no key and no network: its model id is a
 * plan name in `SCRIPTED_PLANS`, replayed by `./scripted`.
 */
import { createAnthropic } from "@ai-sdk/anthropic";
import { createGoogleGenerativeAI } from "@ai-sdk/google";
import { createOpenAI } from "@ai-sdk/openai";
import { createOpenAICompatible } from "@ai-sdk/openai-compatible";
import type { LanguageModel } from "ai";
import { SCRIPTED_PLANS, scriptedModel } from "./scripted";

export interface ProviderInfo {
  id: string;
  label: string;
  /** An API key from the key store is required. */
  needsKey: boolean;
  /** A base URL (local server, proxy) is required. */
  needsBaseUrl: boolean;
  /** Suggested model ids for the picker; empty means free-text only. */
  suggestedModels: string[];
  /** Model id used when the caller does not pick one. */
  defaultModel?: string;
}

export const PROVIDERS: ProviderInfo[] = [
  {
    id: "anthropic",
    label: "Anthropic",
    needsKey: true,
    needsBaseUrl: false,
    suggestedModels: [
      "claude-opus-5-5",
      "claude-sonnet-5-5",
      "claude-haiku-5-5",
    ],
    defaultModel: "claude-sonnet-5-5",
  },
  {
    id: "openai",
    label: "OpenAI",
    needsKey: true,
    needsBaseUrl: false,
    suggestedModels: [],
  },
  {
    id: "google",
    label: "Google",
    needsKey: true,
    needsBaseUrl: false,
    suggestedModels: [],
  },
  {
    id: "openai_compatible",
    label: "OpenAI-compatible (LM Studio, Ollama, …)",
    needsKey: false,
    needsBaseUrl: true,
    suggestedModels: [],
  },
  {
    id: "scripted",
    label: "Scripted (test plans)",
    needsKey: false,
    needsBaseUrl: false,
    get suggestedModels() {
      return Object.keys(SCRIPTED_PLANS);
    },
    defaultModel: "demo",
  },
];

export const providerById = (id: string): ProviderInfo | undefined =>
  PROVIDERS.find((p) => p.id === id);

export interface CreateModelOptions {
  provider: string;
  /** Model id; falls back to the provider's `defaultModel`. */
  model?: string;
  apiKey?: string;
  baseURL?: string;
  /** Host-injected fetch (Tauri plugin-http); defaults to global fetch. */
  fetch?: typeof fetch;
}

/**
 * Turn a picker choice into a LanguageModel. Throws an Error naming the
 * exact missing field (`model`, `apiKey`, `baseURL`) or the unknown
 * provider/plan, so callers — including LLM tool callers — can fix the
 * call without guessing.
 */
export function createModel(options: CreateModelOptions): LanguageModel {
  const { provider, model, apiKey, baseURL, fetch } = options;
  const info = providerById(provider);
  if (info === undefined) {
    throw new Error(
      `Unknown provider "${provider}". Valid providers: ${PROVIDERS.map(
        (p) => p.id,
      ).join(", ")}.`,
    );
  }
  const modelId = model ?? info.defaultModel;
  if (modelId == null || modelId === "") {
    throw new Error(
      `Missing "model" for provider "${provider}": pass a model id${
        info.suggestedModels.length > 0
          ? ` (e.g. ${info.suggestedModels.join(", ")})`
          : ""
      }.`,
    );
  }
  if (info.needsKey && (apiKey == null || apiKey === "")) {
    throw new Error(
      `Missing "apiKey" for provider "${provider}": set a key in the agent settings.`,
    );
  }
  if (info.needsBaseUrl && (baseURL == null || baseURL === "")) {
    throw new Error(
      `Missing "baseURL" for provider "${provider}": pass the server's OpenAI-compatible URL (e.g. http://localhost:1234/v1).`,
    );
  }

  switch (provider) {
    case "anthropic":
      return createAnthropic({ apiKey, baseURL, fetch })(modelId);
    case "openai":
      return createOpenAI({ apiKey, baseURL, fetch })(modelId);
    case "google":
      return createGoogleGenerativeAI({ apiKey, baseURL, fetch })(modelId);
    case "openai_compatible":
      return createOpenAICompatible({
        name: "openai-compatible",
        baseURL: baseURL ?? "",
        apiKey,
        fetch,
      })(modelId);
    case "scripted": {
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
    default:
      throw new Error(`Provider "${provider}" has no factory.`);
  }
}
