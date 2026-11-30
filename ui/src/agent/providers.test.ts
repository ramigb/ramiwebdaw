import { describe, expect, it } from "vitest";
import { createModel, PROVIDERS, providerById } from "./providers";

const asV4 = (m: unknown): { provider: string; modelId: string } =>
  m as { provider: string; modelId: string };

const asOpenAICompatibleV4 = (
  m: unknown,
): {
  provider: string;
  modelId: string;
  config: {
    url: (args: { modelId: string; path: string }) => string;
  };
} =>
  m as {
    provider: string;
    modelId: string;
    config: {
      url: (args: { modelId: string; path: string }) => string;
    };
  };

describe("PROVIDERS", () => {
  it("lists the six providers with key/baseURL requirements", () => {
    expect(PROVIDERS.map((p) => p.id)).toEqual([
      "anthropic",
      "openai",
      "google",
      "openrouter",
      "openai_compatible",
      "scripted",
    ]);
    expect(providerById("anthropic")).toMatchObject({
      needsKey: true,
      needsBaseUrl: false,
      defaultModel: "claude-sonnet-5-5",
    });
    expect(providerById("anthropic")?.suggestedModels).toEqual([
      "claude-opus-5-5",
      "claude-sonnet-5-5",
      "claude-haiku-5-5",
    ]);
    expect(providerById("openrouter")).toMatchObject({
      label: "OpenRouter",
      needsKey: true,
      needsBaseUrl: false,
      defaultModel: "deepseek/deepseek-v4.1-flash",
    });
    expect(providerById("openrouter")?.suggestedModels).toEqual([
      "deepseek/deepseek-v4.1-flash",
      "openai/gpt-6-luna",
      "anthropic/claude-haiku-5.5",
    ]);
    expect(providerById("openai_compatible")).toMatchObject({
      needsKey: false,
      needsBaseUrl: true,
    });
    expect(providerById("scripted")).toMatchObject({
      needsKey: false,
      needsBaseUrl: false,
    });
    // The scripted picker's suggestions are the registered plan names.
    expect(providerById("scripted")?.suggestedModels).toContain("demo");
  });

  it("flags vision support: anthropic/openai/google true, openrouter/openai-compatible and scripted by model id", () => {
    // The hosted providers' current models are all multimodal.
    expect(providerById("anthropic")?.vision?.("claude-sonnet-5-5")).toBe(true);
    expect(providerById("openai")?.vision?.("gpt-x")).toBe(true);
    expect(providerById("google")?.vision?.("gemini-x")).toBe(true);
    // OpenRouter and local servers cannot be probed: default text-only,
    // obvious vision hints count.
    for (const provider of ["openrouter", "openai_compatible"]) {
      const info = providerById(provider);
      expect(info?.vision?.("llama-3")).toBe(false);
      expect(info?.vision?.("qwen2.5-7b-instruct")).toBe(false);
      expect(info?.vision?.("llava-v1.6-34b")).toBe(true);
      expect(info?.vision?.("qwen2-vl-7b")).toBe(true);
      expect(info?.vision?.("gemma-3-12b-it")).toBe(true);
    }
    // Scripted plans are text-only unless the plan name hints otherwise.
    expect(providerById("scripted")?.vision?.("demo")).toBe(false);
    expect(providerById("scripted")?.vision?.("spectrogram-vision")).toBe(true);
  });

  it("flags audioInput support: google true, anthropic false, others by model hint", () => {
    expect(providerById("google")?.audioInput?.("gemini-2.5-pro")).toBe(true);
    expect(providerById("anthropic")?.audioInput?.("claude-sonnet-5-5")).toBe(false);
    expect(providerById("openai")?.audioInput?.("gpt-4o")).toBe(false);
    expect(providerById("openai")?.audioInput?.("gpt-4o-audio-preview")).toBe(true);
    expect(providerById("openrouter")?.audioInput?.("google/gemini-2.5-pro")).toBe(true);
    expect(providerById("openrouter")?.audioInput?.("anthropic/claude-haiku-5.5")).toBe(false);
    expect(providerById("scripted")?.audioInput?.("demo")).toBe(false);
    expect(providerById("scripted")?.audioInput?.("listen-audio")).toBe(true);
  });
});

describe("createModel", () => {
  it("builds each real provider with a fake key, no network", () => {
    const anthropic = asV4(
      createModel({
        provider: "anthropic",
        model: "claude-sonnet-5-5",
        apiKey: "fake-key",
      }),
    );
    expect(anthropic.provider).toBe("anthropic.messages");
    expect(anthropic.modelId).toBe("claude-sonnet-5-5");

    const openai = asV4(
      createModel({ provider: "openai", model: "gpt-x", apiKey: "fake-key" }),
    );
    expect(openai.provider).toBe("openai.responses");
    expect(openai.modelId).toBe("gpt-x");

    const google = asV4(
      createModel({
        provider: "google",
        model: "gemini-x",
        apiKey: "fake-key",
      }),
    );
    expect(google.provider).toBe("google.generative-ai");
    expect(google.modelId).toBe("gemini-x");

    const openrouter = asOpenAICompatibleV4(
      createModel({
        provider: "openrouter",
        model: "deepseek/deepseek-v4.1-flash",
        apiKey: "fake-key",
      }),
    );
    expect(openrouter.provider).toBe("openrouter.chat");
    expect(openrouter.modelId).toBe("deepseek/deepseek-v4.1-flash");
    expect(
      openrouter.config.url({
        modelId: "deepseek/deepseek-v4.1-flash",
        path: "/chat/completions",
      }),
    ).toBe("https://openrouter.ai/api/v1/chat/completions");

    const openrouterOverride = asOpenAICompatibleV4(
      createModel({
        provider: "openrouter",
        model: "deepseek/deepseek-v4.1-flash",
        apiKey: "fake-key",
        baseURL: "https://proxy.example.test/v1",
      }),
    );
    expect(
      openrouterOverride.config.url({
        modelId: "deepseek/deepseek-v4.1-flash",
        path: "/chat/completions",
      }),
    ).toBe("https://proxy.example.test/v1/chat/completions");

    const local = asV4(
      createModel({
        provider: "openai_compatible",
        model: "llama-3",
        baseURL: "http://localhost:1234/v1",
      }),
    );
    expect(local.provider).toBe("openai-compatible.chat");
    expect(local.modelId).toBe("llama-3");

    const scripted = asV4(createModel({ provider: "scripted", model: "demo" }));
    expect(scripted.provider).toBe("scripted");
    expect(scripted.modelId).toBe("demo");
  });

  it("falls back to the provider's default model", () => {
    const m = asV4(createModel({ provider: "anthropic", apiKey: "fake" }));
    expect(m.modelId).toBe("claude-sonnet-5-5");
  });

  it("names the missing field in its errors", () => {
    expect(() =>
      createModel({ provider: "anthropic", model: "claude-sonnet-5-5" }),
    ).toThrow(/apiKey/);
    expect(() =>
      createModel({ provider: "openrouter", model: "deepseek/deepseek-v4.1-flash" }),
    ).toThrow(/apiKey/);
    expect(() => createModel({ provider: "openai", apiKey: "fake" })).toThrow(
      /"model"/,
    );
    expect(() =>
      createModel({ provider: "openai_compatible", model: "llama-3" }),
    ).toThrow(/baseURL/);
  });

  it("rejects unknown providers and plans with a list of valid ids", () => {
    expect(() =>
      createModel({ provider: "mistral", model: "x", apiKey: "k" }),
    ).toThrow(/anthropic.*openai.*google/s);
    expect(() => createModel({ provider: "scripted", model: "nope" })).toThrow(
      /demo/,
    );
  });
});
