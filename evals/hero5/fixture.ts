/**
 * Hero 5 fixture: the project the prompt "Arrange my loops into a full
 * song following this energy curve" starts from — the user already has
 * the loops (one 1-bar pattern clip per role track), the sections AND
 * the drawn curve ("this energy curve" = the user drew it). eval.ts
 * builds it with plain commands; check.ts reads the constants back.
 */
export const BAR = 3840;

/** One track per ladder rung, in arrange order. */
export const ROLES = ["drums", "bass", "chords", "lead", "fx"] as const;

export interface SectionSeed {
  name: string;
  /** First tick (inclusive). */
  start: number;
  /** Tick after the last one (exclusive). */
  end: number;
}

/** Four 4-bar contiguous sections covering bars 1–16. */
export const SECTIONS: SectionSeed[] = [
  { name: "Intro", start: 0, end: 4 * BAR },
  { name: "Verse", start: 4 * BAR, end: 8 * BAR },
  { name: "Hook", start: 8 * BAR, end: 12 * BAR },
  { name: "Outro", start: 12 * BAR, end: 16 * BAR },
];

/**
 * The drawn curve: ≈0.15 over Intro, ≈0.5 over Verse, ≈0.95 over Hook,
 * ≈0.15 over Outro. The curve is piecewise-linear between breakpoints,
 * so the steps sit one tick inside each edge and every section's mean
 * is exactly its step value; the last value holds flat to the end.
 */
export const ENERGY_POINTS: { tick: number; value: number }[] = [
  { tick: 0, value: 0.15 },
  { tick: 4 * BAR - 1, value: 0.15 },
  { tick: 4 * BAR, value: 0.5 },
  { tick: 8 * BAR - 1, value: 0.5 },
  { tick: 8 * BAR, value: 0.95 },
  { tick: 12 * BAR - 1, value: 0.95 },
  { tick: 12 * BAR, value: 0.15 },
];

/** A few notes so every loop's 1-bar pattern actually plays something. */
export const LOOP_NOTES: {
  key: number;
  start: number;
  len: number;
  vel: number;
}[] = [
  { key: 36, start: 0, len: 240, vel: 0.9 },
  { key: 38, start: 1920, len: 240, vel: 0.8 },
  { key: 42, start: 2880, len: 240, vel: 0.6 },
];
