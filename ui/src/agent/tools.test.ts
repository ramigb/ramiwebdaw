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
import { chipText } from "./chips";
import {
  buildTools,
  isToolError,
  modelToolDefs,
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

/** Pretend PNG bytes — the tests never decode it. */
const PNG_B64 = "U0VDUkVULVBORy1CWVRFUw==";

/** The `view_spectrogram` query result shape from gen/tools.json. */
const spectrogramReply = {
  mime: "image/png",
  png_base64: PNG_B64,
  width: 1024,
  height: 512,
  x_axis: "bars",
  source: "mix",
  y_ticks_hz: [50, 100, 200, 500, 1000, 2000, 5000, 10000],
  caption: "Mix spectrogram, bars 1–2",
};

/** Run a tool's `toModelOutput` on a finished execute() result. */
const modelOutput = (tools: ToolSet, name: string, output: unknown) => {
  const t = tools[name] as unknown as {
    toModelOutput?: (a: {
      toolCallId: string;
      input: unknown;
      output: unknown;
    }) => Promise<unknown> | unknown;
  };
  if (!t?.toModelOutput) throw new Error(`no toModelOutput on ${name}`);
  return Promise.resolve(
    t.toModelOutput({ toolCallId: "tc1", input: {}, output }),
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
            "clear_chat",
            // Settings-page switch: the MCP bearer token must never
            // reach an LLM provider.
            "get_mcp_server",
            "set_mcp_server",
            // The user decides whether a peer's plugin runs.
            "allow_plugin",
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
      "add_chat_message",
      "clear_chat",
      "get_mcp_server",
      "set_mcp_server",
      "allow_plugin",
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

describe("view_spectrogram", () => {
  it("sends an image part to a vision model", async () => {
    const t = new StubTransport();
    t.queryReply = spectrogramReply;
    const tools = buildTools(realToolsJson, t, { vision: true });
    const result = await callTool(tools, "view_spectrogram", {
      source: "mix",
    });
    expect(t.queries).toEqual([
      { query: "view_spectrogram", args: { source: "mix" } },
    ]);
    const out = (await modelOutput(tools, "view_spectrogram", result)) as {
      type: string;
      value: Array<Record<string, unknown>>;
    };
    expect(out.type).toBe("content");
    const text = out.value.find((p) => p.type === "text") as
      { text: string } | undefined;
    const file = out.value.find((p) => p.type === "file");
    // The metadata text part carries the JSON minus the base64.
    expect(text?.text).toContain('"caption"');
    expect(text?.text).toContain('"width":1024');
    expect(text?.text).not.toContain(PNG_B64);
    expect(text?.text).not.toContain("png_base64");
    // The PNG rides as image content with its media type.
    expect(file).toMatchObject({
      mediaType: "image/png",
      data: { type: "data", data: PNG_B64 },
    });
    // Error results stay ordinary JSON tool results.
    const err = {
      error: { code: "engine_required", message: "needs the engine" },
    };
    const errOut = (await modelOutput(tools, "view_spectrogram", err)) as {
      type: string;
      value: unknown;
    };
    expect(errOut.type).toBe("json");
    expect(errOut.value).toEqual(err);
  });

  it("gives a text-only model the analyze_audio note", async () => {
    const t = new StubTransport();
    t.queryReply = spectrogramReply;
    const tools = buildTools(realToolsJson, t, { vision: false });
    const result = (await callTool(tools, "view_spectrogram", {
      source: "mix",
    })) as { note?: string };
    // The render is skipped entirely — the transport was never asked.
    expect(t.queries).toHaveLength(0);
    expect(result.note).toContain("analyze_audio");
    expect(result.note).toContain("render_and_analyze");
    expect(isToolError(result)).toBe(false);
    // No image conversion is wired up for a model that cannot see.
    const spec = tools.view_spectrogram as unknown as {
      toModelOutput?: unknown;
    };
    expect(spec.toModelOutput).toBeUndefined();
  });

  it("chip never contains base64", () => {
    const callChip = chipText("view_spectrogram", { source: "mix" });
    const resultChip = chipText(
      "view_spectrogram",
      { source: "mix" },
      spectrogramReply,
    );
    for (const chip of [callChip, resultChip]) {
      expect(chip).not.toContain(PNG_B64);
      expect(chip).not.toContain("png_base64");
    }
    expect(resultChip).toBe("Spectrogram mix 1024×512");
  });
});

describe("listen", () => {
  const WAV_B64 = "UklGRiQAAABXQVZFZm10IBAAAAABAAI=";
  const listenReply = {
    mime: "audio/wav",
    wav_base64: WAV_B64,
    sample_rate: 24000,
    channels: 2,
    bits_per_sample: 16,
    duration_sec: 4.0,
    bytes: 384044,
    range: { start: 0, end: 7680 },
    tempo_bpm: 120,
    tracks: ["t1"],
    caption: "Stereo WAV (4.00 s, 24000 Hz, 16-bit, bars 1.0–3.0, mix)",
  };

  it("sends an audio file part to an audio-capable model", async () => {
    const t = new StubTransport();
    t.queryReply = listenReply;
    const tools = buildTools(realToolsJson, t, { audioInput: true });
    const result = await callTool(tools, "listen", {});
    expect(t.queries).toEqual([{ query: "listen", args: {} }]);
    const out = (await modelOutput(tools, "listen", result)) as {
      type: string;
      value: Array<Record<string, unknown>>;
    };
    expect(out.type).toBe("content");
    const text = out.value.find((p) => p.type === "text") as
      | { text: string }
      | undefined;
    const file = out.value.find((p) => p.type === "file");
    expect(text?.text).toContain('"sample_rate":24000');
    expect(text?.text).not.toContain(WAV_B64);
    expect(text?.text).not.toContain("wav_base64");
    expect(file).toMatchObject({
      mediaType: "audio/wav",
      data: { type: "data", data: WAV_B64 },
    });
  });

  it("gives a non-audio model the hear note without calling transport", async () => {
    const t = new StubTransport();
    t.queryReply = listenReply;
    const tools = buildTools(realToolsJson, t, { audioInput: false });
    const result = (await callTool(tools, "listen", {})) as { note?: string };
    expect(t.queries).toHaveLength(0);
    expect(result.note).toContain("hear");
    expect(isToolError(result)).toBe(false);
    const listenTool = tools.listen as unknown as {
      toModelOutput?: unknown;
    };
    expect(listenTool.toModelOutput).toBeUndefined();
  });

  it("chip never contains wav_base64", () => {
    const callChip = chipText("listen", {});
    const resultChip = chipText("listen", {}, listenReply);
    for (const chip of [callChip, resultChip]) {
      expect(chip).not.toContain(WAV_B64);
      expect(chip).not.toContain("wav_base64");
    }
    expect(callChip).toBe("Rendering audio snippet (mix)");
    expect(resultChip).toBe("Listened to mix (4.0s)");
  });
});

describe("modelToolDefs (what the model is sent)", () => {
  const slim = modelToolDefs(realToolsJson);
  const refsIn = (v: unknown, out: string[] = []): string[] => {
    if (typeof v === "object" && v !== null) {
      const r = (v as { $ref?: unknown }).$ref;
      if (typeof r === "string") out.push(r.replace("#/$defs/", ""));
      Object.values(v).forEach((x) => refsIn(x, out));
    }
    return out;
  };

  it("keeps a summary + example, every $ref resolvable, hidden tools out", () => {
    expect(slim.some((d) => d.name === "clear_chat")).toBe(false);
    expect(slim.some((d) => d.name === "describe_tool")).toBe(true);
    for (const d of slim) {
      expect(d.description, d.name).toContain("Example:");
      const defs = (d.input_schema as { $defs?: Record<string, unknown> }).$defs ?? {};
      for (const r of refsIn(d.input_schema)) expect(defs[r], `${d.name}: ${r}`).toBeDefined();
    }
  });

  it("is far smaller than the full tools.json", () => {
    const full = JSON.stringify(realToolsJson.tools).length;
    expect(JSON.stringify(slim).length).toBeLessThan(full / 3);
  });
});
