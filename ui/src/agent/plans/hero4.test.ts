/**
 * The hero-4 plan (evals/hero4 drives it over a real headless): step
 * functions are fed canned tool results — a `get_context` song, a
 * `split_stems` job id, `job_status` snapshots. The poll step repeats
 * with delayMs while "running", hands the drums stem's audio id to the
 * slicer step on "done", and stops with a clear sentence on job error,
 * on a tool error (e.g. the model_missing reply when htdemucs isn't
 * downloaded), and after 30 polls. Fresh plans don't share poll state.
 */
import { describe, expect, it } from "vitest";
import type {
  ScriptedStep,
  ScriptedStepResult,
  ScriptedToolCall,
} from "../scripted";
import { hero4Plan } from "./hero4";

const SONG = "a_song";
const STEM = "a_drums";
const KIT_TRACK = "t_kit";
const JOB = "stems-1";

const call = (step: ScriptedStep, results: unknown[]): ScriptedStepResult =>
  typeof step === "function"
    ? step({ lastToolResults: results, prompt: "" })
    : step;

const names = (r: ScriptedStepResult): string[] =>
  (r.toolCalls ?? []).map((c: ScriptedToolCall) => c.name);

const songContext = {
  project: {
    tempo_bpm: 120,
    audio: {
      [SONG]: {
        id: SONG,
        hash: "h_song",
        name: "song.wav",
        sample_rate: 44100,
        channels: 2,
        frames: 352800,
      },
    },
    tracks: [
      {
        id: "t_song",
        kind: { type: "audio", arm: false, monitor: false },
        clips: [
          {
            id: "c1",
            type: "audio_clip",
            takes: [{ audio: SONG, src_offset_sec: 0 }],
            active: 0,
          },
        ],
      },
    ],
    slots: {},
  },
};

const running = (progress = 0.4) => ({
  job_id: JOB,
  kind: "split_stems",
  state: "running",
  progress,
});

const done = {
  job_id: JOB,
  kind: "split_stems",
  state: "done",
  progress: 1,
  result: {
    tracks: [
      { stem: "drums", track_id: "t_stem", audio_id: STEM, clip_id: "c_stem" },
    ],
  },
};

const slicerContext = {
  project: {
    audio: {},
    slots: { s1: { id: "s1", track: KIT_TRACK, variants: ["p1"], active: 0 } },
    tracks: [
      {
        id: KIT_TRACK,
        kind: {
          type: "instrument",
          instrument: {
            type: "slicer",
            audio: STEM,
            markers_sec: [0, 0.25, 0.75],
            root_key: 36,
          },
        },
        clips: [],
      },
    ],
  },
};

describe("hero4 plan", () => {
  it("splits only the drums stem of the song's audio", () => {
    const plan = hero4Plan();
    expect(names(call(plan[0], []))).toEqual(["get_context"]);
    const split = call(plan[1], [songContext]);
    expect(split.toolCalls).toEqual([
      { name: "split_stems", args: { audio: SONG, stems: ["drums"] } },
    ]);
  });

  it("says so when there is no song to split", () => {
    const plan = hero4Plan();
    const r = call(plan[1], [{ project: { tracks: [], audio: {} } }]);
    expect(r.toolCalls).toBeUndefined();
    expect(r.text).toMatch(/can't find an imported song/);
  });

  it("repeats job_status with a delay while the job runs", () => {
    const plan = hero4Plan();
    const first = call(plan[2], [{ job_id: JOB }]);
    expect(first).toMatchObject({
      repeat: true,
      delayMs: 1000,
      toolCalls: [{ name: "job_status", args: { job_id: JOB } }],
    });
    const again = call(plan[2], [running(0.7)]);
    expect(again).toMatchObject({
      repeat: true,
      toolCalls: [{ name: "job_status", args: { job_id: JOB } }],
    });
  });

  it("builds the kit on the drums stem once the job is done", () => {
    const plan = hero4Plan();
    call(plan[2], [{ job_id: JOB }]);
    const landed = call(plan[2], [done]);
    expect(landed.repeat).toBeUndefined();
    expect(names(landed)).toEqual(["add_track"]);

    const slicer = call(plan[3], [{ track_id: KIT_TRACK }]);
    expect(slicer.toolCalls).toEqual([
      {
        name: "set_instrument",
        args: { track: KIT_TRACK, preset: "slicer", audio: STEM },
      },
    ]);
    const chop = call(plan[4], [{ track_id: KIT_TRACK }]);
    expect(chop.toolCalls).toEqual([
      {
        name: "auto_slice",
        args: { track: KIT_TRACK, method: "transients", sensitivity: 0.1 },
      },
    ]);
  });

  it("lights a step per slice and places the pattern clip", () => {
    const plan = hero4Plan();
    const place = call(plan[6], [
      { pattern_id: "p1", slot_id: "s1" },
      slicerContext,
    ]);
    const calls = place.toolCalls ?? [];
    expect(calls[0]).toEqual({
      name: "add_pattern_clip",
      args: { track: KIT_TRACK, pattern: "p1", start: 0 },
    });
    const toggles = calls.filter((c) => c.name === "toggle_step");
    expect(toggles.map((c) => c.args?.key)).toEqual([36, 37, 38]);
    for (const c of toggles) {
      expect(c.args?.pattern).toBe("p1");
      const step = c.args?.step as number;
      expect(step).toBeGreaterThanOrEqual(0);
      expect(step).toBeLessThan(16);
    }
  });

  it("stops with a clear sentence on job error and on cancel", () => {
    const plan = hero4Plan();
    call(plan[2], [{ job_id: JOB }]);
    const failed = call(plan[2], [
      { job_id: JOB, state: "error", error: "demucs blew up" },
    ]);
    expect(failed.toolCalls).toBeUndefined();
    expect(failed.repeat).toBeUndefined();
    expect(failed.text).toBe("stem split failed: demucs blew up");

    const cancelled = call(plan[2], [{ job_id: JOB, state: "cancelled" }]);
    expect(cancelled.toolCalls).toBeUndefined();
    expect(cancelled.text).toMatch(/cancelled/);
  });

  it("stops with the tool error when split_stems itself fails", () => {
    const plan = hero4Plan();
    const r = call(plan[2], [
      {
        error: {
          code: "model_missing",
          message: 'model "htdemucs" is not downloaded',
        },
      },
    ]);
    expect(r.toolCalls).toBeUndefined();
    expect(r.text).toBe(
      'stem split failed: model "htdemucs" is not downloaded',
    );
  });

  it("gives up after 30 polls", () => {
    const plan = hero4Plan();
    call(plan[2], [{ job_id: JOB }]);
    for (let i = 0; i < 29; i++) {
      expect(call(plan[2], [running()]).repeat).toBe(true);
    }
    const last = call(plan[2], [running()]);
    expect(last.toolCalls).toBeUndefined();
    expect(last.text).toBe("stem split did not finish in 30 polls");
  });

  it("does not share poll state between plan() calls", () => {
    const a = hero4Plan();
    const b = hero4Plan();
    call(a[2], [{ job_id: JOB }]);
    for (let i = 0; i < 29; i++) call(a[2], [running()]);
    expect(call(a[2], [running()]).text).toMatch(/30 polls/);
    // b still has its full 30 polls.
    expect(call(b[2], [{ job_id: JOB }]).repeat).toBe(true);
  });
});
