/**
 * Deterministic checker for hero prompt 3 part 1 ("dusty boom-bap drum
 * pattern at 90 BPM with swing"). Pure: no I/O, no transport — the runner
 * hands it the `get_context` snapshot and the patterns map, and tests
 * hand it fixtures. Every failure is a readable sentence.
 *
 * Pass criteria (docs/product.md §7.3): tempo 90, the drum pattern has
 * swing > 0, kick/snare/hat rows are used, and the snare lands on beats
 * 2 and 4 of every bar the pattern covers.
 */
import type { CheckResult } from "../types";

const TICKS_PER_BAR = 3840;
const BEAT_2 = 960;
const BEAT_4 = 2880;

const KICK_KEYS = [36];
const SNARE_KEYS = [38, 40];
const HAT_KEYS = [42, 44, 46];

type Obj = Record<string, unknown>;

const obj = (v: unknown): Obj | null =>
  typeof v === "object" && v !== null ? (v as Obj) : null;

const num = (v: unknown): number | null =>
  typeof v === "number" && Number.isFinite(v) ? v : null;

const str = (v: unknown): string | null =>
  typeof v === "string" && v.length > 0 ? v : null;

interface NoteLike {
  key: number;
  start: number;
}

const notesOf = (pattern: Obj): NoteLike[] => {
  const raw = Array.isArray(pattern.notes) ? pattern.notes : [];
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
 * The pattern the Drums track actually plays: slot on the drums-role
 * (or "Drums"-named) track → its active variant. Falls back to the only
 * pattern when the project has exactly one.
 */
function drumPattern(
  project: Obj,
  patterns: Obj,
): { id: string; pattern: Obj } | null {
  const tracks = Array.isArray(project.tracks) ? project.tracks : [];
  const drumTrack = tracks
    .map(obj)
    .filter((t): t is Obj => t !== null)
    .find((t) => t.role === "drums" || t.name === "Drums");
  const drumTrackId = str(drumTrack?.id);
  if (drumTrackId !== null) {
    const slots = obj(project.slots) ?? {};
    for (const slotValue of Object.values(slots)) {
      const slot = obj(slotValue);
      if (slot === null || slot.track !== drumTrackId) continue;
      const variants = Array.isArray(slot.variants) ? slot.variants : [];
      const active = num(slot.active) ?? 0;
      const id = str(variants[active]) ?? str(variants[0]);
      const pattern = id !== null ? obj(patterns[id]) : null;
      if (id !== null && pattern !== null) return { id, pattern };
    }
  }
  const ids = Object.keys(patterns);
  if (ids.length === 1) {
    const pattern = obj(patterns[ids[0]]);
    if (pattern !== null) return { id: ids[0], pattern };
  }
  return null;
}

export function checkHero3Part1(
  context: unknown,
  patterns: unknown,
): CheckResult {
  const failures: string[] = [];
  const project = obj(obj(context)?.project) ?? {};
  const patternMap = obj(patterns) ?? {};

  const tempo = num(project.tempo_bpm);
  if (tempo !== 90) {
    failures.push(
      `tempo is ${tempo === null ? "missing" : tempo} BPM, expected 90 BPM`,
    );
  }

  const drum = drumPattern(project, patternMap);
  if (drum === null) {
    failures.push("no drum pattern found on the Drums track");
    return { pass: false, failures };
  }
  const { id, pattern } = drum;

  const swing = num(pattern.swing) ?? 0;
  if (swing <= 0) {
    failures.push(`drum pattern "${id}" swing is ${swing}, expected > 0`);
  }

  const notes = notesOf(pattern);
  const hasNote = (keys: number[], start?: number): boolean =>
    notes.some(
      (n) => keys.includes(n.key) && (start === undefined || n.start === start),
    );

  if (!hasNote(KICK_KEYS)) {
    failures.push("drum pattern has no kick notes (key 36)");
  }
  if (!hasNote(SNARE_KEYS)) {
    failures.push("drum pattern has no snare notes (key 38 or 40)");
  }
  if (!hasNote(HAT_KEYS)) {
    failures.push("drum pattern has no hat notes (key 42, 44 or 46)");
  }

  const length = num(pattern.length_ticks) ?? TICKS_PER_BAR;
  for (let bar = 0; bar * TICKS_PER_BAR < length; bar++) {
    for (const [beat, beatName] of [
      [BEAT_2, "beat 2"],
      [BEAT_4, "beat 4"],
    ] as const) {
      const tick = bar * TICKS_PER_BAR + beat;
      if (!hasNote(SNARE_KEYS, tick)) {
        failures.push(
          `no snare (key 38 or 40) at tick ${tick} — bar ${bar + 1} ${beatName}`,
        );
      }
    }
  }

  return { pass: failures.length === 0, failures };
}
