/**
 * Deterministic checker for hero prompt 1 — "Chop this loop into a
 * playable kit" (docs/product.md §7.1). Pure: no I/O — the eval hands
 * it a reply set: the `get_context` snapshot, one `get_pattern` reply
 * per pattern on the result track, a `render_and_analyze` reply for
 * that track, and the source file's digests before/after the turn.
 * Tests hand it fixtures. Every failure is a readable sentence.
 *
 * Pass criteria: the loop is chopped by a slicer track whose audio is
 * the fixture (slice starts = `markers_sec`) OR a kit track whose pads
 * all play it (slice start = pad `start` fraction × the audio's
 * duration) — so a turn that ran `slicer_to_kit` also passes. Every
 * planted hit has a slice start within ±5 ms and no slice sits farther
 * than 5 ms from a hit; every slice's key has a note in a pattern on
 * the track (read via `get_pattern`); and the track's offline render
 * shows an onset within ±5 ms of every triggered step's expected time.
 * The source file's bytes are untouched.
 */
import { HIT_TIMES_SEC, MARKER_TOL_SEC } from "./fixture";
import type { CheckResult } from "../types";

const PPQ = 960;

type Obj = Record<string, unknown>;

const obj = (v: unknown): Obj | null =>
  typeof v === "object" && v !== null ? (v as Obj) : null;

const num = (v: unknown): number | null =>
  typeof v === "number" && Number.isFinite(v) ? v : null;

const str = (v: unknown): string | null =>
  typeof v === "string" && v.length > 0 ? v : null;

/** One slice of the chopped loop: when it starts and what triggers it. */
export interface SliceInfo {
  /** Slice start in seconds into the fixture audio. */
  startSec: number;
  /** MIDI key that plays this slice (slicer root + i, or the pad key). */
  key: number;
}

/** A pattern clip on the result track's timeline. */
export interface ClipInfo {
  /** Clip start on the track timeline, in ticks. */
  startTicks: number;
  /** The active pattern this clip plays, if its slot resolves. */
  patternId: string | null;
}

/** The instrument track that chops the loop, reduced to what the check needs. */
export interface ResultTrack {
  trackId: string;
  kind: "slicer" | "kit";
  slices: SliceInfo[];
  /** Active-variant pattern ids of every slot on the track. */
  patternIds: string[];
  /** Pattern clips on the track timeline. */
  clips: ClipInfo[];
  /** Project tempo, needed to turn note ticks into seconds. */
  tempoBpm: number | null;
}

const audioDurationSec = (project: Obj, audioId: string): number | null => {
  const entry = obj(obj(project.audio)?.[audioId]);
  const frames = num(entry?.frames);
  const rate = num(entry?.sample_rate);
  return frames !== null && rate !== null && rate > 0 ? frames / rate : null;
};

/** Slicer instrument → slices (`markers_sec`, key = root_key + i). */
const slicerSlices = (inst: Obj): SliceInfo[] | null => {
  if (inst.type !== "slicer") return null;
  const root = num(inst.root_key) ?? 36;
  const raw = Array.isArray(inst.markers_sec) ? inst.markers_sec : [];
  return raw
    .map(num)
    .filter((m): m is number => m !== null)
    .sort((a, b) => a - b)
    .map((startSec, i) => ({ startSec, key: root + i }));
};

/**
 * Kit instrument → slices, when every pad plays the fixture audio:
 * slice start = pad `start` fraction × the audio duration. `null` when
 * the kit plays anything else (a mixed kit is not "the chopped loop").
 */
const kitSlices = (
  inst: Obj,
  audioId: string,
  durationSec: number | null,
): SliceInfo[] | null => {
  const mode = obj(inst.mode);
  if (inst.type !== "sampler" || mode === null || mode.type !== "kit") {
    return null;
  }
  if (durationSec === null) return null;
  const raw = Array.isArray(mode.pads) ? mode.pads : [];
  const pads = raw.map(obj).filter((p): p is Obj => p !== null);
  if (pads.length === 0 || !pads.every((p) => str(p.sample) === audioId)) {
    return null;
  }
  const slices: SliceInfo[] = [];
  for (const p of pads) {
    const key = num(p.key);
    if (key === null) return null;
    slices.push({ key, startSec: (num(p.start) ?? 0) * durationSec });
  }
  return slices.sort((a, b) => a.key - b.key);
};

/**
 * Find the track that chops the loop: the first instrument track that
 * is a slicer on `audioId`, else the first kit whose pads all play it.
 * `null` when no track qualifies.
 */
export function resultInstrument(
  context: unknown,
  audioId: string,
): ResultTrack | null {
  const project = obj(obj(context)?.project) ?? {};
  const durationSec = audioDurationSec(project, audioId);
  const slots = obj(project.slots) ?? {};
  const tracks = Array.isArray(project.tracks) ? project.tracks : [];
  for (const t of tracks) {
    const track = obj(t);
    const kind = obj(track?.kind);
    const inst = obj(kind?.instrument);
    const trackId = str(track?.id);
    if (
      track === null ||
      kind === null ||
      kind.type !== "instrument" ||
      inst === null ||
      trackId === null
    ) {
      continue;
    }
    const slicer = str(inst.audio) === audioId ? slicerSlices(inst) : null;
    const kit = slicer === null ? kitSlices(inst, audioId, durationSec) : null;
    const slices = slicer ?? kit;
    if (slices === null) continue;

    const patternIds: string[] = [];
    const activePattern = (slotId: string | null): string | null => {
      const slot = obj(slots[slotId ?? ""]);
      const variants = Array.isArray(slot?.variants) ? slot.variants : [];
      const active = num(slot?.active) ?? 0;
      return str(variants[active]) ?? str(variants[0]);
    };
    for (const slotValue of Object.values(slots)) {
      const slot = obj(slotValue);
      if (slot === null || str(slot.track) !== trackId) continue;
      const pid = activePattern(str(slot.id));
      if (pid !== null && !patternIds.includes(pid)) patternIds.push(pid);
    }
    const clips: ClipInfo[] = [];
    const rawClips = Array.isArray(track.clips) ? track.clips : [];
    for (const c of rawClips) {
      const clip = obj(c);
      if (clip === null || clip.type !== "pattern_clip") continue;
      const startTicks = num(clip.start);
      if (startTicks === null) continue;
      clips.push({ startTicks, patternId: activePattern(str(clip.slot)) });
    }
    return {
      trackId,
      kind: slicer !== null ? "slicer" : "kit",
      slices,
      patternIds,
      clips,
      tempoBpm: num(project.tempo_bpm),
    };
  }
  return null;
}

interface NoteLike {
  key: number;
  start: number;
}

/** Notes of a `get_pattern` reply (`{pattern:{notes:[…]}}`). */
const replyNotes = (reply: unknown): NoteLike[] => {
  const pattern = obj(obj(reply)?.pattern);
  const raw = Array.isArray(pattern?.notes) ? pattern.notes : [];
  const notes: NoteLike[] = [];
  for (const n of raw) {
    const o = obj(n);
    const key = num(o?.key);
    const start = num(o?.start);
    if (key !== null && start !== null) notes.push({ key, start });
  }
  return notes;
};

/**
 * The transport replies `checkHero1` reads. `context` enables the
 * structural checks (a slicer/kit result, markers ±5 ms, a pattern and
 * a clip on the track); `result` — what `resultInstrument` returned —
 * re-enables the trigger/render checks without re-walking the context;
 * `patterns` (pattern id → `get_pattern` reply) enables the "every
 * slice triggers" check; `render` (a `render_and_analyze` reply for the
 * result track only) enables the onset checks; `source` enables the
 * non-destructive bytes check. The eval's `check` runs with context
 * only — the replies that need the transport arrive in `afterTurn`.
 */
export interface Hero1Replies {
  /** The fixture audio's id (`import_audio` result). */
  audioId?: string;
  context?: unknown;
  result?: ResultTrack | null;
  patterns?: Record<string, unknown>;
  render?: unknown;
  source?: { before: unknown; after: unknown };
}

const ms = (sec: number): string => `${(sec * 1000).toFixed(1)} ms`;
const sec = (t: number): string => `${t.toFixed(3)} s`;

export function checkHero1(replies: Hero1Replies): CheckResult {
  const failures: string[] = [];
  let result = replies.result;

  if (replies.context !== undefined) {
    if (replies.audioId === undefined) {
      failures.push(
        "the eval never recorded the imported audio id — can't find the chopped track",
      );
      result = null;
    } else {
      result = resultInstrument(replies.context, replies.audioId);
      if (result === null) {
        failures.push(
          `no track chops the loop — expected a slicer instrument on ` +
            `audio "${replies.audioId}", or a kit whose pads all play it`,
        );
      }
    }
  }

  if (replies.context !== undefined && result != null) {
    if (result.slices.length === 0) {
      failures.push(
        `the ${result.kind} on track "${result.trackId}" has no slices`,
      );
    }
    for (const hit of HIT_TIMES_SEC) {
      const off = result.slices.reduce(
        (best, s) => Math.min(best, Math.abs(s.startSec - hit)),
        Infinity,
      );
      if (off > MARKER_TOL_SEC) {
        failures.push(
          `no slice start within 5 ms of the hit at ${sec(hit)} — the ` +
            `nearest is ${ms(off)} away (slice starts: ` +
            `${result.slices.map((s) => sec(s.startSec)).join(", ")})`,
        );
      }
    }
    for (const s of result.slices) {
      const off = HIT_TIMES_SEC.reduce(
        (best, h) => Math.min(best, Math.abs(s.startSec - h)),
        Infinity,
      );
      if (off > MARKER_TOL_SEC) {
        failures.push(
          `extra slice at ${sec(s.startSec)} — ${ms(off)} from the ` +
            "nearest hit: slices must start on real transients",
        );
      }
    }
    if (result.patternIds.length === 0) {
      failures.push(
        `track "${result.trackId}" has no pattern — create one and ` +
          "light a step per slice so the kit is playable",
      );
    }
    if (result.clips.length === 0) {
      failures.push(
        `track "${result.trackId}" has no pattern clip on the playlist ` +
          "— the kit isn't playable until the pattern is placed (add_pattern_clip)",
      );
    }
  }

  const sliceKeys = new Set((result?.slices ?? []).map((s) => s.key));
  const notesByPattern = new Map<string, NoteLike[]>();
  if (replies.patterns !== undefined) {
    for (const [pid, rep] of Object.entries(replies.patterns)) {
      notesByPattern.set(pid, replyNotes(rep));
    }
  }

  if (replies.patterns !== undefined && result != null) {
    for (const pid of result.patternIds) {
      if (!notesByPattern.has(pid)) {
        failures.push(
          `no get_pattern reply for pattern "${pid}" — read every ` +
            "pattern on the result track to check the slices trigger",
        );
      }
    }
    const allNotes = [...notesByPattern.values()].flat();
    result.slices.forEach((s, i) => {
      if (!allNotes.some((n) => n.key === s.key)) {
        failures.push(
          `slice ${i + 1} (${sec(s.startSec)}) plays at key ${s.key} ` +
            `but no note sits on that row — toggle a step so it triggers`,
        );
      }
    });
  }

  if (replies.render !== undefined && result != null) {
    const render = obj(replies.render);
    const peak = num(render?.peak_db);
    if (peak === null) {
      failures.push(
        `the render of track "${result.trackId}" is silent — no slice ` +
          "actually sounds",
      );
    } else if (result.tempoBpm === null) {
      failures.push(
        "project tempo_bpm is missing — can't map triggered steps to seconds",
      );
    } else {
      const onsets = (Array.isArray(render?.onsets) ? render.onsets : [])
        .map(num)
        .filter((o): o is number => o !== null);
      const secPerTick = 60 / (PPQ * result.tempoBpm);
      const expected: { t: number; key: number }[] = [];
      for (const clip of result.clips) {
        const notes =
          clip.patternId === null
            ? []
            : (notesByPattern.get(clip.patternId) ?? []);
        for (const n of notes) {
          if (!sliceKeys.has(n.key)) continue;
          expected.push({
            t: (clip.startTicks + n.start) * secPerTick,
            key: n.key,
          });
        }
      }
      for (const e of expected) {
        const off = onsets.reduce(
          (best, o) => Math.min(best, Math.abs(o - e.t)),
          Infinity,
        );
        if (off > MARKER_TOL_SEC) {
          failures.push(
            `no rendered onset within 5 ms of ${sec(e.t)} — the step ` +
              `triggering key ${e.key} should sound its slice (onsets: ` +
              `${onsets.map(sec).join(", ")})`,
          );
        }
      }
    }
  }

  if (
    replies.source !== undefined &&
    replies.source.before !== replies.source.after
  ) {
    failures.push(
      "the source WAV's bytes changed during the turn — chopping must " +
        "be non-destructive: markers and pads reference the file, never rewrite it",
    );
  }

  return { pass: failures.length === 0, failures };
}
