import { describe, expect, it } from "vitest";
import type { LanguageModel } from "ai";
import { convertReadableStreamToArray } from "ai/test";
import type {
  Command,
  DispatchOptions,
  DispatchResult,
  Query,
  Transport,
} from "../transport/transport";
import { runTurn, type AgentEvent } from "./loop";
import { SCRIPTED_PLANS, scriptedModel, type ScriptedPlan } from "./scripted";
import { createModel } from "./providers";

type WireCmd = { cmd: string; args: Record<string, unknown> };

interface RecordedCall {
  t: "dispatch" | "query";
  name: string;
  args?: unknown;
  origin?: string;
}

/** A recording Transport stub (FakeTransport has no begin_tx). */
class RecordingTransport implements Transport {
  readonly log: RecordedCall[] = [];
  context: unknown = { project: { name: "Test", tempo_bpm: 90 } };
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
    return Promise.resolve(out);
  }

  query(q: Query): Promise<unknown> {
    const name = (q as unknown as { query: string }).query;
    this.log.push({ t: "query", name });
    return Promise.resolve(name === "get_context" ? this.context : {});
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

const collect = (): {
  events: AgentEvent[];
  onEvent: (e: AgentEvent) => void;
} => {
  const events: AgentEvent[] = [];
  return { events, onEvent: (e) => events.push(e) };
};

const waitFor = async (cond: () => boolean, tries = 500): Promise<void> => {
  for (let i = 0; i < tries; i++) {
    if (cond()) return;
    await new Promise((r) => setTimeout(r, 0));
  }
  throw new Error("waitFor timed out");
};

describe("scripted model", () => {
  it("replays the demo plan through runTurn inside one agent transaction", async () => {
    const t = new RecordingTransport();
    const { events, onEvent } = collect();

    await runTurn({
      transport: t,
      model: scriptedModel(SCRIPTED_PLANS.demo, "demo"),
      system: "sys",
      prompt: "set the tempo to 100",
      onEvent,
    });

    expect(t.dispatches().map((d) => d.name)).toEqual([
      "begin_tx",
      "set_tempo",
      "end_tx",
    ]);
    expect(t.dispatches("set_tempo")[0]).toMatchObject({
      args: { bpm: 100 },
      origin: "agent",
    });
    expect(events).toContainEqual({
      type: "text",
      delta: "Tempo set to 100.",
    });
    expect(events.at(-1)).toEqual({ type: "done", stopped: false });
  });

  it("is what createModel returns for the scripted provider", () => {
    const model = createModel({ provider: "scripted", model: "demo" }) as {
      provider: string;
      modelId: string;
    };
    expect(model.provider).toBe("scripted");
    expect(model.modelId).toBe("demo");
  });

  it("gives a function step the previous tool results", async () => {
    const t = new RecordingTransport();
    t.dispatchHandler = (cmd) =>
      cmd.cmd === "add_track"
        ? { ok: true, value: { track_id: "t42" }, changed: true }
        : { ok: true, value: {}, changed: true };

    let seenResults: unknown[] = [];
    let seenPrompt = "";
    const plan: ScriptedPlan = [
      { toolCalls: [{ name: "add_track", args: { kind: "instrument" } }] },
      (ctx) => {
        seenResults = ctx.lastToolResults;
        seenPrompt = ctx.prompt;
        const trackId = (ctx.lastToolResults[0] as { track_id: string })
          .track_id;
        return {
          toolCalls: [{ name: "create_pattern", args: { track: trackId } }],
        };
      },
      { text: "made a pattern" },
    ];

    await runTurn({
      transport: t,
      model: scriptedModel(plan),
      system: "sys",
      prompt: "make a pattern",
    });

    expect(seenResults).toEqual([{ track_id: "t42" }]);
    expect(seenPrompt).toContain("make a pattern");
    expect(t.dispatches("create_pattern")[0].args).toEqual({ track: "t42" });
    expect(t.dispatches().map((d) => d.name)).toEqual([
      "begin_tx",
      "add_track",
      "create_pattern",
      "end_tx",
    ]);
  });

  it("streams a final 'Done.' when the plan is exhausted", async () => {
    const t = new RecordingTransport();
    const { events, onEvent } = collect();
    await runTurn({
      transport: t,
      model: scriptedModel([
        { toolCalls: [{ name: "set_tempo", args: { bpm: 120 } }] },
      ]),
      system: "sys",
      prompt: "faster",
      onEvent,
    });
    expect(events).toContainEqual({ type: "text", delta: "Done." });
    expect(events.at(-1)).toEqual({ type: "done", stopped: false });
  });

  it("honours an already-aborted signal", async () => {
    const model = scriptedModel([
      { toolCalls: [{ name: "set_tempo", args: { bpm: 100 } }] },
    ]) as unknown as {
      doStream: (o: {
        prompt: unknown[];
        abortSignal?: AbortSignal;
      }) => Promise<{ stream: ReadableStream<unknown> }>;
    };
    const ac = new AbortController();
    ac.abort();
    const result = await model.doStream({
      prompt: [],
      abortSignal: ac.signal,
    });
    const parts = (await convertReadableStreamToArray(result.stream)) as Array<{
      type: string;
      finishReason?: { unified: string };
    }>;
    expect(parts.some((p) => p.type === "tool-call")).toBe(false);
    expect(parts.at(-1)?.type).toBe("finish");
    expect(parts.at(-1)?.finishReason?.unified).toBe("interrupted");
  });

  it("stop mid-turn prevents the remaining plan steps", async () => {
    const t = new RecordingTransport();
    let release: (r: DispatchResult) => void = () => {};
    const gate = new Promise<DispatchResult>((res) => {
      release = res;
    });
    t.dispatchHandler = (cmd) =>
      cmd.cmd === "set_tempo" ? gate : { ok: true, value: {}, changed: true };

    const { events, onEvent } = collect();
    const ac = new AbortController();
    const done = runTurn({
      transport: t,
      model: scriptedModel([
        { toolCalls: [{ name: "set_tempo", args: { bpm: 100 } }] },
        { toolCalls: [{ name: "play", args: {} }] },
      ]),
      system: "sys",
      prompt: "go",
      signal: ac.signal,
      onEvent,
    });

    await waitFor(() => t.dispatches("set_tempo").length === 1);
    ac.abort();
    release({ ok: true, value: {}, changed: true });
    await done;

    // The second plan step never reached the transport.
    expect(t.dispatches("play")).toHaveLength(0);
    expect(t.dispatches("end_tx")).toHaveLength(1);
    expect(events.at(-1)).toEqual({ type: "done", stopped: true });
  });

  it("re-runs a repeat step until the step lets the plan advance", async () => {
    const t = new RecordingTransport();
    let polls = 0;
    t.dispatchHandler = (cmd) =>
      cmd.cmd === "set_tempo"
        ? { ok: true, value: { n: ++polls }, changed: true }
        : { ok: true, value: {}, changed: true };

    let runs = 0;
    const plan: ScriptedPlan = [
      (ctx) => {
        runs++;
        const last = ctx.lastToolResults.at(-1) as { n?: number } | undefined;
        const n = typeof last?.n === "number" ? last.n : 0;
        return n < 3
          ? {
              repeat: true,
              toolCalls: [{ name: "set_tempo", args: { bpm: 90 + n } }],
            }
          : { toolCalls: [{ name: "play", args: {} }] };
      },
      { text: "done" },
    ];

    await runTurn({
      transport: t,
      model: scriptedModel(plan),
      system: "sys",
      prompt: "poll",
    });

    expect(runs).toBe(4);
    expect(t.dispatches().map((d) => d.name)).toEqual([
      "begin_tx",
      "set_tempo",
      "set_tempo",
      "set_tempo",
      "play",
      "end_tx",
    ]);
  });

  it("waits delayMs before streaming the step", async () => {
    const model = scriptedModel([{ delayMs: 40, text: "hi" }]) as unknown as {
      doStream: (o: {
        prompt: unknown[];
        abortSignal?: AbortSignal;
      }) => Promise<{ stream: ReadableStream<unknown> }>;
    };
    const t0 = Date.now();
    const result = await model.doStream({ prompt: [] });
    const parts = (await convertReadableStreamToArray(result.stream)) as Array<{
      type: string;
    }>;
    expect(Date.now() - t0).toBeGreaterThanOrEqual(30);
    expect(parts.some((p) => p.type === "text-delta")).toBe(true);
  });

  it("ends promptly when aborted during the delay", async () => {
    const model = scriptedModel([
      {
        delayMs: 60_000,
        toolCalls: [{ name: "set_tempo", args: { bpm: 90 } }],
      },
    ]) as unknown as {
      doStream: (o: {
        prompt: unknown[];
        abortSignal?: AbortSignal;
      }) => Promise<{ stream: ReadableStream<unknown> }>;
    };
    const ac = new AbortController();
    const t0 = Date.now();
    const pending = model.doStream({ prompt: [], abortSignal: ac.signal });
    setTimeout(() => ac.abort(), 20);
    const result = await pending;
    const parts = (await convertReadableStreamToArray(result.stream)) as Array<{
      type: string;
      finishReason?: { unified: string };
    }>;
    expect(Date.now() - t0).toBeLessThan(5000);
    expect(parts.some((p) => p.type === "tool-call")).toBe(false);
    expect(parts.at(-1)?.finishReason?.unified).toBe("interrupted");
  });

  it("a Stop during a delayed poll still closes the transaction", async () => {
    const t = new RecordingTransport();
    const { events, onEvent } = collect();
    const ac = new AbortController();
    const t0 = Date.now();
    const done = runTurn({
      transport: t,
      model: scriptedModel([
        {
          repeat: true,
          delayMs: 60_000,
          toolCalls: [{ name: "set_tempo", args: { bpm: 90 } }],
        },
      ]),
      system: "sys",
      prompt: "poll",
      signal: ac.signal,
      onEvent,
    });
    setTimeout(() => ac.abort(), 30);
    await done;

    expect(Date.now() - t0).toBeLessThan(5000);
    // The delayed step's call never reached the transport; the tx closed.
    expect(t.dispatches("set_tempo")).toHaveLength(0);
    expect(t.dispatches("end_tx")).toHaveLength(1);
    expect(events.at(-1)).toEqual({ type: "done", stopped: true });
  });
});
