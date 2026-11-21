/**
 * Scripted plan for hero prompt 1 — "Chop this loop into a playable
 * kit" — replayed by the scripted provider (`--provider scripted
 * --model hero1`) so evals exercise the full agent loop with no LLM.
 *
 * Ids are never hard-coded: each step pulls what it needs out of the
 * previous tool results — the audio id out of `get_context` (the file
 * the audio clip's take references), the track id out of `add_track`,
 * and the slice count + root key out of a fresh context read after
 * `auto_slice`. Steps that need two earlier ids get a piggybacked
 * `get_context` in the step before (safe: the parallel dispatch only
 * reads state the sibling call doesn't touch).
 */
import type {
  ScriptedPlan,
  ScriptedStepContext,
  ScriptedToolCall,
} from "../scripted";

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
    if (o !== null && Array.isArray(obj(o.project)?.tracks)) return o;
  }
  return null;
};

/** First tool result carrying a string `key`. */
const idResult = (ctx: ScriptedStepContext, key: string): string | null => {
  for (const r of ctx.lastToolResults) {
    const id = str(obj(r)?.[key]);
    if (id !== null) return id;
  }
  return null;
};

const tracksOf = (context: Record<string, unknown>): unknown[] => {
  const project = obj(context.project) ?? {};
  return Array.isArray(project.tracks) ? project.tracks : [];
};

/**
 * The loop to chop: the audio id a clip's active take references, else
 * the only imported file in `project.audio`.
 */
const loopAudioId = (context: Record<string, unknown>): string | null => {
  for (const t of tracksOf(context)) {
    const track = obj(t);
    const clips =
      track !== null && Array.isArray(track.clips) ? track.clips : [];
    for (const c of clips) {
      const clip = obj(c);
      if (clip === null || clip.type !== "audio_clip") continue;
      const takes = Array.isArray(clip.takes) ? clip.takes : [];
      const active = typeof clip.active === "number" ? clip.active : 0;
      const take = obj(takes[active]) ?? obj(takes[0]);
      const audio = str(take?.audio);
      if (audio !== null) return audio;
    }
  }
  const audio = obj(obj(context.project)?.audio) ?? {};
  const ids = Object.keys(audio);
  return ids.length === 1 ? ids[0] : null;
};

interface SlicerInfo {
  track: string;
  rootKey: number;
  markers: number[];
}

/** The first track running a slicer instrument, from a context reply. */
const slicerOf = (context: Record<string, unknown>): SlicerInfo | null => {
  for (const t of tracksOf(context)) {
    const track = obj(t);
    const kind = obj(track?.kind);
    const inst = obj(kind?.instrument);
    const id = str(track?.id);
    if (kind?.type !== "instrument" || inst?.type !== "slicer" || id === null) {
      continue;
    }
    const raw = Array.isArray(inst.markers_sec) ? inst.markers_sec : [];
    const markers = raw.filter(
      (m): m is number => typeof m === "number" && Number.isFinite(m),
    );
    return {
      track: id,
      rootKey: typeof inst.root_key === "number" ? inst.root_key : 36,
      markers,
    };
  }
  return null;
};

const NO_LOOP = {
  text: "I can't find an imported loop to chop — import the audio onto an audio track first.",
};

const STUCK = {
  text: "A previous tool call did not return the id I need.",
};

/** Steps the slices are lit on, spread across the 16-step bar. */
const stepFor = (i: number, n: number): number =>
  Math.round(((i + 1) * 16) / (n + 1));

export const hero1Plan: ScriptedPlan = [
  // Look before touching: which audio file is the loop?
  { toolCalls: [{ name: "get_context", args: {} }] },

  // One new instrument track for the kit; the re-read context rides
  // along so the next step sees both the new track_id and the audio id.
  (ctx) => {
    const context = contextResult(ctx);
    const audioId = context === null ? null : loopAudioId(context);
    if (audioId === null) return NO_LOOP;
    return {
      toolCalls: [
        { name: "add_track", args: { kind: "instrument" } },
        { name: "get_context", args: {} },
      ],
    };
  },

  // Point the new track's slicer at the loop.
  (ctx) => {
    const track = idResult(ctx, "track_id");
    const context = contextResult(ctx);
    const audioId = context === null ? null : loopAudioId(context);
    if (track === null || audioId === null) return STUCK;
    return {
      toolCalls: [
        {
          name: "set_instrument",
          args: { track, preset: "slicer", audio: audioId },
        },
      ],
    };
  },

  // Chop at the real transients.
  (ctx) => {
    const track = idResult(ctx, "track_id");
    return track === null
      ? STUCK
      : {
          toolCalls: [
            { name: "auto_slice", args: { track, method: "transients" } },
          ],
        };
  },

  // A bar of steps to play the slices from; the re-read context names
  // the slicer again for the step after.
  (ctx) => {
    const track = idResult(ctx, "track_id");
    return track === null
      ? STUCK
      : {
          toolCalls: [
            { name: "create_pattern", args: { track } },
            { name: "get_context", args: {} },
          ],
        };
  },

  // Place the pattern at tick 0 and light one step per slice row
  // (slice i plays at root_key + i).
  (ctx) => {
    const pattern = idResult(ctx, "pattern_id");
    const context = contextResult(ctx);
    const slicer = context === null ? null : slicerOf(context);
    if (pattern === null || slicer === null) return STUCK;
    if (slicer.markers.length === 0) {
      return {
        text: "auto_slice found no transients to slice at — the loop has no markers to play.",
      };
    }
    const n = slicer.markers.length;
    const toolCalls: ScriptedToolCall[] = [
      {
        name: "add_pattern_clip",
        args: { track: slicer.track, pattern, start: 0 },
      },
    ];
    for (let i = 0; i < n; i++) {
      toolCalls.push({
        name: "toggle_step",
        args: { pattern, key: slicer.rootKey + i, step: stepFor(i, n) },
      });
    }
    // One last context read so the next step can name the track — the
    // add_pattern_clip/toggle_step replies don't carry track_id.
    toolCalls.push({ name: "get_context", args: {} });
    return { toolCalls };
  },

  // Verify: an offline render of just the result track should show an
  // onset per lit step.
  (ctx) => {
    const context = contextResult(ctx);
    const track = context === null ? null : (slicerOf(context)?.track ?? null);
    return track === null
      ? STUCK
      : {
          toolCalls: [
            {
              name: "render_and_analyze",
              args: {
                tracks: [track],
                features: ["peak_db", "onsets", "duration"],
              },
            },
          ],
        };
  },

  {
    text:
      "Chopped the loop at its transients into a slicer instrument — " +
      "every slice sits on its own step-sequencer row with a step lit, " +
      "so it plays right away and stays playable from the grid.",
  },
];
