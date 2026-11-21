/**
 * Deterministic checker for hero prompt 2 — "Cut the silence and
 * normalize my vocal take" (docs/product.md §7.2). Pure: no I/O — the
 * eval hands it a reply set: the `get_context` snapshot, one
 * `analyze_audio` reply per audio clip, and the digests of both the
 * fixture WAV and the stored media-dir blob before/after the turn.
 * Tests hand it fixtures. Every failure is a readable sentence.
 *
 * Pass criteria: the take is exactly 3 audio clips (one per burst);
 * every clip peaks at −1 dBFS ±0.1 — measured with `analyze_audio` on
 * the clip id, which analyzes the clip's played region with its
 * `gain_db` applied (see `analyze_audio` in core.rs); every clip's
 * fade_in/fade_out is ≥ 5 ms at the project tempo (PPQ 960); clip
 * starts sit within pad_ms + 5 ms of the burst onsets (nothing moved
 * in time); and both the fixture WAV's and the stored blob's bytes are
 * untouched — the blob is the file the engine actually plays.
 */
import {
  BURST_COUNT,
  BURST_ONSETS_SEC,
  FADE_MS,
  PAD_MS,
  PEAK_TOL_DB,
  TARGET_DB,
} from "./fixture";
import type { CheckResult } from "../types";

const PPQ = 960;

type Obj = Record<string, unknown>;

const obj = (v: unknown): Obj | null =>
  typeof v === "object" && v !== null ? (v as Obj) : null;

const num = (v: unknown): number | null =>
  typeof v === "number" && Number.isFinite(v) ? v : null;

const str = (v: unknown): string | null =>
  typeof v === "string" && v.length > 0 ? v : null;

export interface ClipInfo {
  id: string;
  /** Clip start on the track timeline, in ticks. */
  start: number;
  /** Fade lengths in ticks. */
  fadeIn: number;
  fadeOut: number;
}

/** Every audio clip in a `get_context` reply, in timeline order. */
export function audioClips(context: unknown): ClipInfo[] {
  const project = obj(obj(context)?.project) ?? {};
  const tracks = Array.isArray(project.tracks) ? project.tracks : [];
  const clips: ClipInfo[] = [];
  for (const t of tracks) {
    const track = obj(t);
    const list =
      track !== null && Array.isArray(track.clips) ? track.clips : [];
    for (const c of list) {
      const clip = obj(c);
      if (clip === null || clip.type !== "audio_clip") continue;
      const id = str(clip.id);
      const start = num(clip.start);
      if (id === null || start === null) continue;
      clips.push({
        id,
        start,
        fadeIn: num(clip.fade_in) ?? 0,
        fadeOut: num(clip.fade_out) ?? 0,
      });
    }
  }
  return clips.sort((a, b) => a.start - b.start);
}

/**
 * The transport replies `checkHero2` reads. `context` enables the
 * structural checks (clip count, fades, starts); `analyses` (clip id →
 * `analyze_audio` reply) enables the peak checks; `source` enables the
 * non-destructive bytes check. The eval's `check` runs with context
 * only — the measurement replies arrive in `afterTurn`, which has the
 * transport.
 */
export interface Hero2Replies {
  context?: unknown;
  analyses?: Record<string, unknown>;
  /**
   * Non-destructive bytes check. `before`/`after` are the fixture
   * WAV's digests; `blobBefore`/`blobAfter` are the digests of the
   * media-dir blob `import_audio` stored — the file the engine plays.
   * `blobPath` names that blob in the failure. A `blobBefore` with no
   * matching `blobAfter` (the blob went missing) fails too.
   */
  source?: {
    before: unknown;
    after: unknown;
    blobBefore?: unknown;
    blobAfter?: unknown;
    blobPath?: unknown;
  };
}

function checkPeak(id: string, rep: Obj | null, failures: string[]): void {
  const peak = num(rep?.peak_db);
  if (peak === null) {
    failures.push(
      `clip "${id}" reads a null peak — its played region is silent`,
    );
  } else if (Math.abs(peak - TARGET_DB) > PEAK_TOL_DB) {
    failures.push(
      `clip "${id}" peaks at ${peak} dBFS, expected ${TARGET_DB} ± ${PEAK_TOL_DB} dBFS after normalize_clips`,
    );
  }
}

export function checkHero2(replies: Hero2Replies): CheckResult {
  const failures: string[] = [];
  const clips =
    replies.context === undefined ? [] : audioClips(replies.context);

  if (replies.context !== undefined) {
    const project = obj(obj(replies.context)?.project) ?? {};
    const bpm = num(project.tempo_bpm);
    if (clips.length !== BURST_COUNT) {
      failures.push(
        `the take is now ${clips.length} audio clips, expected ${BURST_COUNT} — strip_silence should leave one clip per burst`,
      );
    }
    if (bpm === null) {
      failures.push(
        "project tempo_bpm is missing — can't convert clip ticks to seconds",
      );
    } else {
      const secPerTick = 60 / (PPQ * bpm);
      const tolSec = (PAD_MS + 5) / 1000;
      clips.forEach((clip, i) => {
        const onset = BURST_ONSETS_SEC[i];
        if (onset !== undefined) {
          const startSec = clip.start * secPerTick;
          const offMs = Math.abs(startSec - onset) * 1000;
          if (offMs > tolSec * 1000) {
            failures.push(
              `clip "${clip.id}" starts ${offMs.toFixed(1)} ms ` +
                `${startSec < onset ? "before" : "after"} burst ${i + 1}'s ` +
                `onset (${onset.toFixed(3)} s) — expected within ` +
                `${PAD_MS + 5} ms: the ${PAD_MS} ms pad plus detector ` +
                "slack, never a moved clip",
            );
          }
        }
        for (const [ticks, name] of [
          [clip.fadeIn, "fade_in"],
          [clip.fadeOut, "fade_out"],
        ] as const) {
          const ms = ticks * secPerTick * 1000;
          if (ms < FADE_MS - 1e-6) {
            failures.push(
              `clip "${clip.id}" ${name} is ${ms.toFixed(1)} ms, expected ≥ ${FADE_MS} ms — a shorter fade clicks`,
            );
          }
        }
      });
    }
  }

  if (replies.analyses !== undefined) {
    if (replies.context !== undefined) {
      for (const clip of clips) {
        const rep = obj(replies.analyses[clip.id]);
        if (rep === null) {
          failures.push(
            `clip "${clip.id}" has no analyze_audio reply — measure every clip's played region`,
          );
        } else {
          checkPeak(clip.id, rep, failures);
        }
      }
    } else {
      const entries = Object.entries(replies.analyses);
      if (entries.length !== BURST_COUNT) {
        failures.push(
          `expected ${BURST_COUNT} analyze_audio replies (one per clip), got ${entries.length}`,
        );
      }
      for (const [id, r] of entries) checkPeak(id, obj(r), failures);
    }
  }

  if (replies.source !== undefined) {
    const s = replies.source;
    if (s.before !== s.after) {
      failures.push(
        "the source WAV's bytes changed during the turn — strip/normalize " +
          "must be non-destructive: cuts and gain live on the clips, never the file",
      );
    }
    if (s.blobBefore !== undefined && s.blobBefore !== s.blobAfter) {
      const at = str(s.blobPath);
      failures.push(
        `the stored media blob${at === null ? "" : ` "${at}"`} the ` +
          "engine plays changed or vanished during the turn — " +
          "non-destructive audio means that file stays byte-identical: " +
          "cuts and gain live on the clips, never the file",
      );
    }
  }

  return { pass: failures.length === 0, failures };
}
