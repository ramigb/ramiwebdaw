/**
 * Scripted plan for hero prompt 3 part 1 — "dusty boom-bap at 90 BPM with
 * swing" — replayed by the scripted provider (`--provider scripted
 * --model hero3`) so evals and stories exercise the full agent loop with
 * no LLM.
 *
 * Ids are never hard-coded: step 2 pulls the pattern sitting in the Drums
 * track's slot out of `get_context`, and the `get_pattern` check re-reads
 * context so the id comes fresh each replay.
 *
 * The grid (16 steps/bar, 240 ticks/step): kick on 1 and the "and" of 3
 * (steps 0, 8) plus a quiet ghost on step 10, snare on beats 2 and 4
 * (steps 4, 12), closed hat on every 8th (even steps).
 */
import type { ScriptedPlan, ScriptedStepContext } from "../scripted";
import type { ScriptedToolCall } from "../scripted";

const KICK = 36;
const SNARE = 38;
const HAT_CLOSED = 42;
const SWING = 0.3;

const obj = (v: unknown): Record<string, unknown> | null =>
  typeof v === "object" && v !== null ? (v as Record<string, unknown>) : null;

const str = (v: unknown): string | null =>
  typeof v === "string" && v.length > 0 ? v : null;

/** First tool result that looks like a `get_context` reply. */
const contextResult = (
  ctx: ScriptedStepContext,
): Record<string, unknown> | null => {
  for (const r of ctx.lastToolResults) {
    const o = obj(r);
    if (o !== null && obj(o.project)?.patterns !== undefined) return o;
  }
  return null;
};

/** The active pattern of the slot sitting on the Drums track. */
const drumPatternId = (ctx: ScriptedStepContext): string | null => {
  const project = obj(contextResult(ctx)?.project) ?? {};
  const tracks = Array.isArray(project.tracks) ? project.tracks : [];
  const drums = tracks
    .map(obj)
    .filter((t): t is NonNullable<typeof t> => t !== null)
    .find((t) => t.role === "drums" || t.name === "Drums");
  const drumTrackId = str(drums?.id);
  const slots = obj(project.slots) ?? {};
  for (const slotValue of Object.values(slots)) {
    const slot = obj(slotValue);
    if (slot === null || (drumTrackId !== null && slot.track !== drumTrackId)) {
      continue;
    }
    const variants = Array.isArray(slot.variants) ? slot.variants : [];
    const active = typeof slot.active === "number" ? slot.active : 0;
    const id = str(variants[active]) ?? str(variants[0]);
    if (id !== null) return id;
  }
  return null;
};

const step = (
  pattern: string,
  key: number,
  at: number,
  vel?: number,
): ScriptedToolCall => ({
  name: "toggle_step",
  args:
    vel === undefined
      ? { pattern, key, step: at }
      : { pattern, key, step: at, vel },
});

const STUCK = { text: "I can't find a drum pattern on the Drums track." };

export const hero3Plan: ScriptedPlan = [
  // Look before touching: which pattern lives on the Drums track?
  { toolCalls: [{ name: "get_context", args: {} }] },

  // Tempo, swing, and the whole grid — all independent calls in one step.
  (ctx) => {
    const pattern = drumPatternId(ctx);
    if (pattern === null) return STUCK;
    return {
      toolCalls: [
        { name: "set_tempo", args: { bpm: 90 } },
        { name: "set_swing", args: { pattern, amount: SWING } },
        step(pattern, KICK, 0),
        step(pattern, KICK, 8),
        step(pattern, KICK, 10, 0.45), // ghost
        step(pattern, SNARE, 4),
        step(pattern, SNARE, 12),
        ...[0, 2, 4, 6, 8, 10, 12, 14].map((s) => step(pattern, HAT_CLOSED, s)),
      ],
    };
  },

  // Re-read context so the pattern id is fresh, then check the work.
  { toolCalls: [{ name: "get_context", args: {} }] },
  (ctx) => {
    const pattern = drumPatternId(ctx);
    if (pattern === null) return STUCK;
    return { toolCalls: [{ name: "get_pattern", args: { pattern } }] };
  },
  {
    text:
      "Laid down a boom-bap grid at 90 BPM with swing 0.3: kick on 1 and the " +
      '"and" of 3 plus a ghost hit, snare on beats 2 and 4, closed hats on ' +
      "every 8th note.",
  },
];
