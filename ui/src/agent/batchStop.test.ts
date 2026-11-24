/**
 * Eval-runner batch-safety guards (evals/lib.mjs), tested without any
 * network: `isBatchStopper`/`isBatchStopStatus` flag the auth and
 * usage-limit errors that must halt a paid eval batch (run.mjs exits
 * 3), `spendDecision` gates the --max-usd cap and fails closed when a
 * spend read is missing, and `isOpenRouterUrl` confines
 * OPENROUTER_API_KEY to https OpenRouter URLs only.
 *
 * Plus the agent's hidden tools: `get_mcp_server`/`set_mcp_server`
 * stay off the model's tool list so the MCP bearer token can never
 * reach an LLM provider — it's a Settings-page switch for the user.
 */
import { describe, expect, it } from "vitest";
import toolsJsonData from "../gen/tools.json" with { type: "json" };
import type { Transport } from "../transport/transport";
import {
  isBatchStopStatus,
  isBatchStopper,
  isOpenRouterUrl,
  spendDecision,
} from "../../../evals/lib.mjs";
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
      "missing required header: x-api-key",
      "rate limit exceeded",
      "insufficient credits",
      "insufficient_quota",
      "your credit balance is too low",
      "you exceeded your current quota",
      "usage limit reached — try again tomorrow",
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

describe("isBatchStopStatus", () => {
  it("stops only on 401/402/403/429", () => {
    for (const code of [401, 402, 403, 429]) {
      expect(isBatchStopStatus(code)).toBe(true);
    }
    for (const code of [400, 404, 408, 500, 502, null, undefined]) {
      expect(isBatchStopStatus(code)).toBe(false);
    }
  });
});

describe("isOpenRouterUrl", () => {
  it("accepts only https openrouter.ai URLs", () => {
    expect(isOpenRouterUrl("https://openrouter.ai/api/v1")).toBe(true);
    expect(isOpenRouterUrl("https://api.openrouter.ai/v1")).toBe(true);
    for (const url of [
      "http://openrouter.ai/api/v1",
      "http://api.openrouter.ai/v1",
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

describe("spendDecision (--max-usd, fail closed)", () => {
  it("stops when the baseline read failed (null before the first call)", () => {
    expect(spendDecision(null, 0.4, 1)).toBe("stop");
  });

  it("stops when the after-trial read failed", () => {
    expect(spendDecision(0.1, null, 1)).toBe("stop");
  });

  it("stops when the run's spend passes the cap", () => {
    expect(spendDecision(0.1, 1.2, 1)).toBe("stop"); // $1.10 > $1
    expect(spendDecision(5, 7, 1)).toBe("stop"); // key was already spent
  });

  it("goes on while the run's spend is under the cap", () => {
    expect(spendDecision(0.1, 0.6, 1)).toBe("go"); // $0.50 < $1
    expect(spendDecision(0.1, 1.1, 1)).toBe("go"); // exactly at the cap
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
