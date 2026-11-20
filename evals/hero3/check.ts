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

// --- Hero prompt 3 part 2: the chord-following bassline ---------------

/** Semitone intervals per scale id — mirrors SCALES in theory.rs. */
const SCALES: Record<string, readonly number[]> = {
  major: [0, 2, 4, 5, 7, 9, 11],
  minor: [0, 2, 3, 5, 7, 8, 10],
  dorian: [0, 2, 3, 5, 7, 9, 10],
  phrygian: [0, 1, 3, 5, 7, 8, 10],
  lydian: [0, 2, 4, 6, 7, 9, 11],
  mixolydian: [0, 2, 4, 5, 7, 9, 10],
  locrian: [0, 1, 3, 5, 6, 8, 10],
  harmonic_minor: [0, 2, 3, 5, 7, 8, 11],
  melodic_minor: [0, 2, 3, 5, 7, 9, 11],
  major_pentatonic: [0, 2, 4, 7, 9],
  minor_pentatonic: [0, 3, 5, 7, 10],
  blues: [0, 3, 5, 6, 7, 10],
  chromatic: [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
};

/** Canonical sharp spelling per pitch class — mirrors ROOT_NAMES. */
const ROOT_NAMES = [
  "C",
  "C#",
  "D",
  "D#",
  "E",
  "F",
  "F#",
  "G",
  "G#",
  "A",
  "A#",
  "B",
];

const LETTER_PC: Record<string, number> = {
  C: 0,
  D: 2,
  E: 4,
  F: 5,
  G: 7,
  A: 9,
  B: 11,
};

/** Note root → pitch class, like theory.rs `parse_root`. */
const rootPc = (s: string): number | null => {
  const m = /^([A-Ga-g])([#bB]?)/.exec(s.trim());
  if (m === null) return null;
  const base = LETTER_PC[m[1].toUpperCase()];
  if (base === undefined) return null;
  if (m[2] === "#") return (base + 1) % 12;
  if (m[2] === "b" || m[2] === "B") return (base + 11) % 12;
  return base;
};

/** A chord symbol's root pitch class ("Am7" → 9, "Bb" → 10). */
const chordRootPc = (symbol: string): number | null => rootPc(symbol);

/** MIDI key → name like theory.rs `note_name` (60 → "C4"). */
const noteName = (key: number): string =>
  `${ROOT_NAMES[key % 12]}${Math.floor(key / 12) - 1}`;

/**
 * The patterns a synth track actually plays: every active slot variant
 * on a track whose instrument is a Synth (the 808 preset is a synth,
 * so it counts — a kit sampler does not).
 */
function synthPatterns(
  project: Obj,
  patterns: Obj,
): { id: string; pattern: Obj }[] {
  const tracks = Array.isArray(project.tracks) ? project.tracks : [];
  const synthIds = new Set(
    tracks
      .map(obj)
      .filter((t): t is Obj => t !== null)
      .filter(
        (t) =>
          obj(t.kind)?.type === "instrument" &&
          obj(obj(t.kind)?.instrument)?.type === "synth",
      )
      .map((t) => str(t.id))
      .filter((id): id is string => id !== null),
  );
  if (synthIds.size === 0) return [];
  const slots = obj(project.slots) ?? {};
  const found: { id: string; pattern: Obj }[] = [];
  for (const slotValue of Object.values(slots)) {
    const slot = obj(slotValue);
    if (slot === null || !synthIds.has(str(slot.track) ?? "")) continue;
    const variants = Array.isArray(slot.variants) ? slot.variants : [];
    const active = num(slot.active) ?? 0;
    const id = str(variants[active]) ?? str(variants[0]);
    const pattern = id !== null ? obj(patterns[id]) : null;
    if (id !== null && pattern !== null) found.push({ id, pattern });
  }
  return found;
}

/** In-key + downbeat-root checks for one candidate bass pattern. */
function checkBassPattern(
  id: string,
  pattern: Obj,
  inKey: ReadonlySet<number>,
  roots: { symbol: string; pc: number }[],
  keyLabel: string,
): string[] {
  const failures: string[] = [];
  const notes = notesOf(pattern);
  for (const n of notes) {
    if (!inKey.has(n.key % 12)) {
      failures.push(
        `note ${noteName(n.key)} (key ${n.key}) at tick ${n.start} in ` +
          `pattern "${id}" is out of key ${keyLabel}`,
      );
    }
  }
  roots.forEach(({ symbol, pc }, bar) => {
    const tick = bar * TICKS_PER_BAR;
    const onBeat = notes.filter((n) => n.start === tick);
    if (onBeat.length === 0) {
      failures.push(
        `bar ${bar + 1} has no bass note on the downbeat (tick ${tick}) ` +
          `— expected the ${symbol} root`,
      );
    } else if (!onBeat.some((n) => n.key % 12 === pc)) {
      failures.push(
        `bar ${bar + 1} downbeat plays ${onBeat
          .map((n) => noteName(n.key))
          .join("/")}, expected the ${symbol} chord root (${ROOT_NAMES[pc]})`,
      );
    }
  });
  return failures;
}

/**
 * Pass rule (docs/product.md §7.3): the bassline sits on a Synth/808
 * track, every note's pitch class is in the project key, and the note
 * starting on each bar's downbeat is that chord's root. `chords` is the
 * prompt's chord list, one per bar.
 *
 * TODO: once the alternatives stack lands, extend this to check that
 * "another bassline" adds a 2nd variant instead of overwriting.
 */
export function checkHero3Part2(
  context: unknown,
  patterns: unknown,
  chords: readonly string[],
): CheckResult {
  const failures: string[] = [];
  const project = obj(obj(context)?.project) ?? {};
  const patternMap = obj(patterns) ?? {};

  const key = obj(project.key);
  const keyRootName = str(key?.root);
  const scaleId = str(key?.scale);
  const keyRoot = keyRootName === null ? null : rootPc(keyRootName);
  const scale = scaleId === null ? undefined : SCALES[scaleId];
  if (keyRoot === null || scale === undefined || scaleId === null) {
    failures.push(
      `project key is ${JSON.stringify(key)}, expected {root, scale} ` +
        `with a scale from: ${Object.keys(SCALES).join(", ")}`,
    );
    return { pass: false, failures };
  }
  const keyLabel = `${keyRootName} ${scaleId}`;
  const inKey = new Set(scale.map((i) => (keyRoot + i) % 12));

  const roots: { symbol: string; pc: number }[] = [];
  for (const symbol of chords) {
    const pc = chordRootPc(symbol);
    if (pc === null) {
      failures.push(`can't parse chord symbol ${JSON.stringify(symbol)}`);
    } else {
      roots.push({ symbol, pc });
    }
  }
  if (roots.length === 0) {
    failures.push("no chords to check against");
    return { pass: false, failures };
  }

  const candidates = synthPatterns(project, patternMap);
  if (candidates.length === 0) {
    failures.push(
      "no pattern on a synth track — the bassline must live on a " +
        "Synth/808 instrument track",
    );
    return { pass: false, failures };
  }
  const withNotes = candidates.filter((c) => notesOf(c.pattern).length > 0);
  if (withNotes.length === 0) {
    const truncated = candidates.find(
      (c) =>
        !Array.isArray(c.pattern.notes) && num(c.pattern.note_count) !== null,
    );
    failures.push(
      truncated !== undefined
        ? `pattern "${truncated.id}" has ${num(
            truncated.pattern.note_count,
          )} notes but they were truncated out of get_context — read ` +
            "them back with get_pattern or get_context {full:true}"
        : `the synth track's pattern ${candidates
            .map((c) => `"${c.id}"`)
            .join("/")} has no bass notes`,
    );
    return { pass: false, failures };
  }

  // Any fully-clean synth pattern satisfies the rule; otherwise report
  // the best candidate so the failure text points at the real bassline.
  let best: string[] | null = null;
  for (const c of withNotes) {
    const f = checkBassPattern(c.id, c.pattern, inKey, roots, keyLabel);
    if (f.length === 0) return { pass: true, failures: [] };
    if (best === null || f.length < best.length) best = f;
  }
  return { pass: false, failures: best ?? failures };
}
