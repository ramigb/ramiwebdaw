/**
 * Scripted plan for hero prompt 2 — "Cut the silence and normalize my
 * vocal take" — replayed by the scripted provider (`--provider scripted
 * --model hero2`) so evals exercise the full agent loop with no LLM.
 *
 * Ids are never hard-coded: each step pulls the audio clip ids out of a
 * fresh `get_context` reply — first to strip the silence, then to
 * normalize whatever clips the strip left behind (a clip with nothing
 * silent survives, so the post-strip context names them all).
 */
import type { ScriptedPlan, ScriptedStepContext } from "../scripted";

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

/** Every audio clip id in a `get_context` reply, in timeline order. */
const audioClipIds = (context: Record<string, unknown>): string[] => {
  const project = obj(context.project) ?? {};
  const tracks = Array.isArray(project.tracks) ? project.tracks : [];
  const ids: { id: string; start: number }[] = [];
  for (const t of tracks) {
    const track = obj(t);
    const clips =
      track !== null && Array.isArray(track.clips) ? track.clips : [];
    for (const c of clips) {
      const clip = obj(c);
      if (clip === null || clip.type !== "audio_clip") continue;
      const id = str(clip.id);
      if (id !== null) {
        ids.push({
          id,
          start: typeof clip.start === "number" ? clip.start : 0,
        });
      }
    }
  }
  return ids.sort((a, b) => a.start - b.start).map((c) => c.id);
};

const NO_CLIPS = {
  text: "I can't find an audio clip to clean up — the take needs to be on an audio track first.",
};

export const hero2Plan: ScriptedPlan = [
  // Look before touching: which audio clips make up the take?
  { toolCalls: [{ name: "get_context", args: {} }] },

  // Cut the silent parts at strip_silence's defaults (threshold −50 dB,
  // min silence 200 ms, 10 ms pad, 5 ms fades).
  (ctx) => {
    const context = contextResult(ctx);
    const ids = context === null ? [] : audioClipIds(context);
    if (ids.length === 0) return NO_CLIPS;
    return { toolCalls: [{ name: "strip_silence", args: { ids } }] };
  },

  // Re-read context so the new clip ids come fresh, then normalize the
  // whole take to −1 dBFS in one call.
  { toolCalls: [{ name: "get_context", args: {} }] },
  (ctx) => {
    const context = contextResult(ctx);
    const ids = context === null ? [] : audioClipIds(context);
    if (ids.length === 0) {
      return { text: "strip_silence left no audio clips to normalize." };
    }
    return {
      toolCalls: [{ name: "normalize_clips", args: { ids, target_db: -1 } }],
    };
  },

  {
    text:
      "Cut the silent parts out of the take — one clip per phrase, each " +
      "with 5 ms fades — and normalized every piece to −1 dBFS. The " +
      "source file is untouched; undo rolls the whole thing back.",
  },
];
