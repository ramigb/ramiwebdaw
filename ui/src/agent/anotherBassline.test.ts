/**
 * The "another bassline" scripted plan on the fake transport: asking for
 * another bassline must GROW the slot's stack, never overwrite — the new
 * alternative becomes active, the old pattern's notes stay untouched,
 * no destructive tool call leaves the plan, and the whole turn lands
 * inside one begin_tx…end_tx group (the single undo step the core gives
 * every agent turn).
 */
import { describe, expect, it } from "vitest";
import type { DispatchOptions, DispatchResult } from "../transport/transport";
import { FakeTransport } from "../transport/fake";
import { runTurn, type AgentEvent } from "./loop";
import { createModel } from "./providers";

const PROMPT = "another bassline";

/** Commands that would overwrite or delete instead of adding. */
const FORBIDDEN = new Set([
  "remove_notes",
  "update_notes",
  "delete_clips",
  "remove_alternative",
  "clean_stack",
  "remove_track",
]);

interface RecordedCall {
  name: string;
  args: Record<string, unknown>;
}

/** FakeTransport plus a dispatch log — the test sees every command the
 * plan sent. */
class SpyTransport extends FakeTransport {
  readonly calls: RecordedCall[] = [];
  dispatch(cmd: unknown, opts?: DispatchOptions): Promise<DispatchResult> {
    const c = cmd as { cmd: string; args?: Record<string, unknown> };
    this.calls.push({ name: c.cmd, args: c.args ?? {} });
    return super.dispatch(cmd, opts);
  }
}

interface SlotReply {
  slot_id: string;
  track: string;
  active: number;
  variants: { index: number; pattern_id: string; note_count: number }[];
}

interface PatternReply {
  id: string;
  length_ticks: number;
  notes: { id: string; key: number; start: number; len: number }[];
}

const getSlot = async (t: SpyTransport, slot: string): Promise<SlotReply> =>
  (await t.query({ query: "get_slot", args: { slot } })) as SlotReply;

const getPattern = async (
  t: SpyTransport,
  pattern: string,
): Promise<PatternReply> =>
  (
    (await t.query({ query: "get_pattern", args: { pattern } })) as {
      pattern: PatternReply;
    }
  ).pattern;

const must = async (
  r: Promise<DispatchResult>,
  what: string,
): Promise<Record<string, unknown>> => {
  const res = await r;
  if (!res.ok) throw new Error(`seed ${what} failed: ${res.error.message}`);
  return (res.value ?? {}) as Record<string, unknown>;
};

/** An 808 bass track with one noted pattern and a clip playing it. */
const seedBassProject = async (t: SpyTransport) => {
  const added = await must(
    t.dispatch({
      cmd: "add_track",
      args: { kind: "instrument", instrument_preset: "808" },
    }),
    "add_track",
  );
  const track = added.track_id as string;
  const created = await must(
    t.dispatch({ cmd: "create_pattern", args: { track } }),
    "create_pattern",
  );
  const pattern = created.pattern_id as string;
  const slot = created.slot_id as string;
  await must(
    t.dispatch({
      cmd: "add_notes",
      args: {
        pattern,
        notes: [
          { key: 24, start: 0, len: 960, vel: 0.9 },
          { key: 31, start: 1920, len: 960, vel: 0.8 },
        ],
      },
    }),
    "add_notes",
  );
  await must(
    t.dispatch({
      cmd: "add_pattern_clip",
      args: { track, slot, start: 0 },
    }),
    "add_pattern_clip",
  );
  return { track, pattern, slot };
};

const runAnotherBassline = async (t: SpyTransport) => {
  const events: AgentEvent[] = [];
  await runTurn({
    transport: t,
    model: createModel({ provider: "scripted", model: "another-bassline" }),
    system: "sys",
    prompt: PROMPT,
    onEvent: (e) => events.push(e),
  });
  return events;
};

describe("anotherBassline plan", () => {
  it("adds the new bassline to the stack and leaves the old pattern untouched", async () => {
    const t = new SpyTransport();
    const { pattern, slot } = await seedBassProject(t);
    const slotBefore = await getSlot(t, slot);
    const notesBefore = (await getPattern(t, pattern)).notes;
    t.calls.length = 0;

    const events = await runAnotherBassline(t);

    expect(events.filter((e) => e.type === "error")).toEqual([]);
    expect(events.at(-1)).toEqual({ type: "done", stopped: false });
    expect(events.filter((e) => e.type === "tool_result" && !e.ok)).toEqual([]);

    // The stack grew by exactly one alternative, and the new one is active.
    const slotAfter = await getSlot(t, slot);
    expect(slotAfter.variants).toHaveLength(slotBefore.variants.length + 1);
    expect(slotAfter.active).toBe(slotAfter.variants.length - 1);
    const newPatternId = slotAfter.variants.at(-1)?.pattern_id;
    expect(newPatternId).not.toBe(pattern);

    // The new bassline is written on the NEW pattern, inside its length.
    const newPattern = await getPattern(t, newPatternId as string);
    expect(newPattern.notes.length).toBeGreaterThan(0);
    for (const n of newPattern.notes) {
      expect(n.start).toBeGreaterThanOrEqual(0);
      expect(n.start).toBeLessThan(newPattern.length_ticks);
    }

    // The original pattern is byte-for-byte the same.
    expect((await getPattern(t, pattern)).notes).toEqual(notesBefore);

    // The plan added — it never overwrote or deleted.
    const names = t.calls.map((c) => c.name);
    expect(names).toContain("add_alternative");
    const addAlt = t.calls.find((c) => c.name === "add_alternative");
    expect(addAlt?.args).toMatchObject({ slot });
    expect(names.filter((n) => FORBIDDEN.has(n))).toEqual([]);

    // One undo step: every command the turn sent sits inside the single
    // begin_tx…end_tx group runTurn opens for it.
    expect(names[0]).toBe("begin_tx");
    expect(names.at(-1)).toBe("end_tx");
    expect(names.filter((n) => n === "begin_tx")).toHaveLength(1);
    expect(names.filter((n) => n === "end_tx")).toHaveLength(1);
  });

  it("says there is no bassline to remake when the project has no bass track", async () => {
    const t = new SpyTransport();
    const events = await runAnotherBassline(t);
    const names = t.calls.map((c) => c.name);
    expect(names).not.toContain("add_alternative");
    expect(names.filter((n) => FORBIDDEN.has(n))).toEqual([]);
    expect(events.filter((e) => e.type === "error")).toEqual([]);
    expect(events).toContainEqual({
      type: "text",
      delta:
        "I can't find a bass track — there's no bassline to make another of.",
    });
    expect(events.at(-1)).toEqual({ type: "done", stopped: false });
  });
});
