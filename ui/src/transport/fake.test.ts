import { describe, expect, it } from "vitest";
import { FakeTransport } from "./fake";

interface Context {
  project: { name: string; tempo_bpm: number; schema_version: number };
  can_undo: boolean;
  can_redo: boolean;
}

const getContext = (t: FakeTransport) =>
  t.query({ query: "get_context", args: {} }) as Promise<Context>;

describe("FakeTransport", () => {
  it("applies set_tempo, fires onChange, and get_context reflects it", async () => {
    const t = new FakeTransport();
    let fired = 0;
    t.onChange(() => fired++);

    const r = await t.dispatch({ cmd: "set_tempo", args: { bpm: 90 } });
    expect(r).toEqual({ ok: true, value: { tempo_bpm: 90 }, changed: true });
    expect(fired).toBe(1);

    const ctx = await getContext(t);
    expect(ctx.project.tempo_bpm).toBe(90);
    expect(ctx.can_undo).toBe(true);
  });

  it("rejects an out-of-range bpm and names the range in the message", async () => {
    const t = new FakeTransport();
    let fired = 0;
    t.onChange(() => fired++);

    const r = await t.dispatch({ cmd: "set_tempo", args: { bpm: 400 } });
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(r.error.code).toBe("invalid_args");
      expect(r.error.message).toContain("40");
      expect(r.error.message).toContain("300");
    }
    expect(fired).toBe(0);
    expect((await getContext(t)).project.tempo_bpm).toBe(90);
  });

  it("undoes and redoes a tempo change", async () => {
    const t = new FakeTransport();
    await t.dispatch({ cmd: "set_tempo", args: { bpm: 90 } });
    await t.dispatch({ cmd: "set_tempo", args: { bpm: 150 } });

    const u = await t.dispatch({ cmd: "undo", args: {} });
    expect(u).toEqual({ ok: true, value: { undone: true }, changed: true });
    expect((await getContext(t)).project.tempo_bpm).toBe(90);

    const r = await t.dispatch({ cmd: "redo", args: {} });
    expect(r).toEqual({ ok: true, value: { redone: true }, changed: true });
    expect((await getContext(t)).project.tempo_bpm).toBe(150);
  });

  it("reports {undone:false} when there is nothing to undo", async () => {
    const t = new FakeTransport();
    let fired = 0;
    t.onChange(() => fired++);

    const u = await t.dispatch({ cmd: "undo", args: {} });
    expect(u).toEqual({ ok: true, value: { undone: false }, changed: false });
    expect(fired).toBe(0);
  });

  it("renames the project", async () => {
    const t = new FakeTransport();
    const r = await t.dispatch({
      cmd: "rename_project",
      args: { name: "  Boom bap  " },
    });
    expect(r).toEqual({ ok: true, value: { name: "Boom bap" }, changed: true });
    expect((await getContext(t)).project.name).toBe("Boom bap");

    const bad = await t.dispatch({
      cmd: "rename_project",
      args: { name: "   " },
    });
    expect(bad.ok).toBe(false);
  });
});

const cmd = (t: FakeTransport, name: string, args: Record<string, unknown>) =>
  t.dispatch({ cmd: name, args } as Parameters<
    FakeTransport["dispatch"]
  >[0]);

describe("FakeTransport sections + audio", () => {
  it("add_section validates its range and name like core", async () => {
    const t = new FakeTransport();
    // end <= start says so.
    const bad = await cmd(t, "add_section", {
      name: "x",
      start: 7680,
      end: 3840,
    });
    expect(bad.ok).toBe(false);
    if (!bad.ok) {
      expect(bad.error.code).toBe("invalid_args");
      expect(bad.error.message).toMatch(/end must be > start/);
    }
    // An empty name is rejected.
    const blank = await cmd(t, "add_section", {
      name: "   ",
      start: 0,
      end: 3840,
    });
    expect(blank.ok).toBe(false);
  });

  it("update_section/remove_section: a bad id lists valid ids; effective range is checked", async () => {
    const t = new FakeTransport();
    const made = await cmd(t, "add_section", {
      name: "Intro",
      start: 0,
      end: 3840,
    });
    if (!made.ok) throw new Error(made.error.message);
    const id = (made.value as { section_id: string }).section_id;

    const ctx = (await t.query({ query: "get_context", args: {} })) as {
      project: {
        sections: { id: string; name: string; start: number; end: number }[];
      };
    };
    expect(ctx.project.sections).toEqual([
      { id, name: "Intro", start: 0, end: 3840 },
    ]);

    // Bad id lists the valid section ids.
    const nope = await cmd(t, "update_section", {
      section: "id999",
      name: "x",
    });
    expect(nope.ok).toBe(false);
    if (!nope.ok) {
      expect(nope.error.message).toContain("id999");
      expect(nope.error.message).toContain(id);
    }

    // The effective range is validated: end must be > start.
    const badEnd = await cmd(t, "update_section", { section: id, end: 0 });
    expect(badEnd.ok).toBe(false);
    if (!badEnd.ok) {
      expect(badEnd.error.message).toMatch(/end must be > start/);
    }

    // An update with no fields and a no-op update are both rejected or
    // reported unchanged.
    const empty = await cmd(t, "update_section", { section: id });
    expect(empty.ok).toBe(false);
    const noop = await cmd(t, "update_section", {
      section: id,
      name: "Intro",
    });
    expect(noop).toEqual({
      ok: true,
      value: { section_id: id },
      changed: false,
    });

    const del = await cmd(t, "remove_section", { section: id });
    expect(del.ok).toBe(true);
    const gone = await cmd(t, "remove_section", { section: id });
    expect(gone.ok).toBe(false);
    if (!gone.ok) {
      expect(gone.error.message).toContain("no sections yet");
    }
  });

  it("add_track {kind:'audio'} + add_audio_clip produce the core context shapes", async () => {
    const t = new FakeTransport();
    const tr = await cmd(t, "add_track", { kind: "audio" });
    if (!tr.ok) throw new Error(tr.error.message);
    const track = (tr.value as { track_id: string }).track_id;

    const audio = t.seedAudio({
      name: "amen.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 44100,
    });
    const clip = await cmd(t, "add_audio_clip", {
      track,
      audio,
      start: 0,
      len: 7680,
    });
    expect(clip.ok).toBe(true);

    const ctx = (await t.query({ query: "get_context", args: {} })) as {
      project: {
        tracks: {
          name: string;
          role: string;
          kind: Record<string, unknown>;
          clips: Record<string, unknown>[];
        }[];
        audio: Record<string, Record<string, unknown>>;
      };
    };
    expect(ctx.project.tracks[0].name).toBe("Audio");
    expect(ctx.project.tracks[0].role).toBe("other");
    expect(ctx.project.tracks[0].kind).toEqual({
      type: "audio",
      arm: false,
      monitor: false,
    });
    // The active take's audio + src_offset_sec flatten onto the clip.
    expect(ctx.project.tracks[0].clips[0]).toMatchObject({
      type: "audio_clip",
      audio,
      src_offset_sec: 0,
      start: 0,
      len: 7680,
      gain_db: 0,
      muted: false,
      fade_curve: "linear",
    });
    // project.audio carries metadata plus the derived duration.
    expect(ctx.project.audio[audio]).toMatchObject({
      name: "amen.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 44100,
      seconds: 1,
    });
  });

  it("add_audio_clip rejects instrument tracks and unknown audio with valid ids", async () => {
    const t = new FakeTransport();
    const audio = t.seedAudio({
      name: "a.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 44100,
    });
    const tr = await cmd(t, "add_track", {
      kind: "instrument",
      instrument_preset: "starter_kit",
    });
    if (!tr.ok) throw new Error(tr.error.message);
    const track = (tr.value as { track_id: string }).track_id;

    const wrongKind = await cmd(t, "add_audio_clip", {
      track,
      audio,
      start: 0,
    });
    expect(wrongKind.ok).toBe(false);
    if (!wrongKind.ok) {
      expect(wrongKind.error.message).toMatch(/audio track/);
    }

    const noAudio = await cmd(t, "add_audio_clip", {
      track: "id999",
      audio: "id998",
      start: 0,
    });
    expect(noAudio.ok).toBe(false);
    if (!noAudio.ok) {
      expect(noAudio.error.message).toContain("id999");
    }

    const at = await cmd(t, "add_track", { kind: "audio" });
    if (!at.ok) throw new Error(at.error.message);
    const atrack = (at.value as { track_id: string }).track_id;
    const badAudio = await cmd(t, "add_audio_clip", {
      track: atrack,
      audio: "id998",
      start: 0,
    });
    expect(badAudio.ok).toBe(false);
    if (!badAudio.ok) {
      expect(badAudio.error.message).toContain("id998");
      expect(badAudio.error.message).toContain("a.wav");
    }
  });

  it("move_clips / set_clip_muted / delete_clips accept audio clips", async () => {
    const t = new FakeTransport();
    const tr = await cmd(t, "add_track", { kind: "audio" });
    if (!tr.ok) throw new Error(tr.error.message);
    const track = (tr.value as { track_id: string }).track_id;
    const audio = t.seedAudio({
      name: "a.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 44100,
    });
    const made = await cmd(t, "add_audio_clip", {
      track,
      audio,
      start: 0,
      len: 3840,
    });
    if (!made.ok) throw new Error(made.error.message);
    const clip = (made.value as { clip_id: string }).clip_id;

    const moved = await cmd(t, "move_clips", { clips: [clip], delta: 3840 });
    expect(moved.ok).toBe(true);
    const muted = await cmd(t, "set_clip_muted", {
      clips: [clip],
      muted: true,
    });
    expect(muted.ok).toBe(true);

    const ctx = (await t.query({ query: "get_context", args: {} })) as {
      project: {
        tracks: { clips: { start: number; muted: boolean }[] }[];
      };
    };
    expect(ctx.project.tracks[0].clips[0].start).toBe(3840);
    expect(ctx.project.tracks[0].clips[0].muted).toBe(true);

    const del = await cmd(t, "delete_clips", { clips: [clip] });
    expect(del.ok).toBe(true);
  });

  it("trim/split of an audio clip report a clear not-implemented error", async () => {
    const t = new FakeTransport();
    const tr = await cmd(t, "add_track", { kind: "audio" });
    if (!tr.ok) throw new Error(tr.error.message);
    const track = (tr.value as { track_id: string }).track_id;
    const audio = t.seedAudio({
      name: "a.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 44100,
    });
    const made = await cmd(t, "add_audio_clip", {
      track,
      audio,
      start: 0,
      len: 3840,
    });
    if (!made.ok) throw new Error(made.error.message);
    const clip = (made.value as { clip_id: string }).clip_id;

    const trim = await cmd(t, "trim_clip", { clip, len: 1920 });
    expect(trim.ok).toBe(false);
    if (!trim.ok) {
      expect(trim.error.message).toMatch(/not implemented/i);
    }
    const split = await cmd(t, "split_clip", { clip, at: 1920 });
    expect(split.ok).toBe(false);
    if (!split.ok) {
      expect(split.error.message).toMatch(/not implemented/i);
    }
  });

  it("audio_peaks returns deterministic peaks for a seeded file and validates like core", async () => {
    const t = new FakeTransport();
    const audio = t.seedAudio({
      name: "a.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 44100,
    });

    const reply = (await t.query({
      query: "audio_peaks",
      args: { audio, buckets: 8 },
    })) as { audio: string; buckets: number; peaks: [number, number][] };
    expect(reply.audio).toBe(audio);
    expect(reply.buckets).toBe(8);
    expect(reply.peaks).toHaveLength(8);
    // Sine envelope: near-silent edges, ~0.8 mid-file, symmetric min.
    expect(reply.peaks[0][1]).toBeLessThan(0.2);
    expect(reply.peaks[4][1]).toBeGreaterThan(0.7);
    for (const [mn, mx] of reply.peaks) {
      expect(mn).toBeCloseTo(-mx, 10);
    }
    // Deterministic: a repeat call returns identical peaks.
    const again = (await t.query({
      query: "audio_peaks",
      args: { audio, buckets: 8 },
    })) as { peaks: [number, number][] };
    expect(again.peaks).toEqual(reply.peaks);

    // buckets must be an integer 1–4096; the error names the range.
    for (const buckets of [0, -1, 4097, 2.5, "8", undefined]) {
      await expect(
        t.query({ query: "audio_peaks", args: { audio, buckets } }),
      ).rejects.toThrow(/1 and 4096/);
    }
    // An unknown audio id errors and lists the valid ids.
    await expect(
      t.query({
        query: "audio_peaks",
        args: { audio: "nope", buckets: 8 },
      }),
    ).rejects.toThrow(/nope.*a\.wav/);
  });
});
