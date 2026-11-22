/**
 * The taste scripted plan on a stub transport: its single step calls
 * `get_taste` inside the turn's transaction, and the active profile the
 * tool returns lands in the history the model keeps — the same reply
 * the loop already injected as the `<taste>` block (M14-7).
 */
import { describe, expect, it } from "vitest";
import type {
  Command,
  DispatchOptions,
  DispatchResult,
  Query,
  Transport,
} from "../../transport/transport";
import { runTurn, type AgentEvent } from "../loop";
import { scriptedModel } from "../scripted";
import { tastePlan } from "./taste";

type WireCmd = { cmd: string; args: Record<string, unknown> };

interface RecordedCall {
  t: "dispatch" | "query";
  name: string;
  args?: unknown;
}

/** A recording Transport stub — the get_taste reply is core's shape. */
class StubTransport implements Transport {
  readonly log: RecordedCall[] = [];
  context: unknown = { project: {} };
  taste = {
    active: {
      id: "tp1",
      name: "Eval taste",
      stats: { swing: { n: 5, mean: 0.6 } },
      notes: ["likes hats at ~60% velocity", "swing around 0.6"],
    },
    profiles: [{ id: "tp1", name: "Eval taste" }],
  };

  dispatch(cmd: Command, _opts?: DispatchOptions): Promise<DispatchResult> {
    const c = cmd as unknown as WireCmd;
    this.log.push({ t: "dispatch", name: c.cmd, args: c.args });
    return Promise.resolve({ ok: true, value: {}, changed: false });
  }

  query(q: Query): Promise<unknown> {
    const name = (q as unknown as { query: string }).query;
    this.log.push({ t: "query", name });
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
}

describe("taste plan", () => {
  it("calls get_taste inside the transaction and finishes", async () => {
    const t = new StubTransport();
    const events: AgentEvent[] = [];
    const history = await runTurn({
      transport: t,
      model: scriptedModel(tastePlan, "taste"),
      system: "sys",
      prompt: "what taste are you working with?",
      onEvent: (e) => events.push(e),
    });

    expect(events.filter((e) => e.type === "error")).toEqual([]);
    expect(events.at(-1)).toEqual({ type: "done", stopped: false });
    expect(events).toContainEqual(
      expect.objectContaining({ type: "tool", name: "get_taste" }),
    );

    // Two get_taste queries: the loop's injection (before begin_tx) and
    // the plan's tool call (inside begin_tx…end_tx).
    const names = t.log.map((l) => l.name);
    expect(names.filter((n) => n === "get_taste")).toHaveLength(2);
    const toolIdx = names.lastIndexOf("get_taste");
    expect(toolIdx).toBeGreaterThan(names.indexOf("begin_tx"));
    expect(toolIdx).toBeLessThan(names.indexOf("end_tx"));

    // The profile the tool returned is in the history the model keeps.
    const s = JSON.stringify(history);
    expect(s).toContain("Eval taste");
    expect(s).toContain("likes hats at ~60% velocity");
    expect(s).toContain("swing around 0.6");
  });
});
