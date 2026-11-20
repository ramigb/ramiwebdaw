import { describe, expect, it } from "vitest";
import type { ToolSet } from "ai";
import toolsJsonData from "../gen/tools.json" with { type: "json" };
import type {
  Command,
  DispatchOptions,
  DispatchResult,
  Query,
  Transport,
} from "../transport/transport";
import { TransportError } from "../transport/transport";
import {
  buildTools,
  isToolError,
  type ToolHooks,
  type ToolsJson,
} from "./tools";

const realToolsJson = toolsJsonData as ToolsJson;

const fixture: ToolsJson = {
  version: 1,
  tools: [
    {
      name: "set_tempo",
      kind: "command",
      description: "Set tempo.",
      input_schema: { type: "object", properties: { bpm: { type: "number" } } },
    },
    {
      name: "get_pattern",
      kind: "query",
      description: "Read a pattern.",
      input_schema: {
        type: "object",
        properties: { pattern: { type: "string" } },
      },
    },
    {
      name: "begin_tx",
      kind: "command",
      description: "Open a transaction.",
      input_schema: { type: "object" },
    },
  ],
};

class StubTransport implements Transport {
  dispatched: Array<{ cmd: WireCmd; origin?: string }> = [];
  queries: Array<{ query: string; args: unknown }> = [];
  reply: DispatchResult = {
    ok: true,
    value: { track_id: "t9" },
    changed: true,
  };
  queryReply: unknown = { pattern: { id: "p1" } };
  queryError?: unknown;

  dispatch(cmd: Command, opts?: DispatchOptions): Promise<DispatchResult> {
    this.dispatched.push({
      cmd: cmd as unknown as WireCmd,
      origin: opts?.origin,
    });
    return Promise.resolve(this.reply);
  }
  query(q: Query): Promise<unknown> {
    const w = q as unknown as { query: string; args: unknown };
    this.queries.push({ query: w.query, args: w.args });
    return this.queryError !== undefined
      ? Promise.reject(this.queryError)
      : Promise.resolve(this.queryReply);
  }
  onChange(): () => void {
    return () => {};
  }
}

type WireCmd = { cmd: string; args: Record<string, unknown> };

type AnyTool = {
  execute?: (input: unknown, opts: unknown) => Promise<unknown> | unknown;
};

const callTool = (tools: ToolSet, name: string, input: unknown) => {
  const t = tools[name] as unknown as AnyTool | undefined;
  if (!t?.execute) throw new Error(`no execute on ${name}`);
  return Promise.resolve(
    t.execute(input, { toolCallId: "tc1", messages: [], context: undefined }),
  );
};

describe("buildTools", () => {
  it("builds every non-hidden tool from the real tools.json", () => {
    const t = new StubTransport();
    const tools = buildTools(realToolsJson, t);
    const names = Object.keys(tools);
    // Every listed tool except the loop-owned ones is exposed.
    const expected = realToolsJson.tools
      .map((d) => d.name)
      .filter(
        (n) =>
          ![
            "begin_tx",
            "end_tx",
            "undo",
            "redo",
            "new_project",
            "open_project",
            "add_chat_message",
          ].includes(n),
      );
    expect(names.sort()).toEqual(expected.sort());
    for (const hidden of [
      "begin_tx",
      "end_tx",
      "undo",
      "redo",
      "new_project",
      "open_project",
    ]) {
      expect(tools[hidden]).toBeUndefined();
    }
  });

  it("dispatches command tools with origin agent and returns the value", async () => {
    const t = new StubTransport();
    const tools = buildTools(fixture, t);
    const result = await callTool(tools, "set_tempo", { bpm: 130 });
    expect(t.dispatched).toEqual([
      { cmd: { cmd: "set_tempo", args: { bpm: 130 } }, origin: "agent" },
    ]);
    expect(result).toEqual({ track_id: "t9" });
  });

  it("sends query tools through transport.query", async () => {
    const t = new StubTransport();
    const tools = buildTools(fixture, t);
    const result = await callTool(tools, "get_pattern", { pattern: "p1" });
    expect(t.queries).toEqual([
      { query: "get_pattern", args: { pattern: "p1" } },
    ]);
    expect(result).toEqual({ pattern: { id: "p1" } });
  });

  it("returns a rejected command to the model as {error:{code,message}}", async () => {
    const t = new StubTransport();
    t.reply = {
      ok: false,
      error: {
        code: "invalid_args",
        message: "bpm must be between 40 and 300",
      },
    };
    const tools = buildTools(fixture, t);
    const result = await callTool(tools, "set_tempo", { bpm: 999 });
    expect(result).toEqual({
      error: {
        code: "invalid_args",
        message: "bpm must be between 40 and 300",
      },
    });
    expect(isToolError(result)).toBe(true);
  });

  it("returns a thrown query error as {error:{code,message}}", async () => {
    const t = new StubTransport();
    t.queryError = new TransportError(
      "not_found",
      'unknown pattern "zzz". Existing patterns: p1 ("Beat")',
    );
    const tools = buildTools(fixture, t);
    const result = await callTool(tools, "get_pattern", { pattern: "zzz" });
    expect(isToolError(result)).toBe(true);
    expect((result as { error: { code: string } }).error.code).toBe(
      "not_found",
    );
  });

  it("refuses calls when the hook returns a message", async () => {
    const t = new StubTransport();
    const hooks: ToolHooks = { refuse: () => "cap reached, stop now" };
    const tools = buildTools(fixture, t, hooks);
    const result = await callTool(tools, "set_tempo", { bpm: 90 });
    expect(result).toEqual({
      error: { code: "tool_limit", message: "cap reached, stop now" },
    });
    expect(t.dispatched).toHaveLength(0);
  });

  it("tracks in-flight executions and reports call/result hooks", async () => {
    const t = new StubTransport();
    const tracked: Promise<unknown>[] = [];
    const calls: string[] = [];
    const results: boolean[] = [];
    const tools = buildTools(fixture, t, {
      track: (p) => tracked.push(p),
      onCall: (c) => calls.push(c.chip),
      onResult: (r) => results.push(r.ok),
    });
    await callTool(tools, "set_tempo", { bpm: 90 });
    expect(calls).toEqual(["Set tempo to 90 BPM"]);
    expect(results).toEqual([true]);
    expect(tracked).toHaveLength(1);
    await expect(tracked[0]).resolves.toEqual({ track_id: "t9" });
  });
});
