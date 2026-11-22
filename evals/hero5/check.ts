/**
 * Deterministic checker for hero prompt 5 — "Arrange my loops into a
 * full song following this energy curve" (docs/product.md §7.5).
 * Pure: no I/O — the eval hands it `get_context` replies. Every
 * failure is a readable sentence.
 *
 * Pass criteria: the arrangement happens in a NEW branch — the live
 * branch's tracks/clips/mutes are byte-identical after the turn
 * (`checkLiveUnchanged`) and the branch list grew by exactly one
 * (the eval diffs `list_branches`, which needs the transport). On the
 * arranged branch every fixture section exists, and each section's
 * sounding set — tracks with ≥1 unmuted clip OVERLAPPING it,
 * what a listener hears over that range — follows the drawn energy:
 * the Hook sounds more tracks than the Intro and the Outro and at
 * least as many as the Verse.
 */
import { SECTIONS } from "./fixture";
import type { CheckResult } from "../types";

type Obj = Record<string, unknown>;

const obj = (v: unknown): Obj | null =>
  typeof v === "object" && v !== null ? (v as Obj) : null;

const num = (v: unknown): number | null =>
  typeof v === "number" && Number.isFinite(v) ? v : null;

const str = (v: unknown): string | null =>
  typeof v === "string" && v.length > 0 ? v : null;

export interface SectionView {
  name: string;
  start: number;
  end: number;
}

export interface ClipView {
  id: string;
  type: string;
  start: number;
  len: number;
  muted: boolean;
}

export interface TrackView {
  id: string;
  clips: ClipView[];
}

/** `project.sections` from a `get_context` reply, start-sorted. */
export function sectionsOf(context: unknown): SectionView[] {
  const project = obj(obj(context)?.project) ?? {};
  const list = Array.isArray(project.sections) ? project.sections : [];
  const out: SectionView[] = [];
  for (const s of list) {
    const section = obj(s);
    const name = str(section?.name);
    const start = num(section?.start);
    const end = num(section?.end);
    if (name !== null && start !== null && end !== null) {
      out.push({ name, start, end });
    }
  }
  return out.sort((a, b) => a.start - b.start);
}

/** `project.tracks` reduced to what the checks read (id + clips). */
export function tracksOf(context: unknown): TrackView[] {
  const project = obj(obj(context)?.project) ?? {};
  const list = Array.isArray(project.tracks) ? project.tracks : [];
  const out: TrackView[] = [];
  for (const t of list) {
    const track = obj(t);
    const id = str(track?.id);
    if (id === null) continue;
    const clips: ClipView[] = [];
    const raw = Array.isArray(track?.clips) ? track.clips : [];
    for (const c of raw) {
      const clip = obj(c);
      const cid = str(clip?.id);
      const start = num(clip?.start);
      const len = num(clip?.len);
      if (cid === null || start === null || len === null) continue;
      clips.push({
        id: cid,
        type: str(clip?.type) ?? "?",
        start,
        len,
        muted: clip?.muted === true,
      });
    }
    out.push({ id, clips });
  }
  return out;
}

/**
 * Tracks with ≥1 unmuted clip OVERLAPPING `start..end`
 * (`clip_start < end && clip_end > start`) — the "sounding" set a
 * listener hears over that section (the same rule
 * crates/core/tests/fill.rs uses).
 */
export function soundingCount(
  context: unknown,
  start: number,
  end: number,
): number {
  return tracksOf(context).filter((t) =>
    t.clips.some((c) => c.start < end && c.start + c.len > start && !c.muted),
  ).length;
}

/**
 * The live branch must be untouched: `fill_from_curve` writes only
 * into the new branch's fork. Compares the tracks/clips/mutes and the
 * sections of two `get_context` replies (setup's pre-turn snapshot and
 * the post-turn one); one sentence per difference.
 */
export function checkLiveUnchanged(
  before: unknown,
  after: unknown,
): CheckResult {
  const failures: string[] = [];
  const beforeTracks = new Map(tracksOf(before).map((t) => [t.id, t] as const));
  for (const t of tracksOf(after)) {
    const b = beforeTracks.get(t.id);
    beforeTracks.delete(t.id);
    if (b === undefined) {
      failures.push(
        `track "${t.id}" appeared on the live branch during the turn — ` +
          "fill_from_curve must write only into the new branch",
      );
      continue;
    }
    const beforeClips = new Map(b.clips.map((c) => [c.id, c] as const));
    for (const c of t.clips) {
      const bc = beforeClips.get(c.id);
      beforeClips.delete(c.id);
      if (bc === undefined) {
        failures.push(
          `clip "${c.id}" appeared on live track "${t.id}" during the ` +
            "turn — it belongs on the new branch, not the live one",
        );
        continue;
      }
      if (bc.muted !== c.muted) {
        failures.push(
          `clip "${c.id}" on live track "${t.id}" flipped muted ` +
            `${bc.muted}→${c.muted} — muting is the arrangement's job ` +
            "and belongs on the new branch",
        );
      }
      if (bc.start !== c.start || bc.len !== c.len) {
        failures.push(
          `clip "${c.id}" on live track "${t.id}" moved from ` +
            `${bc.start}+${bc.len} to ${c.start}+${c.len} — the live ` +
            "arrangement must stay put",
        );
      }
      if (bc.type !== c.type) {
        failures.push(
          `clip "${c.id}" on live track "${t.id}" changed type ` +
            `${bc.type}→${c.type}`,
        );
      }
    }
    for (const cid of beforeClips.keys()) {
      failures.push(
        `clip "${cid}" vanished from live track "${t.id}" during the turn`,
      );
    }
  }
  for (const tid of beforeTracks.keys()) {
    failures.push(
      `track "${tid}" vanished from the live branch during the turn`,
    );
  }
  const beforeSections = JSON.stringify(sectionsOf(before));
  const afterSections = JSON.stringify(sectionsOf(after));
  if (beforeSections !== afterSections) {
    failures.push(
      "the live branch's sections changed during the turn — the drawn " +
        "ruler is the input, not something the fill may rewrite",
    );
  }
  return { pass: failures.length === 0, failures };
}

export interface Hero5Replies {
  /**
   * `get_context` on the ARRANGED branch (after `switch_branch`). The
   * section and sounding-count checks need it; when absent this
   * checker reports nothing — the eval's live-branch assertions do
   * their part separately.
   */
  context?: unknown;
}

/**
 * The arranged-branch pass rule: every fixture section exists at its
 * drawn range, every section sounds at least one track, and the
 * sounding counts follow the curve — Hook > Intro, Hook > Outro,
 * Hook ≥ Verse.
 */
export function checkHero5(replies: Hero5Replies): CheckResult {
  const failures: string[] = [];
  if (replies.context === undefined) {
    return { pass: true, failures };
  }
  const present = sectionsOf(replies.context);
  const counts: Record<string, number> = {};
  for (const seed of SECTIONS) {
    const s = present.find((x) => x.name === seed.name);
    if (s === undefined) {
      failures.push(
        `the arranged branch is missing the "${seed.name}" section — ` +
          "every fixture section must exist",
      );
      continue;
    }
    if (s.start !== seed.start || s.end !== seed.end) {
      failures.push(
        `section "${seed.name}" covers ${s.start}–${s.end}, expected ` +
          `${seed.start}–${seed.end} — the fill must not move the ` +
          "user's sections",
      );
    }
    counts[seed.name] = soundingCount(replies.context, s.start, s.end);
    if (counts[seed.name] === 0) {
      failures.push(
        `no track sounds in "${seed.name}" (${s.start}–${s.end}) — ` +
          "every section needs at least one unmuted clip overlapping it",
      );
    }
  }
  const { Intro, Verse, Hook, Outro } = counts;
  if (Hook !== undefined && Intro !== undefined && Hook <= Intro) {
    failures.push(
      `the Hook sounds ${Hook} track(s), no more than the Intro's ` +
        `${Intro} — high energy must mean more active tracks`,
    );
  }
  if (Hook !== undefined && Outro !== undefined && Hook <= Outro) {
    failures.push(
      `the Hook sounds ${Hook} track(s), no more than the Outro's ` +
        `${Outro} — the outro must be thinner than the hook`,
    );
  }
  if (Hook !== undefined && Verse !== undefined && Hook < Verse) {
    failures.push(
      `the Hook sounds ${Hook} track(s), fewer than the Verse's ` +
        `${Verse} — the loudest section should be the fullest`,
    );
  }
  return { pass: failures.length === 0, failures };
}
