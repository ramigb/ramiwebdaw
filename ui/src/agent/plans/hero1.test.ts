/**
 * The hero-1 checker (evals/hero1/check.ts): a hand-made good reply
 * set — a slicer on the fixture audio with markers on the hits, a note
 * per slice key, and a render onset per lit step — passes; markers off
 * by 6 ms fail while 4 ms pass; the kit-pads variant (every pad on the
 * fixture audio, slice = start fraction × duration) passes; a slice
 * with no note on its row fails.
 */
import { describe, expect, it } from "vitest";
import { checkHero1 } from "../../../../evals/hero1/check";
import { HIT_TIMES_SEC } from "../../../../evals/hero1/fixture";

const AUDIO_ID = "a1";
// The fixture WAV is 2.0 s at 48 kHz — what import_audio reports.
const AUDIO = {
  id: AUDIO_ID,
  hash: "deadbeef",
  name: "drum-loop.wav",
  sample_rate: 48000,
  channels: 1,
  frames: 96000,
};

const STEPS = [4, 8, 12, 15];
const TICKS_PER_STEP = 240;
// 90 BPM, PPQ 960: one tick is 1/1440 s.
const TICK_SEC = 60 / (960 * 90);

const slicerTrack = (markers: number[]) => ({
  id: "tk1",
  name: "Chop",
  color: 0,
  role: "drums",
  kind: {
    type: "instrument",
    instrument: {
      type: "slicer",
      audio: AUDIO_ID,
      markers_sec: markers,
      root_key: 36,
      params: {},
    },
  },
  clips: [
    {
      type: "pattern_clip",
      id: "c1",
      slot: "s1",
      start: 0,
      len: 3840,
      offset: 0,
      muted: false,
    },
  ],
  mute: false,
  solo: false,
});

const kitTrack = () => ({
  id: "tk1",
  name: "Kit",
  color: 0,
  role: "drums",
  kind: {
    type: "instrument",
    instrument: {
      type: "sampler",
      mode: {
        type: "kit",
        pads: HIT_TIMES_SEC.map((t, i) => ({
          id: `pad${i}`,
          key: 36 + i,
          sample: AUDIO_ID,
          gain_db: 0,
          start: t / 2, // fraction of the 2.0 s fixture
          end: i + 1 < HIT_TIMES_SEC.length ? HIT_TIMES_SEC[i + 1] / 2 : 1,
          attack_ms: 0.6,
          release_ms: 0.6,
        })),
      },
    },
  },
  clips: [
    {
      type: "pattern_clip",
      id: "c1",
      slot: "s1",
      start: 0,
      len: 3840,
      offset: 0,
      muted: false,
    },
  ],
  mute: false,
  solo: false,
});

const goodContext = (track: unknown) => ({
  project: {
    tempo_bpm: 90,
    audio: { [AUDIO_ID]: AUDIO },
    tracks: [track],
    slots: {
      s1: { id: "s1", track: "tk1", variants: ["p1"], active: 0 },
    },
    patterns: { p1: { id: "p1" } },
  },
});

const goodNotes = () =>
  HIT_TIMES_SEC.map((_, i) => ({
    id: `n${i}`,
    key: 36 + i,
    start: STEPS[i] * TICKS_PER_STEP,
    len: TICKS_PER_STEP,
    vel: 0.8,
  }));

const patternReply = (notes: unknown[]) => ({
  pattern: {
    id: "p1",
    name: "Pattern 1",
    length_ticks: 3840,
    swing: 0,
    notes,
  },
});

const renderReply = (onsets: number[]) => ({
  range: { start: 0, end: 3840 },
  tracks: ["tk1"],
  sample_rate: 48000,
  peak_db: -8.2,
  duration: 3840 * TICK_SEC,
  onsets,
});

const goodReplies = (track: unknown) => ({
  audioId: AUDIO_ID,
  context: goodContext(track),
  patterns: { p1: patternReply(goodNotes()) },
  render: renderReply(STEPS.map((s) => s * TICKS_PER_STEP * TICK_SEC)),
});

describe("checkHero1", () => {
  it("passes a good slicer result", () => {
    const result = checkHero1(goodReplies(slicerTrack(HIT_TIMES_SEC)));
    expect(result.failures).toEqual([]);
    expect(result.pass).toBe(true);
  });

  it("fails when markers are 6 ms off the hits", () => {
    const off = HIT_TIMES_SEC.map((t) => t + 0.006);
    const result = checkHero1(goodReplies(slicerTrack(off)));
    expect(result.pass).toBe(false);
    expect(result.failures.join("\n")).toMatch(/within 5 ms of the hit at/);
  });

  it("passes when markers are 4 ms off the hits", () => {
    const off = HIT_TIMES_SEC.map((t) => t + 0.004);
    const result = checkHero1(goodReplies(slicerTrack(off)));
    expect(result.failures).toEqual([]);
    expect(result.pass).toBe(true);
  });

  it("passes a kit whose pads all play the fixture audio", () => {
    const result = checkHero1(goodReplies(kitTrack()));
    expect(result.failures).toEqual([]);
    expect(result.pass).toBe(true);
  });

  it("fails when a slice row has no note", () => {
    const notes = goodNotes().filter((n) => n.key !== 38);
    const result = checkHero1({
      audioId: AUDIO_ID,
      context: goodContext(slicerTrack(HIT_TIMES_SEC)),
      patterns: { p1: patternReply(notes) },
      render: renderReply(notes.map((n) => n.start * TICK_SEC)),
    });
    expect(result.pass).toBe(false);
    expect(result.failures.join("\n")).toMatch(/key 38/);
  });

  it("fails on an extra slice far from every hit", () => {
    const result = checkHero1(
      goodReplies(slicerTrack([...HIT_TIMES_SEC, 1.9])),
    );
    expect(result.pass).toBe(false);
    expect(result.failures.join("\n")).toMatch(/extra slice at 1\.900 s/);
  });

  it("fails when the render is silent", () => {
    const result = checkHero1({
      ...goodReplies(slicerTrack(HIT_TIMES_SEC)),
      render: renderReply([]),
    });
    expect(result.pass).toBe(false);
    expect(result.failures.join("\n")).toMatch(
      /render.*silent|no rendered onset/,
    );
  });
});
