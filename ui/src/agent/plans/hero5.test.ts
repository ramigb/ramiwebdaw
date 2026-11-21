/**
 * The hero-5 scripted plan on a stub transport: it reads the context
 * first, calls fill_from_curve when the project has sections + a drawn
 * curve + loops, and NEVER calls switch_branch — the turn runs inside
 * begin_tx…end_tx and switching is refused while a transaction is
 * open. The final message names the new branch so the user can switch
 * to it. Missing ingredients make it say what's needed instead of
 * filling. The checker (evals/hero5/check.ts) passes a good arranged
 * branch and fails one where the hook is not the fullest.
 */
import { describe, expect, it } from "vitest";
import type {
  Command,
  DispatchOptions,
  DispatchResult,
  Query,
  Transport,
} from "../../transport/transport";
import { checkHero5, checkLiveUnchanged } from "../../../../evals/hero5/check";
import { BAR, SECTIONS } from "../../../../evals/hero5/fixture";
import { runTurn, type AgentEvent } from "../loop";
import { createModel } from "../providers";

const PROMPT = "Arrange my loops into a full song following this energy curve.";

type WireCmd = { cmd: string; args: Record<string, unknown> };

interface RecordedCall {
  t: "dispatch" | "query";
  name: string;
  args?: unknown;
}

/** A recording Transport stub — the fill reply is what core returns. */
class StubTransport implements Transport {
  readonly log: RecordedCall[] = [];
  context: unknown = { project: {} };

  dispatch(cmd: Command, _opts?: DispatchOptions): Promise<DispatchResult> {
    const c = cmd as unknown as WireCmd;
    this.log.push({ t: "dispatch", name: c.cmd, args: c.args });
    const value =
      c.cmd === "fill_from_curve"
        ? { branch_id: "b9", name: "fill-1", sections: [] }
        : {};
    return Promise.resolve({ ok: true, value, changed: false });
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

const clip = (id: string, start: number, muted = false) => ({
  id,
  type: "pattern_clip",
  slot: "s1",
  start,
  len: BAR,
  muted,
});

/** A project with sections + a drawn curve + one looped track. */
const seededContext = () => ({
  project: {
    sections: SECTIONS.map((s, i) => ({ id: `sec${i}`, ...s })),
    energy: [{ tick: 0, value: 0.5 }],
    tracks: [
      { id: "t1", name: "drums", role: "drums", clips: [clip("c1", 0)] },
    ],
  },
});

const runPlan = async (t: StubTransport): Promise<AgentEvent[]> => {
  const events: AgentEvent[] = [];
  await runTurn({
    transport: t,
    model: createModel({ provider: "scripted", model: "hero5" }),
    system: "sys",
    prompt: PROMPT,
    onEvent: (e) => events.push(e),
  });
  return events;
};

const dispatches = (t: StubTransport) =>
  t.log.filter((l) => l.t === "dispatch").map((l) => l.name);

const names = (t: StubTransport) => t.log.map((l) => l.name);

const text = (events: AgentEvent[]) =>
  events
    .filter((e) => e.type === "text")
    .map((e) => (e as { delta: string }).delta)
    .join("");

describe("hero5 plan", () => {
  it("reads context, fills from the curve, never switches branches", async () => {
    const t = new StubTransport();
    t.context = seededContext();
    const events = await runPlan(t);

    expect(events.filter((e) => e.type === "error")).toEqual([]);
    expect(events.at(-1)).toEqual({ type: "done", stopped: false });
    expect(events.filter((e) => e.type === "tool_result" && !e.ok)).toEqual([]);

    // get_context ran before fill_from_curve, all inside the turn's
    // single transaction — and no switch_branch anywhere.
    expect(names(t).indexOf("get_context")).toBeGreaterThanOrEqual(0);
    expect(names(t).indexOf("get_context")).toBeLessThan(
      names(t).indexOf("fill_from_curve"),
    );
    expect(dispatches(t)[0]).toBe("begin_tx");
    expect(dispatches(t).at(-1)).toBe("end_tx");
    expect(dispatches(t)).toContain("fill_from_curve");
    expect(names(t)).not.toContain("switch_branch");

    // The user hears which branch to switch to.
    expect(text(events)).toContain("fill-1");
    expect(text(events)).toMatch(/switch/i);
  });

  it("declines instead of filling when there are no sections", async () => {
    const t = new StubTransport();
    t.context = { project: { tracks: [], sections: [], energy: [] } };
    const events = await runPlan(t);
    expect(dispatches(t)).not.toContain("fill_from_curve");
    expect(names(t)).not.toContain("switch_branch");
    expect(text(events)).toMatch(/sections/i);
    expect(events.at(-1)).toEqual({ type: "done", stopped: false });
  });

  it("declines instead of filling when there is no energy curve", async () => {
    const t = new StubTransport();
    const ctx = seededContext() as { project: Record<string, unknown> };
    ctx.project.energy = [];
    t.context = ctx;
    const events = await runPlan(t);
    expect(dispatches(t)).not.toContain("fill_from_curve");
    expect(text(events)).toMatch(/energy curve/i);
  });
});

/** A context on the arranged branch: `n` tracks sounding per section. */
const arrangedContext = (counts: [number, number, number, number]) => ({
  project: {
    sections: SECTIONS.map((s, i) => ({ id: `sec${i}`, ...s })),
    tracks: ["drums", "bass", "chords", "lead", "fx"].map((role, ti) => ({
      id: `t${ti}`,
      name: role,
      role,
      clips: SECTIONS.flatMap((s, si) =>
        ti < counts[si]
          ? [clip(`c${ti}-${si}`, s.start)]
          : [clip(`m${ti}-${si}`, s.start, true)],
      ),
    })),
  },
});

describe("checkHero5", () => {
  it("passes when the sounding counts follow the curve (1 < 3 < 5 > 1)", () => {
    const result = checkHero5({ context: arrangedContext([1, 3, 5, 1]) });
    expect(result.failures).toEqual([]);
    expect(result.pass).toBe(true);
  });

  it("fails when the hook is not fuller than the intro", () => {
    const result = checkHero5({ context: arrangedContext([3, 3, 3, 1]) });
    expect(result.pass).toBe(false);
    expect(result.failures.join("\n")).toMatch(/Hook.*Intro/);
  });

  it("fails when a fixture section is missing", () => {
    const ctx = arrangedContext([1, 3, 5, 1]) as {
      project: { sections: { name: string }[] };
    };
    ctx.project.sections = ctx.project.sections.filter(
      (s) => s.name !== "Verse",
    );
    const result = checkHero5({ context: ctx });
    expect(result.pass).toBe(false);
    expect(result.failures.join("\n")).toMatch(/missing the "Verse" section/);
  });
});

describe("checkLiveUnchanged", () => {
  it("passes on identical snapshots and fails on a live mute flip", () => {
    const before = seededContext();
    expect(checkLiveUnchanged(before, seededContext()).pass).toBe(true);
    const after = seededContext() as {
      project: { tracks: { clips: { muted: boolean }[] }[] };
    };
    after.project.tracks[0].clips[0].muted = true;
    const result = checkLiveUnchanged(before, after);
    expect(result.pass).toBe(false);
    expect(result.failures.join("\n")).toMatch(/flipped muted/);
  });
});
