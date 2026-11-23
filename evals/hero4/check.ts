/**
 * Deterministic checker for hero prompt 4 — "Take the drums from this
 * song and make me a kit." (docs/product.md §7 hero 4). Pure: no I/O —
 * the eval hands it a reply set: the `get_context` snapshot, the drums
 * stem's decoded samples (mono, 44.1 kHz — the eval reads the media-dir
 * blob after `save_project`), one `get_pattern` reply per pattern on
 * the result track, and the digests of both the fixture WAV and the
 * stored source blob before/after the turn. Tests hand it fixtures.
 * Every failure is a readable sentence.
 *
 * Pass criteria: an audio file with derived_from {audio: <fixture id>,
 * kind: "stem:drums"} exists and a track clip plays it; that stem
 * correlates with the source drum loop at ≥ 0.8 (lengths aligned to
 * the shorter); a slicer on the stem audio (or a kit whose pads all
 * play it — a `slicer_to_kit` turn passes too) has a slice start
 * within ±10 ms of every planted hit, and no slice sits farther than
 * 10 ms from a hit — except a slice starting within 10 ms of 0:
 * auto_slice's "grid" method always marks the file start and a
 * hand-set marker may sit there too ("transients" forces nothing at
 * 0, but a real onset can land there); the result track has a pattern
 * with a note on every
 * slice's key and a pattern clip on the playlist; and both the
 * fixture WAV's and the stored blob's bytes are untouched.
 */
import { resultInstrument, type ResultTrack } from "../hero1/check";
import {
  DRUMS_CORR_MIN,
  drumLoopMono,
  HIT_TIMES_SEC,
  SLICE_TOL_SEC,
} from "./fixture";
import type { CheckResult } from "../types";

type Obj = Record<string, unknown>;

const obj = (v: unknown): Obj | null =>
  typeof v === "object" && v !== null ? (v as Obj) : null;

const num = (v: unknown): number | null =>
  typeof v === "number" && Number.isFinite(v) ? v : null;

const str = (v: unknown): string | null =>
  typeof v === "string" && v.length > 0 ? v : null;

/** Pearson correlation over the shorter length; 0 on empty/degenerate input. */
export function pearson(a: ArrayLike<number>, b: ArrayLike<number>): number {
  const n = Math.min(a.length, b.length);
  if (n === 0) return 0;
  let sa = 0;
  let sb = 0;
  for (let i = 0; i < n; i++) {
    sa += a[i];
    sb += b[i];
  }
  const ma = sa / n;
  const mb = sb / n;
  let cov = 0;
  let va = 0;
  let vb = 0;
  for (let i = 0; i < n; i++) {
    const x = a[i] - ma;
    const y = b[i] - mb;
    cov += x * y;
    va += x * x;
    vb += y * y;
  }
  return va === 0 || vb === 0 ? 0 : cov / Math.sqrt(va * vb);
}

/** What `stemAudio` finds for the drums stem in a `get_context` reply. */
export interface StemInfo {
  /** The stem's audio id (key of `project.audio`). */
  audioId: string;
  /** Track holding a clip that plays the stem — `null` when none does. */
  trackId: string | null;
  /** That clip's id — `null` alongside trackId. */
  clipId: string | null;
}

/**
 * The drums stem: the first `project.audio` entry with
 * derived_from {audio: `sourceAudioId`, kind: "stem:drums"}, plus the
 * track/clip playing it when one exists. `null` when no audio entry
 * matches — "no stem" and "stem with no clip" fail as separate
 * sentences so the agent knows which half to fix.
 */
export function stemAudio(
  context: unknown,
  sourceAudioId: string,
): StemInfo | null {
  const project = obj(obj(context)?.project) ?? {};
  const audio = obj(project.audio) ?? {};
  let stemId: string | null = null;
  for (const [id, entry] of Object.entries(audio)) {
    const derived = obj(obj(entry)?.derived_from);
    if (
      derived !== null &&
      str(derived.kind) === "stem:drums" &&
      str(derived.audio) === sourceAudioId
    ) {
      stemId = id;
      break;
    }
  }
  if (stemId === null) return null;

  const tracks = Array.isArray(project.tracks) ? project.tracks : [];
  for (const t of tracks) {
    const track = obj(t);
    const clips =
      track !== null && Array.isArray(track.clips) ? track.clips : [];
    for (const c of clips) {
      const clip = obj(c);
      if (clip === null || clip.type !== "audio_clip") continue;
      const takes = Array.isArray(clip.takes) ? clip.takes : [];
      const active = num(clip.active) ?? 0;
      const take = obj(takes[active]) ?? obj(takes[0]);
      if (take === null || str(take.audio) !== stemId) continue;
      return {
        audioId: stemId,
        trackId: str(track?.id),
        clipId: str(clip.id),
      };
    }
  }
  return { audioId: stemId, trackId: null, clipId: null };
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
 * The transport replies `checkHero4` reads. `context` enables the
 * structural checks (a stem derived from the fixture, a slicer/kit on
 * it, markers ±10 ms, a pattern and a clip on the track); `stem` and
 * `result` — what `stemAudio`/`resultInstrument` returned — re-enable
 * the sample- and trigger-level checks in `afterTurn` without
 * re-walking the context; `stemMono` (the decoded stem blob, mono at
 * 44.1 kHz) enables the correlation check; `patterns` (pattern id →
 * `get_pattern` reply) enables the "every slice triggers" check;
 * `source` enables the non-destructive bytes check. The eval's `check`
 * runs with context only — the replies that need the transport or the
 * filesystem arrive in `afterTurn`.
 */
export interface Hero4Replies {
  /** The fixture audio's id (`import_audio` result). */
  audioId?: string;
  context?: unknown;
  stem?: StemInfo | null;
  /** Drums stem samples: mono Float32Array at 44.1 kHz (eval.ts decodes it). */
  stemMono?: ArrayLike<number>;
  result?: ResultTrack | null;
  patterns?: Record<string, unknown>;
  /**
   * Non-destructive bytes check. `before`/`after` are the fixture
   * WAV's digests; `blobBefore`/`blobAfter` are the digests of the
   * media-dir blob `import_audio` stored — the file the engine plays.
   * `blobPath` names that blob in the failure.
   */
  source?: {
    before: unknown;
    after: unknown;
    blobBefore?: unknown;
    blobAfter?: unknown;
    blobPath?: unknown;
  };
}

const ms = (sec: number): string => `${(sec * 1000).toFixed(1)} ms`;
const sec = (t: number): string => `${t.toFixed(3)} s`;

export function checkHero4(replies: Hero4Replies): CheckResult {
  const failures: string[] = [];
  let stem = replies.stem ?? null;
  let result = replies.result;

  if (replies.context !== undefined) {
    if (replies.audioId === undefined) {
      failures.push(
        "the eval never recorded the imported audio id — can't find the drums stem",
      );
      stem = null;
      result = null;
    } else {
      stem = stemAudio(replies.context, replies.audioId);
      if (stem === null) {
        failures.push(
          `no drums stem in the project — expected an audio file with ` +
            `derived_from {audio: "${replies.audioId}", kind: "stem:drums"} ` +
            `plus a track clip playing it (split_stems on the song's ` +
            `audio, then wait for job_status "done")`,
        );
      } else if (stem.trackId === null) {
        failures.push(
          `the drums stem audio "${stem.audioId}" exists but no track ` +
            "plays it — split_stems should leave one audio track per " +
            "stem with a clip at the source clip's start",
        );
      }
      result =
        stem === null ? null : resultInstrument(replies.context, stem.audioId);
      if (stem !== null && result === null) {
        failures.push(
          `nothing chops the drums stem — expected a slicer instrument ` +
            `on audio "${stem.audioId}", or a kit whose pads all play it ` +
            `(set_instrument preset "slicer", then auto_slice)`,
        );
      }
    }
  }

  if (replies.stemMono !== undefined && stem !== null) {
    const corr = pearson(replies.stemMono, drumLoopMono());
    if (corr < DRUMS_CORR_MIN) {
      failures.push(
        `the drums stem correlates with the song's drum loop at ` +
          `${corr.toFixed(2)}, expected ≥ ${DRUMS_CORR_MIN} — the split ` +
          `kept too much of the mix or took the wrong stem (pass ` +
          `stems ["drums"] to split_stems)`,
      );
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
      if (off > SLICE_TOL_SEC) {
        failures.push(
          `no slice start within 10 ms of the hit at ${sec(hit)} — the ` +
            `nearest is ${ms(off)} away (slice starts: ` +
            `${result.slices.map((s) => sec(s.startSec)).join(", ")})`,
        );
      }
    }
    for (const s of result.slices) {
      // A slice starting at ~0 stays allowed: auto_slice "grid"
      // always marks the file start, a hand-set marker may sit there,
      // and "transients" — while it forces nothing at 0 — can land a
      // real onset there.
      if (s.startSec <= SLICE_TOL_SEC) continue;
      const off = HIT_TIMES_SEC.reduce(
        (best, h) => Math.min(best, Math.abs(s.startSec - h)),
        Infinity,
      );
      if (off > SLICE_TOL_SEC) {
        failures.push(
          `extra slice at ${sec(s.startSec)} — ${ms(off)} from the ` +
            "nearest hit: slices must start on real drum transients — " +
            "lower auto_slice sensitivity (≈ 0.1–0.2 on a stem) and " +
            "re-slice",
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

  if (replies.source !== undefined) {
    const s = replies.source;
    if (s.before !== s.after) {
      failures.push(
        "the source WAV's bytes changed during the turn — stem " +
          "splitting and slicing must be non-destructive: derived " +
          "audio and markers are new files/ops, never a rewrite",
      );
    }
    if (s.blobBefore !== undefined && s.blobBefore !== s.blobAfter) {
      const at = str(s.blobPath);
      failures.push(
        `the stored media blob${at === null ? "" : ` "${at}"`} the ` +
          "engine plays changed or vanished during the turn — " +
          "non-destructive audio means that file stays byte-identical",
      );
    }
  }

  return { pass: failures.length === 0, failures };
}
