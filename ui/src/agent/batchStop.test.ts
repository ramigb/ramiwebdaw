/**
 * Eval-runner batch-safety guards (evals/lib.mjs), tested without any
 * network: `isBatchStopper` flags the auth/usage-limit errors that must
 * halt a paid eval batch (run.mjs exits 3), and `isOpenRouterUrl`
 * confines OPENROUTER_API_KEY to OpenRouter hosts only.
 *
 * Plus the agent's hidden tools: `get_mcp_server`/`set_mcp_server`
 * stay off the model's tool list so the MCP bearer token can never
 * reach an LLM provider — it's a Settings-page switch for the user.
 */
import { describe, expect, it } from "vitest";
import toolsJsonData from "../gen/tools.json" with { type: "json" };
import type { Transport } from "../transport/transport";
import { isBatchStopper, isOpenRouterUrl } from "../../../evals/lib.mjs";
import { buildTools, type ToolsJson } from "./tools";

const realToolsJson = toolsJsonData as ToolsJson;

describe("isBatchStopper", () => {
  it("flags auth failures and usage limits", () => {
    for (const msg of [
      "HTTP 401 Unauthorized",
      "request failed with status code 403",
      "402 Payment Required",
      "Too Many Requests (429)",
      "Unauthorized",
      "invalid API key provided",
      "rate limit exceeded",
      "insufficient credits",
      "insufficient_quota",
      "you exceeded your current quota",
    ]) {
      expect(isBatchStopper(msg), msg).toBe(true);
    }
  });

  it("lets ordinary eval failures through", () => {
    for (const msg of [
      "eval error: transport closed",
      'unknown pattern "zzz". Existing patterns: p1',
      "bpm must be between 40 and 300",
      "rdaw-headless exited (1) before listening",
      "timed out waiting for rdaw-headless to listen",
      "port 4848 is busy",
      "",
    ]) {
      expect(isBatchStopper(msg), msg).toBe(false);
    }
  });
});

describe("isOpenRouterUrl", () => {
  it("accepts only openrouter.ai hosts", () => {
    expect(isOpenRouterUrl("https://openrouter.ai/api/v1")).toBe(true);
    expect(isOpenRouterUrl("https://api.openrouter.ai/v1")).toBe(true);
    for (const url of [
      "http://localhost:1234/v1",
      "http://127.0.0.1:11434/v1",
      "https://openrouter.ai.evil.example/v1",
      "https://notopenrouter.ai/v1",
      "https://api.openai.com/v1",
      "not a url",
      "",
    ]) {
      expect(isOpenRouterUrl(url), url).toBe(false);
    }
  });
});

describe("hidden tools: the MCP server switch", () => {
  const unused: Transport = {
    dispatch: () => Promise.reject(new Error("unused")),
    query: () => Promise.reject(new Error("unused")),
    onChange: () => () => {},
  };

  it("keeps get_mcp_server/set_mcp_server off the model's tool list", () => {
    const names = realToolsJson.tools.map((d) => d.name);
    // The generated catalog really has them, so this test can't go
    // silently stale if the commands are renamed.
    expect(names).toContain("get_mcp_server");
    expect(names).toContain("set_mcp_server");
    const tools = buildTools(realToolsJson, unused);
    expect(tools.get_mcp_server).toBeUndefined();
    expect(tools.set_mcp_server).toBeUndefined();
    // No path to the bearer token survives at all.
    expect(Object.keys(tools).filter((n) => n.includes("mcp"))).toEqual(
      [],
    );
  });
});
