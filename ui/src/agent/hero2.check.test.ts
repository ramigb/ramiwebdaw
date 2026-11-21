/**
 * The hero-2 checker (evals/hero2/check.ts): a hand-made good reply
 * set — 3 clips at the burst onsets, −1 dBFS peaks, ≥5 ms fades, an
 * unchanged source — passes; too few clips, a −3 dB clip, a 2 ms
 * fade, a changed stored blob and a vanished blob each fail with a
 * readable reason.
 */
import { describe, expect, it } from "vitest";
import { checkHero2 } from "../../../evals/hero2/check";
import { BURST_ONSETS_SEC } from "../../../evals/hero2/fixture";

// Default project tempo is 90 BPM: 1 s = 1440 ticks, 1 tick ≈ 0.694 ms.
const TICKS_PER_SEC = 1440;
// What the real strip_silence produces: onset − 10 ms pad, floored to
// whole ticks; 5 ms fades ceil to 8 ticks (≈5.6 ms at 90 BPM).
const clipStart = (onset: number) => Math.floor((onset - 0.01) * TICKS_PER_SEC);
const FADE_TICKS = 8;

const clip = (
  id: string,
  start: number,
  over: Record<string, unknown> = {},
) => ({
  id,
  type: "audio_clip",
  start,
  len: 892,
  gain_db: 11,
  fade_in: FADE_TICKS,
  fade_out: FADE_TICKS,
  fade_curve: "linear",
  muted: false,
  takes: [{ audio: "a1", src_offset_sec: start / TICKS_PER_SEC }],
  active: 0,
  ...over,
});

const goodClips = () =>
  BURST_ONSETS_SEC.map((onset, i) => clip(`c${i + 1}`, clipStart(onset)));

const goodContext = (clips: unknown[] = goodClips()) => ({
  project: {
    tempo_bpm: 90,
    tracks: [
      {
        id: "t1",
        name: "Audio",
        kind: { type: "audio", arm: false, monitor: false },
        clips,
      },
    ],
  },
});

const goodAnalyses = (ids: string[]) =>
  Object.fromEntries(
    ids.map((id) => [id, { source: id, sample_rate: 48000, peak_db: -1.0 }]),
  );

const goodSource = { before: "sha256:take", after: "sha256:take" };

describe("checkHero2", () => {
  it("passes a hand-made good reply set", () => {
    const clips = goodClips();
    const result = checkHero2({
      context: goodContext(clips),
      analyses: goodAnalyses(clips.map((c) => c.id)),
      source: goodSource,
    });
    expect(result.failures).toEqual([]);
    expect(result.pass).toBe(true);
  });

  it("fails when the take is cut into only 2 clips", () => {
    const clips = goodClips().slice(0, 2);
    const result = checkHero2({
      context: goodContext(clips),
      analyses: goodAnalyses(clips.map((c) => c.id)),
      source: goodSource,
    });
    expect(result.pass).toBe(false);
    expect(result.failures.join("\n")).toMatch(/2 audio clips, expected 3/);
  });

  it("fails on a clip peaking at −3 dBFS", () => {
    const clips = goodClips();
    const analyses = goodAnalyses(clips.map((c) => c.id));
    analyses.c2 = { ...analyses.c2, peak_db: -3 };
    const result = checkHero2({
      context: goodContext(clips),
      analyses,
      source: goodSource,
    });
    expect(result.pass).toBe(false);
    expect(result.failures.join("\n")).toMatch(
      /clip "c2" peaks at -3 dBFS, expected -1/,
    );
  });

  it("fails on a 2 ms fade", () => {
    const clips = goodClips();
    // 3 ticks at 90 BPM ≈ 2.1 ms — under the 5 ms minimum.
    clips[1] = clip("c2", clips[1].start, { fade_in: 3 });
    const result = checkHero2({
      context: goodContext(clips),
      analyses: goodAnalyses(clips.map((c) => c.id)),
      source: goodSource,
    });
    expect(result.pass).toBe(false);
    expect(result.failures.join("\n")).toMatch(
      /clip "c2" fade_in is 2\.1 ms, expected ≥ 5 ms/,
    );
  });

  it("fails when the source WAV's bytes changed", () => {
    const clips = goodClips();
    const result = checkHero2({
      context: goodContext(clips),
      analyses: goodAnalyses(clips.map((c) => c.id)),
      source: { before: "sha256:take", after: "sha256:other" },
    });
    expect(result.pass).toBe(false);
    expect(result.failures.join("\n")).toMatch(/source WAV.*non-destructive/);
  });

  it("fails when the stored blob's bytes changed, naming its path", () => {
    const clips = goodClips();
    const result = checkHero2({
      context: goodContext(clips),
      analyses: goodAnalyses(clips.map((c) => c.id)),
      source: {
        ...goodSource,
        blobBefore: "sha256:blob",
        blobAfter: "sha256:other",
        blobPath: "/tmp/proj/audio/ab12",
      },
    });
    expect(result.pass).toBe(false);
    expect(result.failures.join("\n")).toMatch(
      /stored media blob "\/tmp\/proj\/audio\/ab12".*changed or vanished/,
    );
  });

  it("fails when the stored blob vanished after the turn", () => {
    const clips = goodClips();
    const result = checkHero2({
      context: goodContext(clips),
      analyses: goodAnalyses(clips.map((c) => c.id)),
      source: { ...goodSource, blobBefore: "sha256:blob" },
    });
    expect(result.pass).toBe(false);
    expect(result.failures.join("\n")).toMatch(
      /stored media blob.*changed or vanished/,
    );
  });
});
