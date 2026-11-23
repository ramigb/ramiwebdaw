/**
 * The hero-4 checker (evals/hero4/check.ts): a hand-made good reply
 * set — a "stem:drums" audio derived from the fixture, a slicer on it
 * with a marker at 0 (allowed: auto_slice's "grid" method always
 * marks the file start, and a hand-set marker may sit there) plus one
 * per hit, a pattern lighting every slice row, the stem samples equal
 * to the source drum loop, unchanged digests — passes. A missing
 * stem, the unsplit mix as "stem" (corr ≈0.4 < 0.8, computed here
 * not assumed), a marker 15 ms off, an extra slice off every hit,
 * and no step pattern each fail with a readable reason. The fixture
 * itself is byte-deterministic.
 */
import { describe, expect, it } from "vitest";
import {
  checkHero4,
  pearson,
  type Hero4Replies,
} from "../../../evals/hero4/check";
import {
  DRUMS_CORR_MIN,
  DURATION_SEC,
  drumLoopMono,
  fixtureWavBytes,
  HIT_TIMES_SEC,
  mixMono,
} from "../../../evals/hero4/fixture";

const SRC = "a1";
const STEM = "a_drums";
const SLICER_TRACK = "t_kit";

/**
 * Markers a good turn produces: one per hit plus the file start — a
 * slice start at ~0 stays allowed because auto_slice's "grid" method
 * always marks it and a hand-set marker may sit there ("transients"
 * forces nothing at 0, though a real onset can land there).
 */
const goodMarkers = () => [0, ...HIT_TIMES_SEC];

/** Slices map to keys root+i: marker 0 → 36, first hit → 37, … */
const goodNotes = () =>
  goodMarkers().map((_, i) => ({ key: 36 + i, start: i * 240, len: 240 }));

const slicerTrack = (markers: number[]) => ({
  id: SLICER_TRACK,
  name: "Kit",
  kind: {
    type: "instrument",
    instrument: {
      type: "slicer",
      audio: STEM,
      root_key: 36,
      markers_sec: markers,
    },
  },
  clips: [{ id: "pc1", type: "pattern_clip", start: 0, slot: "sl1" }],
});

const audioClip = (id: string, audio: string) => ({
  id,
  type: "audio_clip",
  start: 0,
  len: 1920,
  gain_db: 0,
  takes: [{ audio, src_offset_sec: 0 }],
  active: 0,
});

const goodContext = (markers: number[] = goodMarkers()) => ({
  project: {
    tempo_bpm: 120,
    audio: {
      [SRC]: {
        id: SRC,
        hash: "h_src",
        name: "song.wav",
        sample_rate: 44100,
        channels: 2,
        frames: Math.round(DURATION_SEC * 44100),
      },
      [STEM]: {
        id: STEM,
        hash: "h_stem",
        name: "song (drums).wav",
        sample_rate: 44100,
        channels: 1,
        frames: Math.round(DURATION_SEC * 44100),
        derived_from: { audio: SRC, kind: "stem:drums" },
      },
    },
    slots: {
      sl1: { id: "sl1", track: SLICER_TRACK, variants: ["p1"], active: 0 },
    },
    tracks: [
      {
        id: "t_song",
        name: "Song",
        kind: { type: "audio", arm: false, monitor: false },
        clips: [audioClip("c1", SRC)],
      },
      {
        id: "t_stem",
        name: "Drums stem",
        kind: { type: "audio", arm: false, monitor: false },
        clips: [audioClip("c2", STEM)],
      },
      slicerTrack(markers),
    ],
  },
});

const goodPatterns = () => ({
  p1: { pattern: { notes: goodNotes() } },
});

const goodSource = {
  before: "sha256:song",
  after: "sha256:song",
  blobBefore: "sha256:blob",
  blobAfter: "sha256:blob",
  blobPath: "/tmp/proj/audio/h_src",
};

const goodReplies = (): Hero4Replies => ({
  audioId: SRC,
  context: goodContext(),
  stemMono: drumLoopMono(),
  patterns: goodPatterns(),
  source: { ...goodSource },
});

describe("hero4 fixture", () => {
  it("is byte-deterministic", () => {
    expect(fixtureWavBytes()).toEqual(fixtureWavBytes());
    expect(drumLoopMono()).toEqual(drumLoopMono());
  });

  it("plants hits inside the duration, none at 0", () => {
    expect(HIT_TIMES_SEC).toHaveLength(16);
    for (const h of HIT_TIMES_SEC) {
      expect(h).toBeGreaterThan(0);
      expect(h).toBeLessThan(DURATION_SEC);
    }
    const sorted = [...HIT_TIMES_SEC].sort((a, b) => a - b);
    expect(HIT_TIMES_SEC).toEqual(sorted);
  });
});

describe("checkHero4", () => {
  it("passes a hand-made good reply set", () => {
    const result = checkHero4(goodReplies());
    expect(result.failures).toEqual([]);
    expect(result.pass).toBe(true);
  });

  it("fails when there is no drums stem", () => {
    const context = goodContext();
    const project = context.project as { audio: object; tracks: unknown[] };
    project.audio = { [SRC]: (project.audio as Record<string, unknown>)[SRC] };
    project.tracks = (project.tracks as unknown[]).filter(
      (t) => (t as { id: string }).id !== "t_stem",
    );
    const result = checkHero4({ ...goodReplies(), context });
    expect(result.pass).toBe(false);
    expect(result.failures.join("\n")).toMatch(/no drums stem/);
  });

  it("fails when the stem is really the unsplit mix", () => {
    const corr = pearson(mixMono(), drumLoopMono());
    expect(corr).toBeLessThan(DRUMS_CORR_MIN);
    const result = checkHero4({ ...goodReplies(), stemMono: mixMono() });
    expect(result.pass).toBe(false);
    expect(result.failures.join("\n")).toMatch(/correlates.*≥ 0\.8/);
  });

  it("fails on a slice 15 ms off a hit", () => {
    const markers = goodMarkers().map((m, i) => (i === 4 ? m + 0.015 : m));
    const result = checkHero4({
      ...goodReplies(),
      context: goodContext(markers),
    });
    expect(result.pass).toBe(false);
    expect(result.failures.join("\n")).toMatch(/15\.0 ms/);
  });

  it("tells the agent to lower sensitivity and re-slice on an extra slice", () => {
    // 4.36 s sits 110 ms past the hit at 4.25 s — a false transient.
    const markers = [...goodMarkers(), 4.36];
    const result = checkHero4({
      ...goodReplies(),
      context: goodContext(markers),
    });
    expect(result.pass).toBe(false);
    const text = result.failures.join("\n");
    expect(text).toMatch(/extra slice at 4\.360 s — 110\.0 ms/);
    expect(text).toMatch(
      /lower auto_slice sensitivity \(≈ 0\.1–0\.2 on a stem\) and re-slice/,
    );
  });

  it("fails when no pattern plays the slices", () => {
    const context = goodContext();
    (context.project as { slots: object }).slots = {};
    const track = slicerTrack(goodMarkers());
    track.clips = [];
    const project = context.project as { tracks: unknown[] };
    project.tracks = [
      ...(project.tracks as unknown[]).filter(
        (t) => (t as { id: string }).id !== SLICER_TRACK,
      ),
      track,
    ];
    const result = checkHero4({ ...goodReplies(), context });
    expect(result.pass).toBe(false);
    expect(result.failures.join("\n")).toMatch(/has no pattern/);
  });
});
