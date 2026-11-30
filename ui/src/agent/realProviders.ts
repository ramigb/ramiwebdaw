/**
 * The production provider catalog and model factory — the half of
 * `./providers` that never touches a test double.
 *
 * This file exists so the agent panel can build real models without
 * importing `./providers`, which statically pulls `./scripted` and thus
 * `ai/test` into the app bundle. `providers.ts` composes these exports
 * with the scripted provider for tests and evals; everything here runs
 * under Node as well (no DOM).
 */
import { createAnthropic } from "@ai-sdk/anthropic";
import { createGoogleGenerativeAI } from "@ai-sdk/google";
import { createOpenAI } from "@ai-sdk/openai";
import { createOpenAICompatible } from "@ai-sdk/openai-compatible";
import type { LanguageModel } from "ai";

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
  /** The model box takes any id (OpenRouter has hundreds); suggestions become a dropdown hint. */
  freeModel?: boolean;
  /**
   * Whether the given model id can see images — `view_spectrogram` sends
   * its PNG as image content when this returns true, otherwise the model
   * gets a note pointing at `analyze_audio`. The hosted providers'
   * current models are all multimodal (`() => true`); servers we cannot
   * probe (openai-compatible, scripted plans) use {@link VISION_MODEL_HINT},
   * where a false negative just means the agent reads the audio instead
   * of looking at a picture.
   */
  vision?: (model: string) => boolean;
  /**
   * Whether the given model id accepts raw audio input (`audio/wav`) —
   * `listen` sends its WAV as audio file content when this returns true,
   * otherwise the model gets a note pointing at `hear` (calibrated JND
   * audit that works for every model).
   */
  audioInput?: (model: string) => boolean;
}

/**
 * Cheap image-capability heuristic for providers we cannot probe for
 * model metadata (openai-compatible servers like LM Studio/Ollama, and
 * scripted test plans). Matches ids such as `…-vision`, `llava-…`,
 * `qwen2-vl`, `InternVL-…`, `gemma-3-…`. Deliberately simple.
 */
export const VISION_MODEL_HINT = /vision|vl|llava|gemma-3|qwen.*vl/i;

/**
 * Cheap raw-audio-input heuristic for providers we cannot probe.
 * Matches ids such as `…-audio`, `gemini-2…`, `gemini-3…`, `gemini-4…`,
 * `gpt-4o-audio`, `qwen2-audio`.
 */
export const AUDIO_INPUT_MODEL_HINT = /audio|gemini-[2-9]/i;

/** Providers that call real APIs — the full list minus "scripted". */
export const REAL_PROVIDERS: ProviderInfo[] = [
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
    vision: () => true, // Current Claude models are all multimodal.
    audioInput: () => false, // Claude does not accept raw audio input; use `hear`.
  },
  {
    id: "openai",
    label: "OpenAI",
    needsKey: true,
    needsBaseUrl: false,
    suggestedModels: [],
    vision: () => true, // Current GPT models are multimodal.
    audioInput: (model) => /audio/i.test(model),
  },
  {
    id: "google",
    label: "Google",
    needsKey: true,
    needsBaseUrl: false,
    suggestedModels: [],
    vision: () => true, // Current Gemini models are multimodal.
    audioInput: () => true, // Gemini models natively accept inline audio/wav.
  },
  {
    id: "openrouter",
    label: "OpenRouter",
    needsKey: true,
    needsBaseUrl: false,
    suggestedModels: [
      "deepseek/deepseek-v4.1-flash",
      "openai/gpt-6-luna",
      "anthropic/claude-haiku-5.5",
    ],
    defaultModel: "deepseek/deepseek-v4.1-flash",
    freeModel: true,
    vision: (model) => VISION_MODEL_HINT.test(model),
    audioInput: (model) => AUDIO_INPUT_MODEL_HINT.test(model),
  },
  {
    id: "openai_compatible",
    label: "OpenAI-compatible (LM Studio, Ollama, …)",
    needsKey: false,
    needsBaseUrl: true,
    suggestedModels: [],
    // A local server cannot be probed for model capabilities — trust an
    // obvious vision hint in the model id, assume text-only otherwise.
    vision: (model) => VISION_MODEL_HINT.test(model),
    audioInput: (model) => AUDIO_INPUT_MODEL_HINT.test(model),
  },
];

export const realProviderById = (id: string): ProviderInfo | undefined =>
  REAL_PROVIDERS.find((p) => p.id === id);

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
 * `createModel` for the real providers only. Throws an Error naming the
 * exact missing field (`model`, `apiKey`, `baseURL`) or the unknown
 * provider, so callers — including LLM tool callers — can fix the call
 * without guessing. For the "scripted" provider, `./providers` handles
 * the plan lookup itself.
 */
export function createRealModel(options: CreateModelOptions): LanguageModel {
  const { provider, model, apiKey, baseURL, fetch } = options;
  const info = realProviderById(provider);
  if (info === undefined) {
    throw new Error(
      `Unknown provider "${provider}". Valid providers: ${REAL_PROVIDERS.map(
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
      `Missing "apiKey" for provider "${provider}": add a key in Settings → AI Provider Keys.`,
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
    case "openrouter":
      return createOpenAICompatible({
        name: "openrouter",
        baseURL: baseURL ?? "https://openrouter.ai/api/v1",
        apiKey,
        fetch,
      })(modelId);
    case "openai_compatible":
      return createOpenAICompatible({
        name: "openai-compatible",
        baseURL: baseURL ?? "",
        apiKey,
        fetch,
      })(modelId);
    default:
      throw new Error(`Provider "${provider}" has no factory.`);
  }
}
