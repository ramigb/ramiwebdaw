/**
 * Scripted plan for hero prompt 5 — "Arrange my loops into a full song
 * following this energy curve" — replayed by the scripted provider
 * (`--provider scripted --model hero5`) so evals exercise the full
 * agent loop with no LLM.
 *
 * The fixture already has the loops, the sections AND the drawn curve:
 * the plan reads the context only to check the three ingredients are
 * there (and to say what's missing when they aren't), then hands the
 * arrangement to `fill_from_curve`, which writes it into a NEW branch.
 * Ids are never hard-coded — the branch name comes out of the fill's
 * own reply.
 *
 * The turn runs inside begin_tx/end_tx and `switch_branch` is refused
 * while a transaction is open, so the plan NEVER switches branches —
 * it names the new branch and tells the user to switch to it to
 * listen.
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

export const hero5Plan: ScriptedPlan = [
  // Look before touching: are there sections, a drawn curve and loops?
  // `full:true` — the capped context can collapse tracks to {id,name},
  // hiding the clips this step checks for.
  { toolCalls: [{ name: "get_context", args: { full: true } }] },

  // All three in place → one fill_from_curve call does the arranging;
  // its reply names the new branch.
  (ctx) => {
    const context = contextResult(ctx);
    const project = obj(context?.project) ?? {};
    const sections = Array.isArray(project.sections) ? project.sections : [];
    if (sections.length === 0) {
      return {
        text: "There are no sections to shape the song around — mark out the song's sections on the ruler first, then I can arrange to them.",
      };
    }
    const energy = Array.isArray(project.energy) ? project.energy : [];
    if (energy.length === 0) {
      return {
        text: "There's no energy curve to follow — draw one on the energy lane under the ruler first.",
      };
    }
    const tracks = Array.isArray(project.tracks) ? project.tracks : [];
    const hasClips = tracks.some((t) => {
      const clips = obj(t)?.clips;
      return Array.isArray(clips) && clips.length > 0;
    });
    if (!hasClips) {
      return {
        text: "No track has a loop to arrange — put the loops on the timeline first.",
      };
    }
    return { toolCalls: [{ name: "fill_from_curve", args: {} }] };
  },

  // Name the new branch and point the user at it — the plan cannot
  // switch branches itself (the turn's transaction is still open).
  (ctx) => {
    let name: string | null = null;
    let errMsg: string | null = null;
    for (const r of ctx.lastToolResults) {
      const o = obj(r);
      if (o === null) continue;
      if (str(o.branch_id) !== null && str(o.name) !== null) {
        name = str(o.name);
      }
      const e = str(obj(o.error)?.message);
      if (e !== null) errMsg = e;
    }
    if (name === null) {
      return {
        text:
          errMsg === null
            ? "fill_from_curve didn't come back with a branch — nothing was arranged."
            : `fill_from_curve couldn't arrange the song: ${errMsg}`,
      };
    }
    return {
      text:
        `I arranged your loops into a full song following your energy ` +
        `curve — sparse where it dips, everything playing through the ` +
        `hook. The arrangement is on a new branch called "${name}" ` +
        `(your current branch is untouched) — switch to it to listen.`,
    };
  },
];
