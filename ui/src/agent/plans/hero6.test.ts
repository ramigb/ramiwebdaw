/**
 * The hero-6 scripted plan on a stub transport: it reads the context
 * first, finds the Synth track and the humming clip's audio id, and
 * issues exactly ONE hum_to_notes with those ids (key_snap stays at
 * its default). The reply names the new alternative's pattern id, or
 * the tool's error when it failed. A missing Synth track or a missing
 * take makes it say what's needed instead of calling hum_to_notes.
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
import { createModel } from "../providers";

const PROMPT = "Turn my humming into a synth lead.";

type WireCmd = { cmd: string; args: Record<string, unknown> };

interface RecordedCall {
  t: "dispatch" | "query";
  name: string;
  args?: unknown;
}

/** A recording Transport stub — the hum reply is what core returns. */
class StubTransport implements Transport {
  readonly log: RecordedCall[] = [];
  context: unknown = { project: {} };
  humResult: DispatchResult = {
    ok: true,
    value: { pattern_id: "p_new" },
    changed: true,
  };

  dispatch(cmd: Command, _opts?: DispatchOptions): Promise<DispatchResult> {
    const c = cmd as unknown as WireCmd;
    this.log.push({ t: "dispatch", name: c.cmd, args: c.args });
    return Promise.resolve(
      c.cmd === "hum_to_notes"
        ? this.humResult
        : { ok: true, value: {}, changed: false },
    );
  }

  query(q: Query): Promise<unknown> {
    const name = (q as unknown as { query: string }).query;
    this.log.push({ t: "query", name });
    return Promise.resolve(name === "get_context" ? this.context : {});
  }

  onChange(): () => void {
    return () => {};
  }
}

/** The eval's seeded project: a Synth track plus the humming clip. */
const seededContext = () => ({
  project: {
    tempo_bpm: 120,
    key: { root: "C", scale: "major" },
    audio: {
      a1: { id: "a1", name: "humming.wav", sample_rate: 44100, frames: 1 },
    },
    tracks: [
      {
        id: "t_lead",
        name: "Lead",
        kind: { type: "instrument", instrument: { type: "synth" } },
        clips: [
          {
            id: "pc1",
            type: "pattern_clip",
            start: 0,
            slot: "sl1",
            len: 19200,
          },
        ],
      },
      {
        id: "t_hum",
        name: "Humming",
        kind: { type: "audio", arm: false, monitor: false },
        clips: [
          {
            id: "c1",
            type: "audio_clip",
            start: 0,
            len: 17280,
            takes: [{ audio: "a1", src_offset_sec: 0 }],
            active: 0,
          },
        ],
      },
    ],
  },
});

const runPlan = async (t: StubTransport): Promise<AgentEvent[]> => {
  const events: AgentEvent[] = [];
  await runTurn({
    transport: t,
    model: createModel({ provider: "scripted", model: "hero6" }),
    system: "sys",
    prompt: PROMPT,
    onEvent: (e) => events.push(e),
  });
  return events;
};

const dispatches = (t: StubTransport) =>
  t.log.filter((l) => l.t === "dispatch").map((l) => l.name);

const names = (t: StubTransport) => t.log.map((l) => l.name);

const humCalls = (t: StubTransport) =>
  t.log.filter((l) => l.t === "dispatch" && l.name === "hum_to_notes");

const text = (events: AgentEvent[]) =>
  events
    .filter((e) => e.type === "text")
    .map((e) => (e as { delta: string }).delta)
    .join("");

describe("hero6 plan", () => {
  it("reads context, then issues exactly one hum_to_notes with the seeded ids", async () => {
    const t = new StubTransport();
    t.context = seededContext();
    const events = await runPlan(t);

    expect(events.filter((e) => e.type === "error")).toEqual([]);
    expect(events.at(-1)).toEqual({ type: "done", stopped: false });
    expect(events.filter((e) => e.type === "tool_result" && !e.ok)).toEqual([]);

    // get_context ran before hum_to_notes, all inside the turn's
    // single transaction.
    expect(names(t).indexOf("get_context")).toBeGreaterThanOrEqual(0);
    expect(names(t).indexOf("get_context")).toBeLessThan(
      names(t).indexOf("hum_to_notes"),
    );
    expect(dispatches(t)[0]).toBe("begin_tx");
    expect(dispatches(t).at(-1)).toBe("end_tx");

    // One call, both ids found in the context — nothing hard-coded.
    expect(humCalls(t)).toHaveLength(1);
    expect(humCalls(t)[0].args).toEqual({ track: "t_lead", audio: "a1" });

    // The user hears which pattern the lead landed in.
    expect(text(events)).toContain("p_new");
  });

  it("says what's missing instead of calling when there is no Synth track", async () => {
    const t = new StubTransport();
    const ctx = seededContext() as {
      project: { tracks: { id: string }[] };
    };
    ctx.project.tracks = ctx.project.tracks.filter((tr) => tr.id !== "t_lead");
    t.context = ctx;
    const events = await runPlan(t);
    expect(humCalls(t)).toHaveLength(0);
    expect(text(events)).toMatch(/Synth/i);
    expect(events.at(-1)).toEqual({ type: "done", stopped: false });
  });

  it("says what's missing instead of calling when there is no humming take", async () => {
    const t = new StubTransport();
    const ctx = seededContext() as {
      project: { tracks: { id: string }[]; audio: Record<string, unknown> };
    };
    ctx.project.tracks = ctx.project.tracks.filter((tr) => tr.id !== "t_hum");
    ctx.project.audio = {};
    t.context = ctx;
    const events = await runPlan(t);
    expect(humCalls(t)).toHaveLength(0);
    expect(text(events)).toMatch(/humming|audio/i);
    expect(events.at(-1)).toEqual({ type: "done", stopped: false });
  });

  it("replies with the tool error when hum_to_notes fails", async () => {
    const t = new StubTransport();
    t.context = seededContext();
    t.humResult = {
      ok: false,
      error: {
        code: "model_missing",
        message:
          "hum_to_notes needs the local Basic Pitch model — call download_model",
      },
    };
    const events = await runPlan(t);
    expect(humCalls(t)).toHaveLength(1);
    expect(text(events)).toContain("Basic Pitch model");
    expect(events.at(-1)).toEqual({ type: "done", stopped: false });
  });
});
