/**
 * Scripted plan for hero prompt 3 part 2 — "add a bassline that follows
 * these chords: Am F C G, one bar each" — replayed by the scripted
 * provider (`--provider scripted --model hero3-part2`) so evals and
 * stories exercise the full agent loop with no LLM.
 *
 * Ids are never hard-coded: `create_pattern` threads `add_track`'s
 * returned `track_id` through, and the `add_notes` step re-reads
 * `get_context` to find the pattern on the new synth track's slot. The
 * chord list is parsed out of the prompt text, and every pitch comes
 * from the core's own spelling queries — `chord_notes` for the roots
 * and chord tones, `scale_notes` for the in-key approach notes — never
 * a hard-coded table.
 *
 * The line (4 bars, octave 1–2, 808 range): chord root on every
 * downbeat, the fifth on beat 3, the root an octave up on beat 4, and
 * an in-key step on the "and" of 4 walking toward the next chord.
 */
import type { ScriptedPlan, ScriptedStepContext } from "../scripted";
import type { ScriptedToolCall } from "../scripted";

/** Ticks in one 4/4 bar (PPQ 960). */
const BAR = 3840;
/** The chord_notes octave — puts roots at MIDI 24+pc (octave 1). */
const OCTAVE = 1;
/** scale_notes bounds covering the whole bassline (C1–C3). */
const SCALE_LOW = 24;
const SCALE_HIGH = 48;

const CHORD_TOKEN =
  /^[A-G][#b]?(m7b5|maj7|dim7|add9|sus2|sus4|aug|dim|m6|m7|m|6|7|9)?$/;

const obj = (v: unknown): Record<string, unknown> | null =>
  typeof v === "object" && v !== null ? (v as Record<string, unknown>) : null;

const str = (v: unknown): string | null =>
  typeof v === "string" && v.length > 0 ? v : null;

const num = (v: unknown): number | null =>
  typeof v === "number" && Number.isFinite(v) ? v : null;

/** Chord symbols mentioned after the word "chord" in the prompt. */
const promptChords = (prompt: string): string[] => {
  const at = prompt.toLowerCase().indexOf("chord");
  const tail = at === -1 ? prompt : prompt.slice(at + "chord".length);
  return tail.split(/[\s,;:.]+/).filter((t) => CHORD_TOKEN.test(t));
};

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

/** `chord_notes` replies in this step's results, in call order. */
const chordResults = (
  ctx: ScriptedStepContext,
): { root: number; tones: number[] }[] =>
  ctx.lastToolResults
    .map(obj)
    .filter(
      (o): o is NonNullable<typeof o> =>
        o !== null && num(o.root_key) !== null && Array.isArray(o.notes),
    )
    .map((o) => ({
      root: num(o.root_key) ?? 0,
      tones: (o.notes as unknown[])
        .map((n) => num(obj(n)?.key))
        .filter((k): k is number => k !== null),
    }));

/** The MIDI keys `scale_notes` returned this step, if it ran. */
const scaleKeys = (ctx: ScriptedStepContext): number[] => {
  for (const r of ctx.lastToolResults) {
    const o = obj(r);
    if (
      o !== null &&
      o.root_key === undefined &&
      typeof o.root === "string" &&
      typeof o.scale === "string" &&
      Array.isArray(o.notes)
    ) {
      return (o.notes as unknown[])
        .map((n) => num(obj(n)?.key))
        .filter((k): k is number => k !== null)
        .sort((a, b) => a - b);
    }
  }
  return [];
};

/**
 * The active pattern of the newest synth track (the 808 this plan just
 * appended — `add_track` defaults to the end of the track list).
 */
const bassPatternId = (context: Record<string, unknown>): string | null => {
  const project = obj(context.project) ?? {};
  const tracks = (Array.isArray(project.tracks) ? project.tracks : [])
    .map(obj)
    .filter((t): t is NonNullable<typeof t> => t !== null);
  const slots = obj(project.slots) ?? {};
  const patterns = obj(project.patterns) ?? {};
  for (let i = tracks.length - 1; i >= 0; i--) {
    const kind = obj(tracks[i].kind);
    if (obj(kind?.instrument)?.type !== "synth") continue;
    const trackId = str(tracks[i].id);
    for (const slotValue of Object.values(slots)) {
      const slot = obj(slotValue);
      if (slot === null || (trackId !== null && slot.track !== trackId)) {
        continue;
      }
      const variants = Array.isArray(slot.variants) ? slot.variants : [];
      const active = typeof slot.active === "number" ? slot.active : 0;
      const id = str(variants[active]) ?? str(variants[0]);
      if (id !== null && patterns[id] !== undefined) return id;
    }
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
 * One bar of the line: root on the downbeat, fifth on beat 3, octave
 * on beat 4, and the nearest in-key note below the next chord's root
 * on the "and" of 4. `pick` prefers in-key candidates; when
 * `scale_notes` failed the set is empty and it falls back to chord
 * tones, which are diatonic for the hero prompt's chords.
 */
const bassline = (
  chords: { root: number; tones: number[] }[],
  scale: number[],
): BassNote[] => {
  const inKey = new Set(scale);
  const pick = (...candidates: number[]): number =>
    candidates.find((k) => inKey.has(k)) ?? candidates[0];
  const approachTo = (target: number): number =>
    scale.filter((k) => k < target).at(-1) ??
    scale.find((k) => k > target) ??
    target;
  const notes: BassNote[] = [];
  chords.forEach((chord, bar) => {
    const root = chord.root;
    const fifth = chord.tones[2] ?? root + 7;
    const next = chords[(bar + 1) % chords.length].root;
    notes.push(
      { key: root, start: bar * BAR, len: 1440, vel: 1.0 },
      {
        key: pick(fifth, root + 12, root),
        start: bar * BAR + 1920,
        len: 960,
        vel: 0.85,
      },
      {
        key: pick(root + 12, fifth, root),
        start: bar * BAR + 2880,
        len: 480,
        vel: 0.8,
      },
      { key: approachTo(next), start: bar * BAR + 3360, len: 480, vel: 0.7 },
    );
  });
  return notes;
};

const STUCK = { text: "A previous tool call did not return what I need." };
const NO_CHORDS = { text: "I can't find the chord list in the prompt." };

export const hero3Part2Plan: ScriptedPlan = [
  // Look before touching: key, tracks, and what's already there.
  { toolCalls: [{ name: "get_context", args: {} }] },

  // A mono gliding sine bass — the 808 preset, named "808" by default.
  {
    toolCalls: [
      {
        name: "add_track",
        args: { kind: "instrument", instrument_preset: "808" },
      },
    ],
  },

  // One slot + one empty pattern on the new track, one bar per chord.
  (ctx) => {
    const track = str(lastResult(ctx).track_id);
    const chords = promptChords(ctx.prompt);
    if (track === null) return STUCK;
    if (chords.length === 0) return NO_CHORDS;
    return {
      toolCalls: [
        {
          name: "create_pattern",
          args: { track, length_ticks: chords.length * BAR },
        },
      ],
    };
  },

  // The core spells every pitch: chord roots/tones at 808 octave, the
  // in-key notes for the approach steps, and fresh context so the new
  // pattern's id comes from the doc, not memory.
  (ctx): { toolCalls: ScriptedToolCall[] } => {
    const chords = promptChords(ctx.prompt);
    return {
      toolCalls: [
        ...chords.map((chord): ScriptedToolCall => ({
          name: "chord_notes",
          args: { chord, octave: OCTAVE },
        })),
        {
          name: "scale_notes",
          args: { low: SCALE_LOW, high: SCALE_HIGH },
        },
        { name: "get_context", args: {} },
      ],
    };
  },

  // One add_notes with the whole 4-bar line.
  (ctx) => {
    const context = contextResult(ctx);
    const pattern = context === null ? null : bassPatternId(context);
    if (pattern === null) {
      return { text: "I can't find a pattern on the new 808 track." };
    }
    const chords = chordResults(ctx);
    if (chords.length === 0) return STUCK;
    const notes = bassline(chords, scaleKeys(ctx));
    return { toolCalls: [{ name: "add_notes", args: { pattern, notes } }] };
  },

  (ctx) => {
    const chords = promptChords(ctx.prompt);
    const list = chords.length > 0 ? chords.join(" ") : "the chords";
    return {
      text:
        `Added an 808 bassline following ${list}: the chord root lands ` +
        "on every bar's downbeat, fifths hit beat 3, octave pops on " +
        "beat 4, and in-key steps walk into each next chord.",
    };
  },
];
