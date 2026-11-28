import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import { invoke } from "@tauri-apps/api/core";
import {
  loadModelChoice,
  MemoryKeyStore,
  pickKeyStore,
  saveModelChoice,
  TauriKeyStore,
} from "./keys";

const invokeMock = vi.mocked(invoke);

beforeEach(() => {
  invokeMock.mockReset();
  localStorage.clear();
});

describe("MemoryKeyStore", () => {
  it("gets, sets and deletes keys in memory", async () => {
    const store = new MemoryKeyStore();
    await expect(store.get("anthropic")).resolves.toBeNull();
    await store.set("anthropic", "sk-test");
    await expect(store.get("anthropic")).resolves.toBe("sk-test");
    await store.delete("anthropic");
    await expect(store.get("anthropic")).resolves.toBeNull();
  });

  it("keeps providers' keys separate", async () => {
    const store = new MemoryKeyStore();
    await store.set("anthropic", "a");
    await store.set("openai", "o");
    await store.delete("anthropic");
    await expect(store.get("anthropic")).resolves.toBeNull();
    await expect(store.get("openai")).resolves.toBe("o");
  });
});

describe("TauriKeyStore", () => {
  it("calls get_api_key with { provider } and returns the value", async () => {
    invokeMock.mockResolvedValueOnce("sk-tauri");
    const store = new TauriKeyStore();
    await expect(store.get("anthropic")).resolves.toBe("sk-tauri");
    expect(invokeMock).toHaveBeenCalledWith("get_api_key", {
      provider: "anthropic",
    });
  });

  it("returns null when the keychain has no entry", async () => {
    invokeMock.mockResolvedValueOnce(null);
    await expect(new TauriKeyStore().get("google")).resolves.toBeNull();
  });

  it("calls set_api_key with { provider, key }", async () => {
    invokeMock.mockResolvedValueOnce(undefined);
    await new TauriKeyStore().set("openai", "sk-x");
    expect(invokeMock).toHaveBeenCalledWith("set_api_key", {
      provider: "openai",
      key: "sk-x",
    });
  });

  it("calls delete_api_key with { provider }", async () => {
    invokeMock.mockResolvedValueOnce(undefined);
    await new TauriKeyStore().delete("google");
    expect(invokeMock).toHaveBeenCalledWith("delete_api_key", {
      provider: "google",
    });
  });
});

describe("pickKeyStore", () => {
  it("picks MemoryKeyStore outside Tauri and TauriKeyStore inside", async () => {
    expect(pickKeyStore()).toBeInstanceOf(MemoryKeyStore);
    // One shared store per app load: Settings saves where the agent panel reads.
    expect(pickKeyStore()).toBe(pickKeyStore());
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    try {
      vi.resetModules();
      const fresh = await import("./keys");
      expect(fresh.pickKeyStore()).toBeInstanceOf(fresh.TauriKeyStore);
    } finally {
      delete (window as unknown as Record<string, unknown>)[
        "__TAURI_INTERNALS__"
      ];
    }
  });
});

describe("model choice persistence", () => {
  it("round-trips through localStorage under rdaw.agent.model", () => {
    expect(loadModelChoice()).toBeNull();
    saveModelChoice({ provider: "anthropic", model: "claude-sonnet-5-5" });
    expect(localStorage.getItem("rdaw.agent.model")).toBe(
      '{"provider":"anthropic","model":"claude-sonnet-5-5"}',
    );
    expect(loadModelChoice()).toEqual({
      provider: "anthropic",
      model: "claude-sonnet-5-5",
    });
  });

  it("keeps an optional baseURL", () => {
    saveModelChoice({
      provider: "openai_compatible",
      model: "llama-3",
      baseURL: "http://localhost:1234/v1",
    });
    expect(loadModelChoice()).toEqual({
      provider: "openai_compatible",
      model: "llama-3",
      baseURL: "http://localhost:1234/v1",
    });
  });

  it("returns null for corrupt or incomplete data", () => {
    localStorage.setItem("rdaw.agent.model", "not json{");
    expect(loadModelChoice()).toBeNull();
    localStorage.setItem("rdaw.agent.model", '{"provider":"anthropic"}');
    expect(loadModelChoice()).toBeNull();
  });
});
