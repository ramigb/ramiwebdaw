import { describe, expect, it } from "vitest";
import { chipText } from "./chips";

describe("chipText", () => {
  it("describes tempo changes", () => {
    expect(chipText("set_tempo", { bpm: 90 })).toBe("Set tempo to 90 BPM");
  });

  it("describes hear queries in flight and completed", () => {
    expect(chipText("hear", {})).toBe("Listening to mix (perceptual audit)");
    expect(chipText("hear", { compare_moment: "m1" })).toBe(
      "Comparing mix vs m1",
    );
    expect(
      chipText("hear", {}, { summary: "Drums:Snare is +18.0 ms late (obvious)" }),
    ).toBe("Heard mix: Drums:Snare is +18.0 ms late (obvious)");
  });

  it("describes a step toggle with a 1-based step number", () => {
    expect(chipText("toggle_step", { pattern: "p1", key: 36, step: 4 })).toBe(
      "Step 5 on key 36 toggled",
    );
  });

  it("counts added notes, singular and plural", () => {
    const notes = Array.from({ length: 12 }, (_, i) => ({
      key: 36,
      start: i * 240,
      len: 240,
    }));
    expect(chipText("add_notes", { pattern: "p1", notes })).toBe(
      "Added 12 notes",
    );
    expect(
      chipText("add_notes", {
        pattern: "p1",
        notes: [{ key: 36, start: 0, len: 240 }],
      }),
    ).toBe("Added 1 note");
  });

  it("falls back to a humanized name plus compact args", () => {
    expect(chipText("set_audio_device", { id: "usb-dac" })).toBe(
      'Set audio device {"id":"usb-dac"}',
    );
    expect(chipText("listen", { tracks: ["t1", "t2"] })).toBe(
      "Rendering audio snippet (2 tracks)",
    );
    expect(chipText("listen", {}, { duration_sec: 4.0, wav_base64: "AAA" })).toBe(
      "Listened to mix (4.0s)",
    );
    expect(chipText("some_future_tool", {})).toBe("Some future tool");
  });

  it("renders errors as ✗ with a truncated message", () => {
    const result = {
      error: {
        code: "invalid_args",
        message: "bpm must be between 40 and 300",
      },
    };
    expect(chipText("set_tempo", { bpm: 999 }, result)).toBe(
      "✗ set_tempo: bpm must be between 40 and 300",
    );
    const long = {
      error: { code: "x", message: "m".repeat(100) },
    };
    expect(chipText("whatever", {}, long)).toBe(
      `✗ whatever: ${"m".repeat(60)}`,
    );
  });
});
