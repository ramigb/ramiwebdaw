/**
 * Scripted plan for hero prompt 4 — "Take the drums from this song and
 * make me a kit." — replayed by the scripted provider (`--provider
 * scripted --model hero4`) so the eval exercises the full agent loop
 * with no LLM.
 *
 * Flow: `get_context` finds the song's audio id (same lookup hero1 uses
 * for the loop) → `split_stems {stems:["drums"]}` → a polling step that
 * calls `job_status` once a second (`delayMs` + `repeat` while the job
 * is "running") → on "done" the drums stem's audio id comes out of
 * `result.tracks` and the hero1 flow runs on it: a slicer track →
 * `auto_slice` transients → a pattern with one lit step per slice on a
 * playlist clip.
 *
 * `hero4Plan` is a FACTORY, not a plan object: `scriptedModel` calls it
 * once per model so the closures below (poll count, drums audio id)
 * start fresh for every run — two runs can never share a job.
 */
import type {
  ScriptedPlan,
  ScriptedStepContext,
  ScriptedStepResult,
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
 * The song to split: the audio id a clip's active take references,
 * else the latest imported file in `project.audio` — the entry with
 * the highest `order` (0 = unknown on older contexts), ties on the
 * highest id, like core's `latest_audio`.
 */
const songAudioId = (context: Record<string, unknown>): string | null => {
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
  let best: string | null = null;
  let bestOrder = -1;
  for (const id of Object.keys(audio)) {
    const order = obj(audio[id])?.order;
    const o = typeof order === "number" && Number.isFinite(order) ? order : 0;
    if (o > bestOrder || (o === bestOrder && best !== null && id > best)) {
      best = id;
      bestOrder = o;
    }
  }
  return best;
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

/** A `job_status` reply in the last tool results (it carries `state`). */
const jobStatusOf = (
  ctx: ScriptedStepContext,
): Record<string, unknown> | null => {
  for (const r of ctx.lastToolResults) {
    const o = obj(r);
    if (o !== null && str(o.state) !== null) return o;
  }
  return null;
};

/** A tool-error reply `{error:{code,message}}` in the last results. */
const toolErrorOf = (ctx: ScriptedStepContext): string | null => {
  for (const r of ctx.lastToolResults) {
    const error = obj(obj(r)?.error);
    const message = str(error?.message);
    if (message !== null) return message;
  }
  return null;
};

/** The drums stem's audio id in a done `job_status` reply. */
const drumsStemAudioId = (status: Record<string, unknown>): string | null => {
  const tracks = obj(status.result)?.tracks;
  if (!Array.isArray(tracks)) return null;
  for (const t of tracks) {
    const o = obj(t);
    if (str(o?.stem) === "drums") return str(o?.audio_id);
  }
  return null;
};

const NO_SONG = {
  text: "I can't find an imported song to split — import the audio onto an audio track first.",
};

const STUCK = {
  text: "A previous tool call did not return the id I need.",
};

/** Give up polling after this many `job_status` calls (~30 s). */
const MAX_POLLS = 30;

/** Steps the slices are lit on, spread across the 16-step bar. */
const stepFor = (i: number, n: number): number =>
  Math.round(((i + 1) * 16) / (n + 1));

export function hero4Plan(pollDelayMs = 1000): ScriptedPlan {
  // Per-run state — fresh for every scriptedModel/createModel call.
  let polls = 0;
  let drumsAudio: string | null = null;

  /**
   * The polling step: re-runs on every model call (`repeat`) until the
   * split job leaves "running". First invocation sees the `split_stems`
   * reply `{job_id}`; later ones see `job_status` replies. Terminal
   * states don't repeat: "done" carries on with the kit build,
   * "error"/"cancelled"/30 polls ends the turn with a clear sentence.
   */
  const pollStep = (ctx: ScriptedStepContext): ScriptedStepResult => {
    const status = jobStatusOf(ctx);
    if (status !== null && str(status.state) !== "running") {
      if (str(status.state) === "done") {
        drumsAudio = drumsStemAudioId(status);
        if (drumsAudio === null) {
          return {
            text: "The stem split finished but produced no drums stem.",
          };
        }
        // The kit track: an instrument whose slicer plays the stem.
        return {
          toolCalls: [{ name: "add_track", args: { kind: "instrument" } }],
        };
      }
      return {
        text:
          str(status.state) === "error"
            ? `stem split failed: ${str(status.error) ?? "the split job reported an error"}`
            : "The stem split was cancelled before it finished.",
      };
    }
    const error = toolErrorOf(ctx);
    if (error !== null) {
      // e.g. split_stems answering model_missing when htdemucs isn't
      // downloaded — the message already names the fix.
      return { text: `stem split failed: ${error}` };
    }
    const jobId = idResult(ctx, "job_id");
    if (jobId === null) return STUCK;
    polls += 1;
    if (polls > MAX_POLLS) {
      return { text: `stem split did not finish in ${MAX_POLLS} polls` };
    }
    return {
      delayMs: pollDelayMs,
      repeat: true,
      toolCalls: [{ name: "job_status", args: { job_id: jobId } }],
    };
  };

  return [
    // Look before touching: which audio file is the song?
    { toolCalls: [{ name: "get_context", args: {} }] },

    // Split just the drums — faster to land, fewer tracks.
    (ctx) => {
      const context = contextResult(ctx);
      const audioId = context === null ? null : songAudioId(context);
      if (audioId === null) return NO_SONG;
      return {
        toolCalls: [
          {
            name: "split_stems",
            args: { audio: audioId, stems: ["drums"] },
          },
        ],
      };
    },

    // Poll the job once a second until it lands, then add the kit track.
    pollStep,

    // Point the new track's slicer at the drums stem.
    (ctx) => {
      const track = idResult(ctx, "track_id");
      if (track === null || drumsAudio === null) return STUCK;
      return {
        toolCalls: [
          {
            name: "set_instrument",
            args: { track, preset: "slicer", audio: drumsAudio },
          },
        ],
      };
    },

    // Chop at the real transients. Low sensitivity: a separated stem
    // keeps faint bleed (bass/pad note starts) that 0.5 slices as hits.
    (ctx) => {
      const track = idResult(ctx, "track_id");
      return track === null
        ? STUCK
        : {
            toolCalls: [
              {
                name: "auto_slice",
                args: { track, method: "transients", sensitivity: 0.1 },
              },
            ],
          };
    },

    // A bar of steps to play the slices from; the re-read context names
    // the slicer (and its fresh markers) for the step after.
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
          text: "auto_slice found no drum transients in the stem — nothing to chop.",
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
      return { toolCalls };
    },

    {
      text:
        "Split the drums out of the song onto their own track and " +
        "chopped them into a slicer kit — every slice sits on a lit " +
        "step of the pattern, so the kit plays right away and stays " +
        "playable from the grid.",
    },
  ];
}
