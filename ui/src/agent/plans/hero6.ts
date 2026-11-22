/**
 * Scripted plan for hero prompt 6 — "Turn my humming into a synth
 * lead." — replayed by the scripted provider (`--provider scripted
 * --model hero6`) so the eval exercises the full agent loop with no
 * LLM.
 *
 * The fixture already has the sung take on an audio track and a Synth
 * track for the lead: the plan reads the context only to find the two
 * ids `hum_to_notes` needs — the Synth track and the audio id the
 * track's clip points at (never hard-coded; when either is missing it
 * says exactly what and stops). Then ONE `hum_to_notes` call
 * transcribes the take into a NEW alternative on the track's slot —
 * `key_snap` stays at its default (true), so every note lands in the
 * project key (the fixture is 120 BPM C major). The reply names the
 * new pattern id, or the tool's own error when it failed.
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

const tracksOf = (context: Record<string, unknown>): unknown[] => {
  const project = obj(context.project) ?? {};
  return Array.isArray(project.tracks) ? project.tracks : [];
};

/**
 * The track the lead lands on: the first melodic instrument track —
 * a Synth, like checkHero6's target (`kind.type` "instrument" whose
 * `instrument.type` is "synth").
 */
const synthTrackId = (context: Record<string, unknown>): string | null => {
  for (const t of tracksOf(context)) {
    const track = obj(t);
    const kind = obj(track?.kind);
    if (kind?.type === "instrument" && obj(kind.instrument)?.type === "synth") {
      const id = str(track?.id);
      if (id !== null) return id;
    }
  }
  return null;
};

/** A clip's audio id: the flat `audio` get_context adds, else the active take's. */
const clipAudioId = (clip: Record<string, unknown>): string | null => {
  const flat = str(clip.audio);
  if (flat !== null) return flat;
  const takes = Array.isArray(clip.takes) ? clip.takes : [];
  const active = typeof clip.active === "number" ? clip.active : 0;
  const take = obj(takes[active]) ?? obj(takes[0]);
  return str(take?.audio);
};

/**
 * The take to transcribe: the audio id an `audio_clip` on the timeline
 * references (same lookup hero4 uses for the song), else the only
 * imported file in `project.audio`.
 */
const humAudioId = (context: Record<string, unknown>): string | null => {
  for (const t of tracksOf(context)) {
    const track = obj(t);
    const clips =
      track !== null && Array.isArray(track.clips) ? track.clips : [];
    for (const c of clips) {
      const clip = obj(c);
      if (clip === null || clip.type !== "audio_clip") continue;
      const audio = clipAudioId(clip);
      if (audio !== null) return audio;
    }
  }
  const audio = obj(obj(context.project)?.audio) ?? {};
  const ids = Object.keys(audio);
  return ids.length === 1 ? ids[0] : null;
};

export const hero6Plan: ScriptedPlan = [
  // Look before touching: which track is the lead's home and which
  // audio is the humming? `full:true` — the capped context can
  // collapse tracks to {id,name}, hiding the clips and instrument.
  { toolCalls: [{ name: "get_context", args: { full: true } }] },

  // Both ids in hand → one hum_to_notes call does the transcription.
  (ctx) => {
    const context = contextResult(ctx) ?? {};
    const track = synthTrackId(context);
    if (track === null) {
      return {
        text: "There's no Synth instrument track to write the lead to — add one first, then I can transcribe your humming onto it.",
      };
    }
    const audio = humAudioId(context);
    if (audio === null) {
      return {
        text: "I can't find your humming to transcribe — there's no audio clip or imported take in the project.",
      };
    }
    return { toolCalls: [{ name: "hum_to_notes", args: { track, audio } }] };
  },

  // Name the new alternative's pattern id — or the error hum_to_notes
  // came back with (e.g. model_missing naming the download fix).
  (ctx) => {
    let patternId: string | null = null;
    let errMsg: string | null = null;
    for (const r of ctx.lastToolResults) {
      const o = obj(r);
      if (o === null) continue;
      const p = str(o.pattern_id);
      if (p !== null) patternId = p;
      const e = str(obj(o.error)?.message);
      if (e !== null) errMsg = e;
    }
    if (patternId === null) {
      return {
        text:
          errMsg === null
            ? "hum_to_notes didn't come back with a pattern — nothing was transcribed."
            : `hum_to_notes couldn't transcribe your humming: ${errMsg}`,
      };
    }
    return {
      text: `I transcribed your humming into a synth lead — it's the new alternative "${patternId}" on the Synth track, snapped to the project key.`,
    };
  },
];
