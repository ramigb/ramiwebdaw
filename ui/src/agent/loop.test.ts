import { describe, expect, it } from "vitest";
import {
  APICallError,
  RetryError,
  type LanguageModel,
  type ModelMessage,
} from "ai";
import { convertArrayToReadableStream, MockLanguageModelV4 } from "ai/test";
import {
  isBatchStopStatus,
  isBatchStopper,
} from "../../../evals/lib.mjs";
import type {
  Command,
  DispatchOptions,
  DispatchResult,
  Query,
  Transport,
} from "../transport/transport";
import { runTurn, type AgentEvent } from "./loop";

// ---------------------------------------------------------------------------
// Test doubles

type StreamResult = Awaited<ReturnType<MockLanguageModelV4["doStream"]>>;
type StreamPart =
  StreamResult["stream"] extends ReadableStream<infer P> ? P : never;

const USAGE = {
  inputTokens: { total: 10, noCache: 10, cacheRead: 0, cacheWrite: 0 },
  outputTokens: { total: 5, text: 5, reasoning: 0 },
};

const fin = (unified: "stop" | "tool-calls" = "stop"): StreamPart =>
  ({
    type: "finish",
    finishReason: { unified, raw: unified },
    usage: USAGE,
  }) as StreamPart;

const toolCall = (id: string, name: string, args: unknown): StreamPart =>
  ({
    type: "tool-call",
    toolCallId: id,
    toolName: name,
    input: JSON.stringify(args),
  }) as StreamPart;

const textOut = (text: string): StreamPart[] =>
  [
    { type: "text-start", id: "txt" },
    { type: "text-delta", id: "txt", delta: text },
    { type: "text-end", id: "txt" },
  ] as StreamPart[];

const stepResult = (...parts: StreamPart[]): StreamResult => ({
  stream: convertArrayToReadableStream([
    { type: "stream-start", warnings: [] },
    ...parts,
  ] as StreamPart[]),
});

/** A model that returns each scripted step's stream in order. */
const scriptedModel = (steps: StreamResult[]): MockLanguageModelV4 => {
  let i = 0;
  return new MockLanguageModelV4({
    doStream: () => Promise.resolve(steps[Math.min(i++, steps.length - 1)]),
  });
};

interface RecordedCall {
  t: "dispatch" | "query" | "resolved";
  name: string;
  args?: unknown;
  origin?: string;
}

type WireCmd = { cmd: string; args: Record<string, unknown> };

/** A recording Transport stub (FakeTransport has no begin_tx). */
class RecordingTransport implements Transport {
  readonly log: RecordedCall[] = [];
  context: unknown = { project: { name: "Test", tempo_bpm: 90 } };
  /** The `get_taste` reply; `null` answers like a note-less profile. */
  taste: unknown = null;
  /** When true, `get_taste` rejects — the turn must still run. */
  tasteFails = false;
  dispatchHandler?: (cmd: WireCmd) => Promise<DispatchResult> | DispatchResult;

  dispatch(cmd: Command, opts?: DispatchOptions): Promise<DispatchResult> {
    const c = cmd as unknown as WireCmd;
    this.log.push({
      t: "dispatch",
      name: c.cmd,
      args: c.args,
      origin: opts?.origin,
    });
    const out =
      this.dispatchHandler?.(c) ??
      ({ ok: true, value: { ok: true }, changed: true } as DispatchResult);
    return Promise.resolve(out).then((r) => {
      this.log.push({ t: "resolved", name: c.cmd });
      return r;
    });
  }

  query(q: Query): Promise<unknown> {
    const name = (q as unknown as { query: string }).query;
    this.log.push({ t: "query", name });
    if (name === "get_taste" && this.tasteFails) {
      return Promise.reject(new Error("no taste store"));
    }
    return Promise.resolve(
      name === "get_context"
        ? this.context
        : name === "get_taste"
          ? this.taste
          : {},
    );
  }

  onChange(): () => void {
    return () => {};
  }

  dispatches(name?: string): RecordedCall[] {
    return this.log.filter(
      (l) => l.t === "dispatch" && (name === undefined || l.name === name),
    );
  }
}

const waitFor = async (cond: () => boolean, tries = 500): Promise<void> => {
  for (let i = 0; i < tries; i++) {
    if (cond()) return;
    await new Promise((r) => setTimeout(r, 0));
  }
  throw new Error("waitFor timed out");
};

const flush = () => new Promise((r) => setTimeout(r, 0));

const collect = (): {
  events: AgentEvent[];
  onEvent: (e: AgentEvent) => void;
} => {
  const events: AgentEvent[] = [];
  return { events, onEvent: (e) => events.push(e) };
};

// ---------------------------------------------------------------------------

describe("runTurn", () => {
  it("wraps the turn in begin_tx … end_tx and sends every dispatch as the agent", async () => {
    const t = new RecordingTransport();
    const model = scriptedModel([
      stepResult(toolCall("c1", "set_tempo", { bpm: 120 }), fin("tool-calls")),
      stepResult(...textOut("done"), fin("stop")),
    ]);
    const { events, onEvent } = collect();

    await runTurn({
      transport: t,
      model: model as unknown as LanguageModel,
      system: "sys",
      prompt: "make it faster",
      onEvent,
    });

    const d = t.dispatches();
    expect(d[0].name).toBe("begin_tx");
    expect(d.at(-1)?.name).toBe("end_tx");
    expect(d.map((x) => x.name)).toEqual(["begin_tx", "set_tempo", "end_tx"]);
    expect(d.every((x) => x.origin === "agent")).toBe(true);
    // get_context was queried for context injection, before begin_tx.
    expect(t.log[0]).toMatchObject({ t: "query", name: "get_context" });
  });

  it("labels the transaction with the first 40 chars of the prompt", async () => {
    const t = new RecordingTransport();
    const prompt =
      "make a dusty boom bap beat with swung hats and a deep kick please";
    const model = scriptedModel([stepResult(...textOut("ok"), fin())]);
    await runTurn({
      transport: t,
      model: model as unknown as LanguageModel,
      system: "sys",
      prompt,
    });
    const begin = t.dispatches("begin_tx")[0];
    expect(begin.args).toEqual({
      label: `Agent: ${[...prompt].slice(0, 40).join("")}`,
    });
    expect((begin.args as { label: string }).label).toBe(
      "Agent: make a dusty boom bap beat with swung ha",
    );
    expect((begin.args as { label: string }).label.length).toBe(47);
  });

  it("runs a 5-tool-call turn as exactly one transaction", async () => {
    const t = new RecordingTransport();
    const model = scriptedModel([
      stepResult(
        toolCall("c1", "set_tempo", { bpm: 92 }),
        toolCall("c2", "add_track", { kind: "instrument" }),
        toolCall("c3", "create_pattern", { track: "t1" }),
        toolCall("c4", "add_notes", {
          pattern: "p1",
          notes: [{ key: 36, start: 0, len: 240 }],
        }),
        toolCall("c5", "toggle_step", { pattern: "p1", key: 38, step: 4 }),
        fin("tool-calls"),
      ),
      stepResult(...textOut("made a beat"), fin()),
    ]);
    const { events, onEvent } = collect();
    const history = await runTurn({
      transport: t,
      model: model as unknown as LanguageModel,
      system: "sys",
      prompt: "boom bap",
      onEvent,
    });

    expect(t.dispatches("begin_tx")).toHaveLength(1);
    expect(t.dispatches("end_tx")).toHaveLength(1);
    expect(t.dispatches().map((d) => d.name)).toEqual([
      "begin_tx",
      "set_tempo",
      "add_track",
      "create_pattern",
      "add_notes",
      "toggle_step",
      "end_tx",
    ]);
    // Chips flowed for each call + result, then done.
    expect(events.filter((e) => e.type === "tool")).toHaveLength(5);
    expect(events.filter((e) => e.type === "tool_result")).toHaveLength(5);
    expect(events.at(-1)).toEqual({ type: "done", stopped: false });
    // The returned history grew past the input.
    expect(history.length).toBeGreaterThan(1);
    expect(history[0]).toMatchObject({ role: "user" });
  });

  it("streams text deltas and tool chips to onEvent", async () => {
    const t = new RecordingTransport();
    const model = scriptedModel([
      stepResult(toolCall("c1", "set_tempo", { bpm: 120 }), fin("tool-calls")),
      stepResult(...textOut("Tempo set."), fin()),
    ]);
    const { events, onEvent } = collect();
    await runTurn({
      transport: t,
      model: model as unknown as LanguageModel,
      system: "sys",
      prompt: "faster",
      onEvent,
    });
    expect(events).toContainEqual({ type: "text", delta: "Tempo set." });
    expect(events).toContainEqual({
      type: "tool",
      id: "c1",
      name: "set_tempo",
      args: { bpm: 120 },
      chip: "Set tempo to 120 BPM",
    });
    expect(events).toContainEqual({
      type: "tool_result",
      id: "c1",
      ok: true,
      chip: "Set tempo to 120 BPM",
    });
    // Context = the last request's input; the totals add both requests.
    expect(events).toContainEqual({
      type: "usage",
      contextTokens: 10,
      inputTokens: 20,
      cachedTokens: 0,
      outputTokens: 10,
    });
  });

  it("injects the project context at the top of the user message", async () => {
    const t = new RecordingTransport();
    t.context = { project: { name: "Ctx", tempo_bpm: 90 } };
    const model = scriptedModel([stepResult(...textOut("ok"), fin())]);
    await runTurn({
      transport: t,
      model: model as unknown as LanguageModel,
      system: "sys",
      prompt: "hi",
    });
    const prompt = (model.doStreamCalls[0] as { prompt: ModelMessage[] })
      .prompt;
    const user = prompt.at(-1) as { role: string; content: unknown };
    expect(user.role).toBe("user");
    const text = (user.content as Array<{ text: string }>)[0].text;
    expect(text).toContain("<context>");
    expect(text).toContain('"Ctx"');
    expect(text.endsWith("hi")).toBe(true);
  });

  it("injects the active taste notes after the context block", async () => {
    const t = new RecordingTransport();
    t.taste = {
      active: {
        id: "tp1",
        name: "Eval taste",
        stats: { swing: { n: 5, mean: 0.6 } },
        notes: ["likes hats at ~60% velocity", "swing around 0.6"],
      },
      profiles: [{ id: "tp1", name: "Eval taste" }],
    };
    const model = scriptedModel([stepResult(...textOut("ok"), fin())]);
    await runTurn({
      transport: t,
      model: model as unknown as LanguageModel,
      system: "sys",
      prompt: "hi",
    });
    const prompt = (model.doStreamCalls[0] as { prompt: ModelMessage[] })
      .prompt;
    const user = prompt.at(-1) as { role: string; content: unknown };
    const text = (user.content as Array<{ text: string }>)[0].text;
    expect(text).toContain("<taste>");
    expect(text.indexOf("</context>")).toBeLessThan(text.indexOf("<taste>"));
    expect(text).toContain('"name":"Eval taste"');
    expect(text).toContain("likes hats at ~60% velocity");
    expect(text).toContain("swing around 0.6");
    // Only name + notes ride along — stats stay behind get_taste.
    expect(text).not.toContain("stats");
    expect(text.endsWith("hi")).toBe(true);
  });

  it("skips the taste block when get_taste fails or has no notes", async () => {
    // get_taste rejects: the turn still runs, just without <taste>.
    const failing = new RecordingTransport();
    failing.tasteFails = true;
    const modelA = scriptedModel([stepResult(...textOut("ok"), fin())]);
    const { events, onEvent } = collect();
    await runTurn({
      transport: failing,
      model: modelA as unknown as LanguageModel,
      system: "sys",
      prompt: "hi",
      onEvent,
    });
    const sentA = JSON.stringify(modelA.doStreamCalls[0].prompt);
    expect(sentA).not.toContain("<taste>");
    expect(events.at(-1)).toEqual({ type: "done", stopped: false });

    // A profile with zero notes adds no block either.
    const quiet = new RecordingTransport();
    quiet.taste = {
      active: { id: "tp1", name: "My taste", stats: {}, notes: [] },
      profiles: [{ id: "tp1", name: "My taste" }],
    };
    const modelB = scriptedModel([stepResult(...textOut("ok"), fin())]);
    await runTurn({
      transport: quiet,
      model: modelB as unknown as LanguageModel,
      system: "sys",
      prompt: "hi",
    });
    const sentB = JSON.stringify(modelB.doStreamCalls[0].prompt);
    expect(sentB).not.toContain("<taste>");
    expect(sentB).not.toContain("My taste");
  });

  it("recovers from a stale open transaction (tx_open)", async () => {
    const t = new RecordingTransport();
    let beginCalls = 0;
    t.dispatchHandler = (cmd) => {
      if (cmd.cmd === "begin_tx" && beginCalls++ === 0) {
        return {
          ok: false,
          error: { code: "tx_open", message: "a transaction is already open" },
        };
      }
      return { ok: true, value: { ok: true }, changed: true };
    };
    const model = scriptedModel([
      stepResult(toolCall("c1", "play", {}), fin("tool-calls")),
      stepResult(...textOut("playing"), fin()),
    ]);
    const { events, onEvent } = collect();
    await runTurn({
      transport: t,
      model: model as unknown as LanguageModel,
      system: "sys",
      prompt: "play it",
      onEvent,
    });
    const names = t.dispatches().map((d) => d.name);
    expect(names).toEqual([
      "begin_tx", // rejected: tx_open
      "end_tx", // closes the stale tx
      "begin_tx", // retried
      "play",
      "end_tx",
    ]);
    expect(events.filter((e) => e.type === "error")).toHaveLength(0);
    expect(events.at(-1)).toEqual({ type: "done", stopped: false });
  });

  it("retries begin_tx once after closing a stale tx", async () => {
    const t = new RecordingTransport();
    let beginCalls = 0;
    t.dispatchHandler = (cmd) => {
      if (cmd.cmd === "begin_tx" && beginCalls++ === 0) {
        return {
          ok: false,
          error: { code: "tx_open", message: "a transaction is already open" },
        };
      }
      return { ok: true, value: { ok: true }, changed: true };
    };
    const model = scriptedModel([stepResult(...textOut("ok"), fin())]);
    const { events, onEvent } = collect();
    await runTurn({
      transport: t,
      model: model as unknown as LanguageModel,
      system: "sys",
      prompt: "go",
      onEvent,
    });
    expect(t.dispatches().map((d) => d.name).slice(0, 3)).toEqual([
      "begin_tx",
      "end_tx",
      "begin_tx",
    ]);
    expect(model.doStreamCalls.length).toBeGreaterThan(0);
    expect(events.at(-1)).toEqual({ type: "done", stopped: false });
  });

  it("stops with the error when the open tx belongs to another session", async () => {
    const t = new RecordingTransport();
    t.dispatchHandler = (cmd) => {
      if (cmd.cmd === "begin_tx") {
        return {
          ok: false,
          error: { code: "tx_open", message: "a transaction is already open" },
        };
      }
      if (cmd.cmd === "end_tx") {
        return {
          ok: false,
          error: {
            code: "tx_open",
            message: "transaction is owned by another agent origin",
          },
        };
      }
      return { ok: true, value: {}, changed: true };
    };
    const model = scriptedModel([stepResult(...textOut("ok"), fin())]);
    const { events, onEvent } = collect();
    await runTurn({
      transport: t,
      model: model as unknown as LanguageModel,
      system: "sys",
      prompt: "go",
      onEvent,
    });
    expect(t.dispatches().map((d) => d.name)).toEqual(["begin_tx", "end_tx"]);
    expect(events).toHaveLength(2);
    const err = events[0];
    expect(err.type).toBe("error");
    expect(err.type === "error" && err.message).toContain("transaction");
    expect(events.at(-1)).toEqual({ type: "done", stopped: false });
    expect(model.doStreamCalls).toHaveLength(0);
  });

  it("emits error + done and sends no end_tx when begin_tx fails outright", async () => {
    const t = new RecordingTransport();
    t.dispatchHandler = (cmd) =>
      cmd.cmd === "begin_tx"
        ? { ok: false, error: { code: "invalid_args", message: "bad label" } }
        : { ok: true, value: {}, changed: true };
    const model = scriptedModel([stepResult(...textOut("x"), fin())]);
    const { events, onEvent } = collect();
    await runTurn({
      transport: t,
      model: model as unknown as LanguageModel,
      system: "sys",
      prompt: "go",
      onEvent,
    });
    expect(t.dispatches("end_tx")).toHaveLength(0);
    expect(events).toContainEqual({ type: "error", message: "bad label" });
    expect(events.at(-1)).toEqual({ type: "done", stopped: false });
    expect(model.doStreamCalls).toHaveLength(0);
  });

  it("returns a rejected command to the model as an error result", async () => {
    const t = new RecordingTransport();
    t.dispatchHandler = (cmd) =>
      cmd.cmd === "set_tempo"
        ? {
            ok: false,
            error: {
              code: "invalid_args",
              message: "bpm must be between 40 and 300",
            },
          }
        : { ok: true, value: {}, changed: true };
    const model = scriptedModel([
      stepResult(toolCall("c1", "set_tempo", { bpm: 999 }), fin("tool-calls")),
      stepResult(...textOut("fixed"), fin()),
    ]);
    const { events, onEvent } = collect();
    const history = await runTurn({
      transport: t,
      model: model as unknown as LanguageModel,
      system: "sys",
      prompt: "too fast",
      onEvent,
    });
    // The model's second call saw the error in the tool result.
    const second = (model.doStreamCalls[1] as { prompt: unknown }).prompt;
    const s = JSON.stringify(second);
    expect(s).toContain("invalid_args");
    expect(s).toContain("bpm must be between 40 and 300");
    // And the UI got a failing chip.
    expect(events).toContainEqual({
      type: "tool_result",
      id: "c1",
      ok: false,
      chip: "✗ set_tempo: bpm must be between 40 and 300",
    });
    expect(history.length).toBeGreaterThan(1);
  });

  it("refuses tool call maxToolCalls+1 with an error result and stops", async () => {
    const t = new RecordingTransport();
    const model = scriptedModel([
      stepResult(
        toolCall("c1", "set_tempo", { bpm: 91 }),
        toolCall("c2", "set_tempo", { bpm: 92 }),
        fin("tool-calls"),
      ),
      stepResult(...textOut("ok"), fin()),
    ]);
    const history = await runTurn({
      transport: t,
      model: model as unknown as LanguageModel,
      system: "sys",
      prompt: "spam",
      maxToolCalls: 1,
    });
    // Only the first call reached the transport.
    expect(t.dispatches("set_tempo")).toHaveLength(1);
    // The refused call's error is in the history as a tool result.
    expect(JSON.stringify(history)).toContain("limited to 1 tool calls");
  });

  it("abort while a tool dispatch is pending: end_tx lands once, after it", async () => {
    const t = new RecordingTransport();
    let release: (r: DispatchResult) => void = () => {};
    const gate = new Promise<DispatchResult>((res) => {
      release = res;
    });
    t.dispatchHandler = (cmd) =>
      cmd.cmd === "set_tempo" ? gate : { ok: true, value: {}, changed: true };
    const model = scriptedModel([
      stepResult(toolCall("c1", "set_tempo", { bpm: 95 }), fin("tool-calls")),
      stepResult(...textOut("late"), fin()),
    ]);
    const { events, onEvent } = collect();
    const ac = new AbortController();
    const done = runTurn({
      transport: t,
      model: model as unknown as LanguageModel,
      system: "sys",
      prompt: "go",
      signal: ac.signal,
      onEvent,
    });

    await waitFor(() => t.dispatches("set_tempo").length === 1);
    ac.abort();
    await flush();
    // The transaction is still open while the dispatch is in flight.
    expect(t.dispatches("end_tx")).toHaveLength(0);

    release({ ok: true, value: {}, changed: true });
    const history = await done;

    const resolvedIdx = t.log.findIndex(
      (l) => l.t === "resolved" && l.name === "set_tempo",
    );
    const endIdx = t.log.findIndex(
      (l) => l.t === "dispatch" && l.name === "end_tx",
    );
    expect(resolvedIdx).toBeGreaterThanOrEqual(0);
    expect(endIdx).toBeGreaterThan(resolvedIdx);
    expect(t.dispatches("end_tx")).toHaveLength(1);
    expect(events.at(-1)).toEqual({ type: "done", stopped: true });
    expect(history.length).toBeGreaterThanOrEqual(1);
  });

  it("still closes the transaction when the stream errors", async () => {
    const t = new RecordingTransport();
    const model = new MockLanguageModelV4({
      doStream: () =>
        Promise.resolve({
          stream: convertArrayToReadableStream([
            { type: "stream-start", warnings: [] },
            { type: "error", error: new Error("model exploded") },
          ] as StreamPart[]),
        }),
    });
    const { events, onEvent } = collect();
    await runTurn({
      transport: t,
      model: model as unknown as LanguageModel,
      system: "sys",
      prompt: "go",
      onEvent,
    });
    expect(t.dispatches("end_tx")).toHaveLength(1);
    expect(events).toContainEqual({
      type: "error",
      message: "model exploded",
    });
    expect(events.at(-1)).toEqual({ type: "done", stopped: false });
  });

  it("carries the HTTP status on an APICallError whose message has no number — the batch still stops", async () => {
    const t = new RecordingTransport();
    // A provider refusal that never spells out the status: the message
    // regex can't see it, only the structured statusCode can.
    const apiErr = new APICallError({
      message: "provider refused the request",
      url: "https://api.example.com/v1/chat/completions",
      requestBodyValues: {},
      statusCode: 402,
    });
    expect(isBatchStopper(apiErr.message)).toBe(false);
    const model = new MockLanguageModelV4({
      doStream: () =>
        Promise.resolve({
          stream: convertArrayToReadableStream([
            { type: "stream-start", warnings: [] },
            { type: "error", error: apiErr },
          ] as StreamPart[]),
        }),
    });
    const { events, onEvent } = collect();
    await runTurn({
      transport: t,
      model: model as unknown as LanguageModel,
      system: "sys",
      prompt: "go",
      onEvent,
    });
    const err = events.find((e) => e.type === "error");
    expect(err).toMatchObject({
      type: "error",
      message: "provider refused the request",
      statusCode: 402,
    });
    // This is the check run.mjs stops the batch on.
    expect(err?.type === "error" && isBatchStopStatus(err.statusCode)).toBe(
      true,
    );
    expect(t.dispatches("end_tx")).toHaveLength(1);
    expect(events.at(-1)).toEqual({ type: "done", stopped: false });
  });

  it("surfaces the status of an in-stream provider error ({message, code})", async () => {
    const t = new RecordingTransport();
    // What the openai-compatible provider puts on an error stream part:
    // the inner error object of {"error":{message,code}}. The SDK
    // normalizes it to StreamProviderError{statusCode: 402}; the loop
    // must still hand the batch-stop check the number — class-checking
    // APICallError alone would lose it.
    const model = new MockLanguageModelV4({
      doStream: () =>
        Promise.resolve({
          stream: convertArrayToReadableStream([
            { type: "stream-start", warnings: [] },
            {
              type: "error",
              error: { message: "Provider returned error", code: 402 },
            },
          ] as StreamPart[]),
        }),
    });
    const { events, onEvent } = collect();
    await runTurn({
      transport: t,
      model: model as unknown as LanguageModel,
      system: "sys",
      prompt: "go",
      onEvent,
    });
    const err = events.find((e) => e.type === "error");
    expect(err?.type === "error" && err.statusCode).toBe(402);
    expect(err?.type === "error" && isBatchStopStatus(err.statusCode)).toBe(
      true,
    );
    expect(t.dispatches("end_tx")).toHaveLength(1);
  });

  it("unwraps RetryError.lastError for the status", async () => {
    const t = new RecordingTransport();
    const apiErr = new APICallError({
      message: "please top up your balance",
      url: "https://api.example.com/v1/chat",
      requestBodyValues: {},
      statusCode: 403,
    });
    const wrapped = new RetryError({
      message: "failed after several attempts",
      reason: "errorNotRetryable",
      errors: [apiErr],
    });
    const model = new MockLanguageModelV4({
      doStream: () =>
        Promise.resolve({
          stream: convertArrayToReadableStream([
            { type: "stream-start", warnings: [] },
            { type: "error", error: wrapped },
          ] as StreamPart[]),
        }),
    });
    const { events, onEvent } = collect();
    await runTurn({
      transport: t,
      model: model as unknown as LanguageModel,
      system: "sys",
      prompt: "go",
      onEvent,
    });
    const err = events.find((e) => e.type === "error");
    expect(err?.type === "error" && err.statusCode).toBe(403);
    expect(isBatchStopStatus(403)).toBe(true);
    expect(t.dispatches("end_tx")).toHaveLength(1);
  });

  it("old spectrogram images are stripped from history", async () => {
    const t = new RecordingTransport();
    // A previous turn's history, as returned by runTurn: the tool result
    // still carries the PNG image part.
    const history: ModelMessage[] = [
      { role: "user", content: "what does the mix look like" },
      {
        role: "assistant",
        content: [
          {
            type: "tool-call",
            toolCallId: "c1",
            toolName: "view_spectrogram",
            input: { source: "mix" },
          },
        ],
      },
      {
        role: "tool",
        content: [
          {
            type: "tool-result",
            toolCallId: "c1",
            toolName: "view_spectrogram",
            output: {
              type: "content",
              value: [
                { type: "text", text: '{"caption":"Mix spectrogram"}' },
                {
                  type: "file",
                  mediaType: "image/png",
                  data: { type: "data", data: "SPECTROGRAM_PNG_BASE64" },
                },
              ],
            },
          },
        ],
      },
      { role: "assistant", content: "The kick sits near 60 Hz." },
    ];
    const model = scriptedModel([stepResult(...textOut("ok"), fin())]);
    const returned = await runTurn({
      transport: t,
      model: model as unknown as LanguageModel,
      system: "sys",
      history,
      prompt: "and again",
    });

    // The prompt sent to the model has a text placeholder, not the PNG.
    const sent = JSON.stringify(model.doStreamCalls[0].prompt);
    expect(sent).not.toContain("SPECTROGRAM_PNG_BASE64");
    expect(sent).toContain("[spectrogram image omitted from history]");
    // The rest of the old exchange survives intact.
    expect(sent).toContain("Mix spectrogram");
    expect(sent).toContain("The kick sits near 60 Hz.");
    // The returned history keeps the stripped copy — the image is gone
    // for good, not just hidden from this one call.
    expect(JSON.stringify(returned)).not.toContain("SPECTROGRAM_PNG_BASE64");
  });

  it("strips listen audio payloads from past turns in history", async () => {
    const t = new RecordingTransport();
    const history: ModelMessage[] = [
      { role: "user", content: "listen to the beat" },
      {
        role: "assistant",
        content: [
          {
            type: "tool-call",
            toolCallId: "c2",
            toolName: "listen",
            input: {},
          },
        ],
      },
      {
        role: "tool",
        content: [
          {
            type: "tool-result",
            toolCallId: "c2",
            toolName: "listen",
            output: {
              type: "content",
              value: [
                { type: "text", text: '{"caption":"Stereo WAV (4.00 s)"}' },
                {
                  type: "file",
                  mediaType: "audio/wav",
                  data: { type: "data", data: "LISTEN_WAV_BASE64" },
                },
              ],
            },
          },
        ],
      },
      { role: "assistant", content: "Sounds punchy." },
    ];
    const model = scriptedModel([stepResult(...textOut("ok"), fin())]);
    const returned = await runTurn({
      transport: t,
      model: model as unknown as LanguageModel,
      system: "sys",
      history,
      prompt: "next edit",
    });

    const sent = JSON.stringify(model.doStreamCalls[0].prompt);
    expect(sent).not.toContain("LISTEN_WAV_BASE64");
    expect(sent).toContain("[audio clip omitted from history]");
    expect(sent).toContain("Stereo WAV (4.00 s)");
    expect(JSON.stringify(returned)).not.toContain("LISTEN_WAV_BASE64");
  });
});
