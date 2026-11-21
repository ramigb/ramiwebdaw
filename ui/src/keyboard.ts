/**
 * PC-keyboard → MIDI note map in the FL Studio layout. Keys are matched
 * on `KeyboardEvent.code` (physical position), so non-QWERTY layouts
 * like AZERTY still hit the same notes.
 *
 * Pure mapping only — it dispatches nothing; the App keydown handler
 * turns notes into `audition_note`/`add_notes` commands.
 */

/** Default octave base: C3 (MIDI 48). */
export const DEFAULT_BASE = 48;

/** Octave-shift keys (KeyboardEvent.code, no modifiers). */
export const OCTAVE_DOWN_CODE = "Minus";
export const OCTAVE_UP_CODE = "Equal";

/**
 * Lower letter row: Z is `base`, and black keys sit on S/D/G/H/J like a
 * piano. Runs past the octave to Slash (+16) the way FL does.
 */
const LOWER_ROW: Readonly<Record<string, number>> = {
  KeyZ: 0,
  KeyS: 1,
  KeyX: 2,
  KeyD: 3,
  KeyC: 4,
  KeyV: 5,
  KeyG: 6,
  KeyB: 7,
  KeyH: 8,
  KeyN: 9,
  KeyJ: 10,
  KeyM: 11,
  Comma: 12,
  KeyL: 13,
  Period: 14,
  Semicolon: 15,
  Slash: 16,
};

/** Upper row: Q is `base + 12`, digits are its black keys. */
const UPPER_ROW: Readonly<Record<string, number>> = {
  KeyQ: 0,
  Digit2: 1,
  KeyW: 2,
  Digit3: 3,
  KeyE: 4,
  KeyR: 5,
  Digit5: 6,
  KeyT: 7,
  Digit6: 8,
  KeyY: 9,
  Digit7: 10,
  KeyU: 11,
  KeyI: 12,
  Digit9: 13,
  KeyO: 14,
  Digit0: 15,
  KeyP: 16,
};

/**
 * MIDI note for a physical key, or null for unmapped codes and results
 * outside the MIDI range 0..127.
 */
export function noteForCode(code: string, base: number): number | null {
  const lower = LOWER_ROW[code];
  const upper = UPPER_ROW[code];
  const note =
    lower !== undefined
      ? base + lower
      : upper !== undefined
        ? base + 12 + upper
        : null;
  if (note === null || note < 0 || note > 127) return null;
  return note;
}

/** Move the base one octave, clamped so base+19 stays inside 0..127. */
export function shiftOctave(base: number, dir: -1 | 1): number {
  return Math.min(108, Math.max(0, base + dir * 12));
}

/**
 * Wrap-around variant index for `[` / `]` stack flips: `dir` −1 steps
 * to the previous alternative, +1 to the next. `null` for a stack too
 * small to flip (or a bogus count) — the caller dispatches nothing.
 */
export function flipIndex(
  active: number,
  dir: -1 | 1,
  count: number,
): number | null {
  if (!Number.isInteger(count) || count < 2) return null;
  const a = Number.isInteger(active) ? active : 0;
  return (((a + dir) % count) + count) % count;
}

const NOTE_NAMES = [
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

/** MIDI note number → name, middle C (60) = C4. */
export function noteName(midi: number): string {
  return `${NOTE_NAMES[midi % 12]}${Math.floor(midi / 12) - 1}`;
}
