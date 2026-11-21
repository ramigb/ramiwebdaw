import { describe, expect, it } from "vitest";
import {
  DEFAULT_BASE,
  flipIndex,
  noteForCode,
  OCTAVE_DOWN_CODE,
  OCTAVE_UP_CODE,
  shiftOctave,
} from "./keyboard";

describe("noteForCode", () => {
  it("maps the lower row from base", () => {
    expect(noteForCode("KeyZ", DEFAULT_BASE)).toBe(48);
    expect(noteForCode("KeyM", DEFAULT_BASE)).toBe(59);
    expect(noteForCode("Comma", DEFAULT_BASE)).toBe(60);
    expect(noteForCode("Slash", DEFAULT_BASE)).toBe(64);
  });

  it("maps the upper row from base + 12", () => {
    expect(noteForCode("KeyQ", DEFAULT_BASE)).toBe(60);
    expect(noteForCode("KeyU", DEFAULT_BASE)).toBe(71);
    expect(noteForCode("KeyI", DEFAULT_BASE)).toBe(72);
    expect(noteForCode("KeyP", DEFAULT_BASE)).toBe(76);
  });

  it("maps black keys", () => {
    expect(noteForCode("KeyS", DEFAULT_BASE)).toBe(49);
    expect(noteForCode("Digit2", DEFAULT_BASE)).toBe(61);
  });

  it("shifts with the base", () => {
    expect(noteForCode("KeyZ", 60)).toBe(60);
    expect(noteForCode("KeyQ", 36)).toBe(48);
  });

  it("returns null for unmapped codes", () => {
    expect(noteForCode("Space", DEFAULT_BASE)).toBeNull();
    expect(noteForCode("F6", DEFAULT_BASE)).toBeNull();
    expect(noteForCode("BracketLeft", DEFAULT_BASE)).toBeNull();
    expect(noteForCode("", DEFAULT_BASE)).toBeNull();
  });

  it("returns null outside the MIDI range", () => {
    expect(noteForCode("Slash", 112)).toBeNull(); // 128
    expect(noteForCode("KeyP", 108)).toBeNull(); // 136
    expect(noteForCode("Slash", 111)).toBe(127);
    expect(noteForCode("KeyZ", -1)).toBeNull();
  });
});

describe("shiftOctave", () => {
  it("moves in steps of 12", () => {
    expect(shiftOctave(48, 1)).toBe(60);
    expect(shiftOctave(48, -1)).toBe(36);
  });

  it("clamps at 0 and 108", () => {
    expect(shiftOctave(0, -1)).toBe(0);
    expect(shiftOctave(12, -1)).toBe(0);
    expect(shiftOctave(108, 1)).toBe(108);
    expect(shiftOctave(96, 1)).toBe(108);
  });
});

describe("octave shift codes", () => {
  it("uses Minus/Equal", () => {
    expect(OCTAVE_DOWN_CODE).toBe("Minus");
    expect(OCTAVE_UP_CODE).toBe("Equal");
  });
});

describe("flipIndex", () => {
  it("steps to the next and previous alternative", () => {
    expect(flipIndex(0, 1, 3)).toBe(1);
    expect(flipIndex(1, -1, 3)).toBe(0);
  });

  it("wraps around both ends of the stack", () => {
    expect(flipIndex(2, 1, 3)).toBe(0);
    expect(flipIndex(0, -1, 3)).toBe(2);
  });

  it("returns null for a stack with one or no variant", () => {
    expect(flipIndex(0, 1, 1)).toBeNull();
    expect(flipIndex(0, -1, 1)).toBeNull();
    expect(flipIndex(0, 1, 0)).toBeNull();
  });
});
