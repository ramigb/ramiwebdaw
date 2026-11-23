/**
 * Scripted plan for "another bassline" — the M6-9 rewrite rule made
 * concrete: the agent never overwrites a pattern the user wants changed,
 * it grows the slot's stack. Replayed by the scripted provider
 * (`--provider scripted --model another-bassline`) so evals and stories
 * exercise the full agent loop with no LLM.
 *
 * Ids are never hard-coded: the bass slot comes out of `get_context`
 * (the slot a bass-role track's pattern clips play, or its first slot),
 * `get_slot` reads the stack, `add_alternative` returns the new pattern
 * id, `get_pattern` reads its length, and `scale_notes` spells the
 * in-key pitches — so the replay works on any project with a bass
 * track, whatever its key or pattern length.
 *
 * The line (per bar, PPQ 960): the key's root on the downbeat, a ghost
 * repeat on the "and" of 2, the fifth on beat 3, the octave on beat 4,
 * and an in-key approach step leading into the next bar.
 */
import type { ScriptedPlan, ScriptedStepContext } from "../scripted";

/** Ticks in one 4/4 bar (PPQ 960). */
const BAR = 3840;
/** scale_notes bounds covering the bass range (C1–C3). */
const SCALE_LOW = 24;
const SCALE_HIGH = 48;

/** Root name → pitch class; scale_notes spells roots with sharps or flats by key. */
const PITCH_CLASS: Record<string, number> = {
  C: 0,
  "C#": 1,
  D: 2,
  "D#": 3,
  E: 4,
  F: 5,
  "F#": 6,
  G: 7,
  "G#": 8,
  A: 9,
  "A#": 10,
  B: 11,
  Db: 1,
  Eb: 3,
  Gb: 6,
  Ab: 8,
  Bb: 10,
};

const obj = (v: unknown): Record<string, unknown> | null =>
  typeof v === "object" && v !== null ? (v as Record<string, unknown>) : null;

const str = (v: unknown): string | null =>
  typeof v === "string" && v.length > 0 ? v : null;

const num = (v: unknown): number | null =>
  typeof v === "number" && Number.isFinite(v) ? v : null;

/** The single result of the previous step, as an object. */
const lastResult = (ctx: ScriptedStepContext): Record<string, unknown> =>
  obj(ctx.lastToolResults.at(-1)) ?? {};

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

/** The `get_slot` reply of the previous step, if it ran. */
const slotResult = (
  ctx: ScriptedStepContext,
): Record<string, unknown> | null => {
  for (const r of ctx.lastToolResults) {
    const o = obj(r);
    if (o !== null && str(o.slot_id) !== null && Array.isArray(o.variants)) {
      return o;
    }
  }
  return null;
};

/** The inner pattern of the previous step's `get_pattern` reply. */
const patternResult = (
  ctx: ScriptedStepContext,
): Record<string, unknown> | null => {
  for (const r of ctx.lastToolResults) {
    const p = obj(obj(r)?.pattern);
    if (p !== null && str(p.id) !== null) return p;
  }
  return null;
};

/** The `scale_notes` reply of the previous step, if it ran. */
const scaleResult = (
  ctx: ScriptedStepContext,
): { rootPc: number; keys: number[] } | null => {
  for (const r of ctx.lastToolResults) {
    const o = obj(r);
    if (
      o !== null &&
      typeof o.root === "string" &&
      typeof o.scale === "string" &&
      Array.isArray(o.notes)
    ) {
      const keys = (o.notes as unknown[])
        .map((n) => num(obj(n)?.key))
        .filter((k): k is number => k !== null)
        .sort((a, b) => a - b);
      const rootPc =
        PITCH_CLASS[o.root as string] ?? (keys.length > 0 ? keys[0] % 12 : 0);
      return { rootPc, keys };
    }
  }
  return null;
};

/**
 * The slot holding the bassline: the slot a pattern clip on the
 * bass-role track plays, else the track's first slot. The bass track
 * is the one with role "bass", else named like a bass ("808").
 */
const bassSlotId = (context: Record<string, unknown>): string | null => {
  const project = obj(context.project) ?? {};
  const tracks = (Array.isArray(project.tracks) ? project.tracks : [])
    .map(obj)
    .filter((t): t is NonNullable<typeof t> => t !== null);
  const slots = obj(project.slots) ?? {};
  const bass =
    tracks.find((t) => t.role === "bass") ??
    tracks.find((t) => /bass|808/i.test(str(t.name) ?? ""));
  const bassTrackId = str(bass?.id);
  if (bass === null || bassTrackId === null || bass === undefined) {
    return null;
  }
  const clips = Array.isArray(bass.clips) ? bass.clips : [];
  for (const c of clips) {
    const slot = str(obj(c)?.slot);
    if (slot !== null && slots[slot] !== undefined) return slot;
  }
  for (const [slotId, slotValue] of Object.entries(slots)) {
    if (obj(slotValue)?.track === bassTrackId) return slotId;
  }
  return null;
};

interface BassNote {
  key: number;
  start: number;
  len: number;
  vel: number;
}

/**
 * One bar per BAR ticks of pattern, all pitches from `scale_notes`:
 * root on the downbeat, a quiet ghost on the "and" of 2, the fifth on
 * beat 3, the octave on beat 4, and the in-key step just below the
 * octave walking into the next bar.
 */
const bassline = (
  scale: { rootPc: number; keys: number[] },
  length: number,
): BassNote[] => {
  const keys = scale.keys;
  const root = keys.find((k) => k % 12 === scale.rootPc) ?? keys[0];
  const near = (target: number): number =>
    keys.reduce((a, b) =>
      Math.abs(b - target) < Math.abs(a - target) ? b : a,
    );
  const fifth = near(root + 7);
  const octave = near(root + 12);
  const approach = keys.filter((k) => k < octave).at(-1) ?? root;
  const notes: BassNote[] = [];
  for (let at = 0; at < length; at += BAR) {
    notes.push(
      { key: root, start: at, len: 960, vel: 1.0 },
      { key: root, start: at + 1440, len: 240, vel: 0.6 },
      { key: fifth, start: at + 1920, len: 960, vel: 0.85 },
      { key: octave, start: at + 2880, len: 480, vel: 0.8 },
      { key: approach, start: at + 3360, len: 480, vel: 0.7 },
    );
  }
  return notes.filter((n) => n.start < length);
};

const STUCK = { text: "A previous tool call did not return what I need." };
const NO_BASS = {
  text: "I can't find a bass track — there's no bassline to make another of.",
};

export const anotherBasslinePlan: ScriptedPlan = [
  // Look before touching: which slot holds the current bassline?
  { toolCalls: [{ name: "get_context", args: {} }] },

  // Read the stack the bassline lives on.
  (ctx) => {
    const context = contextResult(ctx);
    const slot = context === null ? null : bassSlotId(context);
    if (slot === null) return NO_BASS;
    return { toolCalls: [{ name: "get_slot", args: { slot } }] };
  },

  // Rewrite = add: a blank alternative, same length and rows, made active.
  (ctx) => {
    const slot = str(slotResult(ctx)?.slot_id);
    if (slot === null) return STUCK;
    return {
      toolCalls: [{ name: "add_alternative", args: { slot, from: "empty" } }],
    };
  },

  // The new pattern's length plus the project key's bass-range notes.
  (ctx) => {
    const pattern = str(lastResult(ctx).pattern_id);
    if (pattern === null) return STUCK;
    return {
      toolCalls: [
        { name: "get_pattern", args: { pattern } },
        { name: "scale_notes", args: { low: SCALE_LOW, high: SCALE_HIGH } },
      ],
    };
  },

  // The new line lands on the NEW pattern — the old one is untouched.
  (ctx) => {
    const pattern = patternResult(ctx);
    const scale = scaleResult(ctx);
    const id = str(pattern?.id);
    if (id === null || scale === null || scale.keys.length === 0) {
      return STUCK;
    }
    const notes = bassline(scale, num(pattern?.length_ticks) ?? BAR);
    if (notes.length === 0) {
      return { text: "The new pattern is too short to fit a bassline." };
    }
    return { toolCalls: [{ name: "add_notes", args: { pattern: id, notes } }] };
  },

  {
    text:
      "Added a fresh bassline as a new alternative — it's the active " +
      "version now and the original is untouched on the stack. Flip " +
      "back with [ ] or the stack badge.",
  },
];
