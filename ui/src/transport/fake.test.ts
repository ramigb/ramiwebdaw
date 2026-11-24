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

    const r = await t.dispatch({ cmd: "set_tempo", args: { bpm: 120 } });
    expect(r).toEqual({ ok: true, value: { tempo_bpm: 120 }, changed: true });
    expect(fired).toBe(1);

    const ctx = await getContext(t);
    expect(ctx.project.tempo_bpm).toBe(120);
    expect(ctx.can_undo).toBe(true);
  });

  it("a same-value set_tempo is a no-op: changed:false, no onChange, no undo step", async () => {
    const t = new FakeTransport();
    let fired = 0;
    t.onChange(() => fired++);

    // 90 is the default project's tempo.
    const r = await t.dispatch({ cmd: "set_tempo", args: { bpm: 90 } });
    expect(r).toEqual({ ok: true, value: { tempo_bpm: 90 }, changed: false });
    expect(fired).toBe(0);
    expect((await getContext(t)).can_undo).toBe(false);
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

    // Same value → changed:false, no undo step (like set_tempo).
    const noop = await t.dispatch({
      cmd: "rename_project",
      args: { name: "Boom bap" },
    });
    expect(noop).toEqual({
      ok: true,
      value: { name: "Boom bap" },
      changed: false,
    });

    const bad = await t.dispatch({
      cmd: "rename_project",
      args: { name: "   " },
    });
    expect(bad.ok).toBe(false);
  });

  it("play and get_transport report audible", async () => {
    const t = new FakeTransport();
    const r = await t.dispatch({ cmd: "play", args: {} });
    // The fake models a working output: always audible, never a hint.
    expect(r).toEqual({
      ok: true,
      value: { playing: true, audible: true },
      changed: false,
    });

    const tr = (await t.query({ query: "get_transport", args: {} })) as {
      playing: boolean;
      audible: boolean;
      hint?: string;
    };
    expect(tr.playing).toBe(true);
    expect(tr.audible).toBe(true);
    expect(tr.hint).toBeUndefined();
  });

  it("get_transport reports previewing and pending_switch_ticks", async () => {
    const t = new FakeTransport();
    const transport = () =>
      t.query({ query: "get_transport", args: {} }) as Promise<{
        previewing: string | null;
        pending_switch_ticks: number | null;
      }>;

    // No engine behind the fake: `previewing` is the fake's own
    // preview flag and there is no quantized-switch queue to read.
    expect(await transport()).toMatchObject({
      previewing: null,
      pending_switch_ticks: null,
    });

    // A commit lands a history moment; previewing it shows on
    // get_transport until the preview is exited.
    await cmd(t, "rename_project", { name: "Beats" });
    const hist = await cmd(t, "list_history", { limit: 1 });
    expect(hist.ok).toBe(true);
    if (!hist.ok) return;
    const id = (hist.value as { entries: { id: string }[] }).entries[0].id;
    await cmd(t, "preview_moment", { moment: id });
    expect((await transport()).previewing).toBe(id);
    await cmd(t, "preview_moment", { moment: null });
    expect((await transport()).previewing).toBeNull();
  });
});

const cmd = (t: FakeTransport, name: string, args: Record<string, unknown>) =>
  t.dispatch({ cmd: name, args } as Parameters<FakeTransport["dispatch"]>[0]);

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

  it("seedAudio assigns order like next_audio_order and get_context carries it", async () => {
    const t = new FakeTransport();
    const a = t.seedAudio({
      name: "a.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 44100,
    });
    const b = t.seedAudio({
      name: "b.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 44100,
    });
    // An explicit order seeds an older-project shape; the next
    // auto-assigned order is still one above the highest existing.
    const c = t.seedAudio({
      name: "c.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 44100,
      order: 9,
    });
    const d = t.seedAudio({
      name: "d.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 44100,
    });

    const ctx = (await t.query({ query: "get_context", args: {} })) as {
      project: { audio: Record<string, { order: number }> };
    };
    expect(ctx.project.audio[a].order).toBe(1);
    expect(ctx.project.audio[b].order).toBe(2);
    expect(ctx.project.audio[c].order).toBe(9);
    expect(ctx.project.audio[d].order).toBe(10);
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

describe("FakeTransport clip gain + fades", () => {
  /** An audio track with one 1-bar audio clip; returns {track, clip}. */
  const seedAudioClip = async (t: FakeTransport) => {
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
    return { track, clip: (made.value as { clip_id: string }).clip_id };
  };

  /** One instrument track with one pattern clip — the wrong-kind id. */
  const seedPatternClip = async (t: FakeTransport) => {
    const tr = await cmd(t, "add_track", { kind: "instrument" });
    if (!tr.ok) throw new Error(tr.error.message);
    const track = (tr.value as { track_id: string }).track_id;
    const pat = await cmd(t, "create_pattern", { track });
    if (!pat.ok) throw new Error(pat.error.message);
    const { slot_id } = pat.value as { slot_id: string };
    const made = await cmd(t, "add_pattern_clip", {
      track,
      slot: slot_id,
      start: 0,
    });
    if (!made.ok) throw new Error(made.error.message);
    return (made.value as { clip_id: string }).clip_id;
  };

  const clipOf = async (t: FakeTransport, track: string, clip: string) => {
    const ctx = (await t.query({ query: "get_track", args: { track } })) as {
      track: { clips: Record<string, unknown>[] };
    };
    return ctx.track.clips.find((c) => c.id === clip)!;
  };

  it("set_clip_gain writes gain_db, names the dB range on out-of-range, lists audio ids, and undoes", async () => {
    const t = new FakeTransport();
    const { track, clip } = await seedAudioClip(t);
    const pclip = await seedPatternClip(t);

    const r = await cmd(t, "set_clip_gain", { clip, gain_db: -6 });
    expect(r).toEqual({
      ok: true,
      value: { clip_id: clip, gain_db: -6 },
      changed: true,
    });
    expect((await clipOf(t, track, clip)).gain_db).toBe(-6);

    // Same value → changed:false, no undo step (like set_tempo).
    const noop = await cmd(t, "set_clip_gain", { clip, gain_db: -6 });
    expect(noop).toEqual({
      ok: true,
      value: { clip_id: clip, gain_db: -6 },
      changed: false,
    });

    // One undo step restores the previous gain.
    const u = await cmd(t, "undo", {});
    expect(u.ok).toBe(true);
    expect((await clipOf(t, track, clip)).gain_db).toBe(0);
    await cmd(t, "set_clip_gain", { clip, gain_db: -6 });

    // Out of range errors and names the −60..24 dB bounds.
    for (const gain_db of [-61, 25, Number.NaN]) {
      const bad = await cmd(t, "set_clip_gain", { clip, gain_db });
      expect(bad.ok).toBe(false);
      if (!bad.ok) {
        expect(bad.error.code).toBe("invalid_args");
        expect(bad.error.message).toContain("-60");
        expect(bad.error.message).toContain("24");
      }
    }

    // An unknown id lists the valid audio clip ids.
    const nope = await cmd(t, "set_clip_gain", { clip: "id999", gain_db: 0 });
    expect(nope.ok).toBe(false);
    if (!nope.ok) {
      expect(nope.error.message).toContain("id999");
      expect(nope.error.message).toContain(clip);
    }

    // A pattern clip errors saying the command needs an audio clip.
    const wrong = await cmd(t, "set_clip_gain", { clip: pclip, gain_db: 0 });
    expect(wrong.ok).toBe(false);
    if (!wrong.ok) {
      expect(wrong.error.message).toContain("pattern clip");
      expect(wrong.error.message).toContain("audio clips only");
    }
  });

  it("set_clip_fades merges omitted fields, enforces the len bound, validates curve/ids, and undoes", async () => {
    const t = new FakeTransport();
    const { track, clip } = await seedAudioClip(t);
    const pclip = await seedPatternClip(t);

    // All three fields omitted is an error with an example.
    const none = await cmd(t, "set_clip_fades", { clip });
    expect(none.ok).toBe(false);
    if (!none.ok) {
      expect(none.error.code).toBe("invalid_args");
      expect(none.error.message).toContain("fade_in");
    }

    const r = await cmd(t, "set_clip_fades", {
      clip,
      fade_in: 48,
      curve: "equal_power",
    });
    expect(r).toEqual({
      ok: true,
      value: {
        clip_id: clip,
        fade_in: 48,
        fade_out: 0,
        curve: "equal_power",
      },
      changed: true,
    });
    let c = await clipOf(t, track, clip);
    expect(c.fade_in).toBe(48);
    expect(c.fade_out).toBe(0);
    expect(c.fade_curve).toBe("equal_power");

    // An omitted field keeps its current value — fade_in stays 48.
    const r2 = await cmd(t, "set_clip_fades", { clip, fade_out: 96 });
    expect(r2).toEqual({
      ok: true,
      value: {
        clip_id: clip,
        fade_in: 48,
        fade_out: 96,
        curve: "equal_power",
      },
      changed: true,
    });

    // Same values → changed:false, no undo step.
    const noop = await cmd(t, "set_clip_fades", {
      clip,
      fade_in: 48,
      fade_out: 96,
      curve: "equal_power",
    });
    expect(noop.ok).toBe(true);
    if (noop.ok) expect(noop.changed).toBe(false);

    // One undo step reverts the fade_out write only.
    await cmd(t, "undo", {});
    c = await clipOf(t, track, clip);
    expect(c.fade_out).toBe(0);
    expect(c.fade_in).toBe(48);
    await cmd(t, "set_clip_fades", { clip, fade_out: 96 });

    // fade_in + fade_out must not exceed the clip's len (3840): the
    // merged 3840 + 96 = 3936 errors and names the maximum.
    const over = await cmd(t, "set_clip_fades", { clip, fade_in: 3840 });
    expect(over.ok).toBe(false);
    if (!over.ok) {
      expect(over.error.message).toContain("3840");
      expect(over.error.message).toContain("3936");
    }

    // An unknown curve id lists the three valid ones.
    const badCurve = await cmd(t, "set_clip_fades", { clip, curve: "sine" });
    expect(badCurve.ok).toBe(false);
    if (!badCurve.ok) {
      expect(badCurve.error.message).toContain("sine");
      for (const id of ["linear", "equal_power", "exponential"]) {
        expect(badCurve.error.message).toContain(id);
      }
    }

    // An unknown id lists the valid audio clip ids; a pattern clip
    // errors saying the command applies to audio clips only.
    const nope = await cmd(t, "set_clip_fades", { clip: "id999", fade_in: 1 });
    expect(nope.ok).toBe(false);
    if (!nope.ok) {
      expect(nope.error.message).toContain("id999");
      expect(nope.error.message).toContain(clip);
    }
    const wrong = await cmd(t, "set_clip_fades", {
      clip: pclip,
      fade_in: 48,
    });
    expect(wrong.ok).toBe(false);
    if (!wrong.ok) {
      expect(wrong.error.message).toContain("pattern clip");
      expect(wrong.error.message).toContain("audio clips only");
    }
  });
});

describe("FakeTransport normalize + strip silence", () => {
  /** An audio track with one 1-bar audio clip; returns {track, clip}. */
  const seedAudioClip = async (t: FakeTransport) => {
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
    return { track, clip: (made.value as { clip_id: string }).clip_id };
  };

  /** One instrument track with one pattern clip — the wrong-kind id. */
  const seedPatternClip = async (t: FakeTransport) => {
    const tr = await cmd(t, "add_track", { kind: "instrument" });
    if (!tr.ok) throw new Error(tr.error.message);
    const track = (tr.value as { track_id: string }).track_id;
    const pat = await cmd(t, "create_pattern", { track });
    if (!pat.ok) throw new Error(pat.error.message);
    const { slot_id } = pat.value as { slot_id: string };
    const made = await cmd(t, "add_pattern_clip", {
      track,
      slot: slot_id,
      start: 0,
    });
    if (!made.ok) throw new Error(made.error.message);
    return (made.value as { clip_id: string }).clip_id;
  };

  const clipOf = async (t: FakeTransport, track: string, clip: string) => {
    const ctx = (await t.query({ query: "get_track", args: { track } })) as {
      track: { clips: Record<string, unknown>[] };
    };
    return ctx.track.clips.find((c) => c.id === clip)!;
  };

  it("normalize_clips sets gain_db to the target, validates range and ids, and undoes in one step", async () => {
    const t = new FakeTransport();
    const { track, clip } = await seedAudioClip(t);

    const r = await cmd(t, "normalize_clips", {
      ids: [clip],
      target_db: -3,
    });
    expect(r).toEqual({
      ok: true,
      value: { normalized: [{ clip, gain_db: -3 }] },
      changed: true,
    });
    expect((await clipOf(t, track, clip)).gain_db).toBe(-3);

    // The commit lands one "Normalize 1 clip(s)" moment, like core.
    const hist = await cmd(t, "list_history", {});
    expect(hist.ok).toBe(true);
    if (hist.ok) {
      const messages = (
        hist.value as { entries: { message: string }[] }
      ).entries.map((e) => e.message);
      expect(messages).toContain("Normalize 1 clip(s)");
    }

    // The default target is −1 dBFS.
    const d = await cmd(t, "normalize_clips", { ids: [clip] });
    expect(d).toEqual({
      ok: true,
      value: { normalized: [{ clip, gain_db: -1 }] },
      changed: true,
    });

    // Already at the target → changed:false, no undo step.
    const noop = await cmd(t, "normalize_clips", { ids: [clip] });
    expect(noop).toEqual({
      ok: true,
      value: { normalized: [{ clip, gain_db: -1 }] },
      changed: false,
    });

    // One undo step restores the previous gain.
    const u = await cmd(t, "undo", {});
    expect(u.ok).toBe(true);
    expect((await clipOf(t, track, clip)).gain_db).toBe(-3);

    // Out-of-range targets name the −60..0 dBFS bound.
    for (const target_db of [-61, 1]) {
      const bad = await cmd(t, "normalize_clips", {
        ids: [clip],
        target_db,
      });
      expect(bad.ok).toBe(false);
      if (!bad.ok) {
        expect(bad.error.code).toBe("invalid_args");
        expect(bad.error.message).toContain("-60");
        expect(bad.error.message).toContain("dBFS");
      }
    }

    const pclip = await seedPatternClip(t);

    // An empty ids array is refused; an unknown id lists the valid
    // audio clip ids; a pattern clip is rejected; repeated ids
    // resolve once.
    const empty = await cmd(t, "normalize_clips", { ids: [] });
    expect(empty.ok).toBe(false);
    if (!empty.ok) {
      expect(empty.error.message).toContain("at least one clip id");
    }
    const nope = await cmd(t, "normalize_clips", { ids: ["id999"] });
    expect(nope.ok).toBe(false);
    if (!nope.ok) {
      expect(nope.error.message).toContain("id999");
      expect(nope.error.message).toContain(clip);
    }
    const wrong = await cmd(t, "normalize_clips", { ids: [pclip] });
    expect(wrong.ok).toBe(false);
    if (!wrong.ok) {
      expect(wrong.error.message).toContain("pattern clip");
      expect(wrong.error.message).toContain("audio clips only");
    }
    const dup = await cmd(t, "normalize_clips", {
      ids: [clip, clip],
      target_db: -6,
    });
    expect(dup.ok).toBe(true);
    if (dup.ok) {
      expect((dup.value as { normalized: unknown[] }).normalized).toHaveLength(
        1,
      );
    }
  });

  it("strip_silence validates the four ranges and ids, and reports nothing silent with no undo step", async () => {
    const t = new FakeTransport();
    const { track, clip } = await seedAudioClip(t);

    // shortcut: the fake has no samples, so no clip registers a
    // silent span — stripped comes back empty and nothing changes.
    const r = await cmd(t, "strip_silence", { ids: [clip] });
    expect(r).toEqual({ ok: true, value: { stripped: [] }, changed: false });

    // Each of the four fields names its range; range checks run
    // before id resolution, like core.
    const cases: [Record<string, unknown>, string[]][] = [
      [{ threshold_db: -121 }, ["-120", "0"]],
      [{ threshold_db: 0.5 }, ["-120", "0"]],
      [{ min_silence_ms: 0 }, ["1", "600000"]],
      [{ min_silence_ms: 600001 }, ["1", "600000"]],
      [{ pad_ms: -1 }, ["0", "10000"]],
      [{ pad_ms: 10001 }, ["0", "10000"]],
      [{ fade_ms: 4 }, ["5", "5000"]],
      [{ fade_ms: 5001 }, ["5", "5000"]],
    ];
    for (const [args, bounds] of cases) {
      const bad = await cmd(t, "strip_silence", { ids: [clip], ...args });
      expect(bad.ok).toBe(false);
      if (!bad.ok) {
        expect(bad.error.code).toBe("invalid_args");
        for (const b of bounds) {
          expect(bad.error.message).toContain(b);
        }
      }
    }
    const order = await cmd(t, "strip_silence", {
      ids: ["id999"],
      fade_ms: 1,
    });
    expect(order.ok).toBe(false);
    if (!order.ok) expect(order.error.message).toContain("fade_ms");

    const pclip = await seedPatternClip(t);

    // An empty ids array is refused; an unknown id lists the valid
    // audio clip ids; a pattern clip is rejected.
    const empty = await cmd(t, "strip_silence", { ids: [] });
    expect(empty.ok).toBe(false);
    if (!empty.ok) {
      expect(empty.error.message).toContain("at least one clip id");
    }
    const nope = await cmd(t, "strip_silence", { ids: ["id999"] });
    expect(nope.ok).toBe(false);
    if (!nope.ok) {
      expect(nope.error.message).toContain("id999");
      expect(nope.error.message).toContain(clip);
    }
    const wrong = await cmd(t, "strip_silence", { ids: [pclip] });
    expect(wrong.ok).toBe(false);
    if (!wrong.ok) {
      expect(wrong.error.message).toContain("pattern clip");
      expect(wrong.error.message).toContain("audio clips only");
    }

    // No undo step: undo pops the add_pattern_clip commit (the last
    // write), not a strip write — the audio clip is untouched.
    const u = await cmd(t, "undo", {});
    expect(u).toEqual({ ok: true, value: { undone: true }, changed: true });
    expect((await clipOf(t, track, clip)).id).toBe(clip);
    const hist = await cmd(t, "list_history", {});
    if (hist.ok) {
      const messages = (
        hist.value as { entries: { message: string }[] }
      ).entries.map((e) => e.message);
      expect(messages).not.toContain("Strip silence");
    }
  });
});

describe("FakeTransport stacks", () => {
  /** A track with one pattern clip: returns ids + the slot it plays. */
  const seed = async (t: FakeTransport) => {
    const tr = await cmd(t, "add_track", { kind: "instrument" });
    if (!tr.ok) throw new Error(tr.error.message);
    const track = (tr.value as { track_id: string }).track_id;
    const pat = await cmd(t, "create_pattern", { track });
    if (!pat.ok) throw new Error(pat.error.message);
    const { pattern_id, slot_id } = pat.value as {
      pattern_id: string;
      slot_id: string;
    };
    const clip = await cmd(t, "add_pattern_clip", {
      track,
      slot: slot_id,
      start: 0,
    });
    if (!clip.ok) throw new Error(clip.error.message);
    const clip_id = (clip.value as { clip_id: string }).clip_id;
    return { track, pattern_id, slot_id, clip_id };
  };

  const slotOf = async (t: FakeTransport, slot: string) => {
    const ctx = (await t.query({ query: "get_context", args: {} })) as {
      project: {
        slots: Record<
          string,
          { variants: string[]; active: number; keeper: number | null }
        >;
        patterns: Record<string, { id: string; notes: { id: string }[] }>;
      };
    };
    return { slot: ctx.project.slots[slot], patterns: ctx.project.patterns };
  };

  it("add_alternative copy_active appends a copy and activates it", async () => {
    const t = new FakeTransport();
    const { pattern_id, slot_id } = await seed(t);
    await cmd(t, "add_notes", {
      pattern: pattern_id,
      notes: [{ key: 36, start: 0, len: 240 }],
    });

    const r = await cmd(t, "add_alternative", {
      slot: slot_id,
      from: "copy_active",
    });
    expect(r.ok).toBe(true);
    if (!r.ok) return;
    const v = r.value as { pattern_id: string; index: number };
    expect(v.index).toBe(1);
    expect(v.pattern_id).not.toBe(pattern_id);

    const { slot, patterns } = await slotOf(t, slot_id);
    expect(slot.variants).toEqual([pattern_id, v.pattern_id]);
    expect(slot.active).toBe(1);
    // Always a copy: the note survives with a fresh id, never shared.
    expect(patterns[v.pattern_id].notes).toHaveLength(1);
    expect(patterns[v.pattern_id].notes[0].id).not.toBe(
      patterns[pattern_id].notes[0].id,
    );

    // One undo step reverts the pattern + slot update together.
    await cmd(t, "undo", {});
    const back = await slotOf(t, slot_id);
    expect(back.slot.variants).toEqual([pattern_id]);
    expect(back.patterns[v.pattern_id]).toBeUndefined();
  });

  it("set_active_alternative resolves a clip to its slot, validates index and quantize", async () => {
    const t = new FakeTransport();
    const { slot_id, clip_id } = await seed(t);
    await cmd(t, "add_alternative", { slot: slot_id, from: "empty" });
    // add_alternative made the new variant active; flip back by clip.
    const r = await cmd(t, "set_active_alternative", {
      clip: clip_id,
      index: 0,
    });
    expect(r).toEqual({
      ok: true,
      value: { slot_id, index: 0, quantize: "bar" },
      changed: true,
    });
    // Re-activating the same index is a no-op (no undo step).
    const again = await cmd(t, "set_active_alternative", {
      slot: slot_id,
      index: 0,
    });
    expect(again).toEqual({
      ok: true,
      value: { slot_id, index: 0, quantize: "bar" },
      changed: false,
    });

    const badIndex = await cmd(t, "set_active_alternative", {
      slot: slot_id,
      index: 5,
    });
    expect(badIndex.ok).toBe(false);
    if (!badIndex.ok) {
      expect(badIndex.error.message).toContain("between 0 and 1");
      expect(badIndex.error.message).toContain("get_slot");
    }
    const badQ = await cmd(t, "set_active_alternative", {
      slot: slot_id,
      index: 0,
      quantize: "whenever",
    });
    expect(badQ.ok).toBe(false);
    if (!badQ.ok) {
      expect(badQ.error.message).toContain("unknown quantize");
    }
    // Both slot and clip is rejected like the core.
    const both = await cmd(t, "set_active_alternative", {
      slot: slot_id,
      clip: clip_id,
      index: 0,
    });
    expect(both.ok).toBe(false);
    if (!both.ok) {
      expect(both.error.message).toContain("exactly one of slot or clip");
    }
  });

  it("an audio clip resolves to the takes error", async () => {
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
    const clip = await cmd(t, "add_audio_clip", {
      track,
      audio,
      start: 0,
    });
    if (!clip.ok) throw new Error(clip.error.message);
    const clip_id = (clip.value as { clip_id: string }).clip_id;

    const r = await cmd(t, "set_active_alternative", {
      clip: clip_id,
      index: 0,
    });
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(r.error.message).toContain("takes");
    }
    await expect(
      t.query({ query: "get_slot", args: { clip: clip_id } }),
    ).rejects.toThrow(/takes/);
  });

  it("clean_stack without keeper is an error naming set_keeper", async () => {
    const t = new FakeTransport();
    const { slot_id } = await seed(t);
    await cmd(t, "add_alternative", { slot: slot_id, from: "empty" });
    await cmd(t, "add_alternative", { slot: slot_id, from: "empty" });

    const bad = await cmd(t, "clean_stack", { slot: slot_id });
    expect(bad.ok).toBe(false);
    if (!bad.ok) {
      expect(bad.error.code).toBe("invalid_args");
      expect(bad.error.message).toContain("set_keeper");
      expect(bad.error.message).toContain("0–2");
    }

    // Mark keeper #2, then clean: variants collapse to it, the
    // dropped patterns leave the project, and it is one undo step.
    const keep = await cmd(t, "set_keeper", { slot: slot_id, index: 1 });
    expect(keep).toEqual({
      ok: true,
      value: { slot_id, keeper: 1 },
      changed: true,
    });
    const before = await slotOf(t, slot_id);
    const keptPid = before.slot.variants[1];
    const removedPids = before.slot.variants.filter((_, i) => i !== 1);

    const clean = await cmd(t, "clean_stack", { slot: slot_id });
    expect(clean).toEqual({
      ok: true,
      value: { removed_pattern_ids: removedPids },
      changed: true,
    });
    const after = await slotOf(t, slot_id);
    expect(after.slot.variants).toEqual([keptPid]);
    expect(after.slot.active).toBe(0);
    expect(after.slot.keeper).toBe(0);
    for (const pid of removedPids) {
      expect(after.patterns[pid]).toBeUndefined();
    }

    await cmd(t, "undo", {});
    const back = await slotOf(t, slot_id);
    expect(back.slot.variants).toHaveLength(3);
    expect(back.patterns[removedPids[0]]).toBeDefined();
  });

  it("set_keeper marks and clears the keeper", async () => {
    const t = new FakeTransport();
    const { slot_id } = await seed(t);
    await cmd(t, "add_alternative", { slot: slot_id, from: "empty" });

    const r = await cmd(t, "set_keeper", { slot: slot_id, index: 0 });
    expect(r).toEqual({
      ok: true,
      value: { slot_id, keeper: 0 },
      changed: true,
    });
    const cleared = await cmd(t, "set_keeper", { slot: slot_id, index: null });
    expect(cleared).toEqual({
      ok: true,
      value: { slot_id, keeper: null },
      changed: true,
    });
    const missing = await cmd(t, "set_keeper", { slot: slot_id });
    expect(missing.ok).toBe(false);
    const outOfRange = await cmd(t, "set_keeper", { slot: slot_id, index: 9 });
    expect(outOfRange.ok).toBe(false);
    if (!outOfRange.ok) {
      expect(outOfRange.error.message).toContain("between 0 and 1");
    }
  });

  it("remove_alternative refuses the last alternative", async () => {
    const t = new FakeTransport();
    const { slot_id, pattern_id } = await seed(t);
    const r = await cmd(t, "remove_alternative", { slot: slot_id, index: 0 });
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(r.error.message).toContain("at least one alternative");
      expect(r.error.message).toContain("delete_clips");
    }
    const { slot } = await slotOf(t, slot_id);
    expect(slot.variants).toEqual([pattern_id]);
  });

  it("remove_alternative fixes active and keeper like core", async () => {
    const t = new FakeTransport();
    const { slot_id } = await seed(t);
    await cmd(t, "add_alternative", { slot: slot_id, from: "empty" }); // index 1
    await cmd(t, "add_alternative", { slot: slot_id, from: "empty" }); // index 2, active
    await cmd(t, "set_keeper", { slot: slot_id, index: 2 });

    // Remove a variant before active: active and keeper shift down.
    const r1 = await cmd(t, "remove_alternative", {
      slot: slot_id,
      index: 0,
    });
    expect(r1.ok).toBe(true);
    if (!r1.ok) return;
    const v1 = r1.value as {
      active: number;
      keeper: number | null;
      removed_pattern_id: string;
    };
    expect(v1.active).toBe(1);
    expect(v1.keeper).toBe(1);
    const { slot: s1, patterns: p1 } = await slotOf(t, slot_id);
    expect(s1.variants).toHaveLength(2);
    expect(p1[v1.removed_pattern_id]).toBeUndefined();

    // Remove the keeper: it clears.
    const r2 = await cmd(t, "remove_alternative", {
      slot: slot_id,
      index: 1,
    });
    expect(r2.ok).toBe(true);
    if (!r2.ok) return;
    const v2 = r2.value as { active: number; keeper: number | null };
    expect(v2.keeper).toBeNull();
    // The active variant was the one removed — clamped to the
    // shrunken stack's last index.
    expect(v2.active).toBe(0);
  });

  it("get_slot lists variants and clips", async () => {
    const t = new FakeTransport();
    const { track, slot_id, pattern_id, clip_id } = await seed(t);
    await cmd(t, "add_notes", {
      pattern: pattern_id,
      notes: [
        { key: 36, start: 0, len: 240 },
        { key: 38, start: 480, len: 240 },
      ],
    });
    const alt = await cmd(t, "add_alternative", {
      slot: slot_id,
      from: "copy_active",
    });
    if (!alt.ok) throw new Error(alt.error.message);
    const altPid = (alt.value as { pattern_id: string }).pattern_id;
    // A linked clip shares the slot — both ids land in `clips`.
    const second = await cmd(t, "add_pattern_clip", {
      track,
      slot: slot_id,
      start: 3840,
    });
    if (!second.ok) throw new Error(second.error.message);
    const clip2 = (second.value as { clip_id: string }).clip_id;

    const reply = (await t.query({
      query: "get_slot",
      args: { slot: slot_id },
    })) as {
      slot_id: string;
      track: string;
      active: number;
      keeper: number | null;
      clips: string[];
      variants: {
        index: number;
        pattern_id: string;
        name: string;
        note_count: number;
        length: number;
        origin: { type: string };
      }[];
    };
    expect(reply.slot_id).toBe(slot_id);
    expect(reply.active).toBe(1);
    expect(reply.keeper).toBeNull();
    expect(reply.clips).toEqual([clip_id, clip2]);
    expect(reply.variants).toEqual([
      {
        index: 0,
        pattern_id,
        name: "Pattern 1",
        note_count: 2,
        length: 3840,
        origin: { type: "manual" },
      },
      {
        index: 1,
        pattern_id: altPid,
        name: "Pattern 1",
        note_count: 2,
        length: 3840,
        origin: { type: "manual" },
      },
    ]);

    // The clip form resolves to the same slot.
    const viaClip = (await t.query({
      query: "get_slot",
      args: { clip: clip_id },
    })) as { slot_id: string };
    expect(viaClip.slot_id).toBe(slot_id);
    // Neither is an error.
    await expect(t.query({ query: "get_slot", args: {} })).rejects.toThrow(
      /exactly one of slot or clip/,
    );
    await expect(
      t.query({ query: "get_slot", args: { slot: "nope" } }),
    ).rejects.toThrow(/unknown slot/);
  });
});

describe("FakeTransport set_pattern_length", () => {
  /** Track + one pattern clip at the pattern's default 1-bar length. */
  const seed = async (t: FakeTransport) => {
    const tr = await cmd(t, "add_track", { kind: "instrument" });
    if (!tr.ok) throw new Error(tr.error.message);
    const track = (tr.value as { track_id: string }).track_id;
    const pat = await cmd(t, "create_pattern", { track });
    if (!pat.ok) throw new Error(pat.error.message);
    const { pattern_id, slot_id } = pat.value as {
      pattern_id: string;
      slot_id: string;
    };
    const made = await cmd(t, "add_pattern_clip", {
      track,
      slot: slot_id,
      start: 0,
    });
    if (!made.ok) throw new Error(made.error.message);
    return {
      track,
      pattern_id,
      slot_id,
      clip_id: (made.value as { clip_id: string }).clip_id,
    };
  };

  const clipLen = async (t: FakeTransport, track: string, clip: string) => {
    const ctx = (await t.query({ query: "get_track", args: { track } })) as {
      track: { clips: { id: string; len: number }[] };
    };
    return ctx.track.clips.find((c) => c.id === clip)!.len;
  };

  const patternLen = async (t: FakeTransport, pattern: string) => {
    const ctx = (await t.query({
      query: "get_pattern",
      args: { pattern },
    })) as { pattern: { length_ticks: number } };
    return ctx.pattern.length_ticks;
  };

  it("set_pattern_length reports shorter clips and resizes with resize_clips", async () => {
    const t = new FakeTransport();
    const { track, pattern_id, slot_id, clip_id } = await seed(t);

    // resize_clips must be a boolean when passed.
    const badFlag = await cmd(t, "set_pattern_length", {
      pattern: pattern_id,
      length_ticks: 7680,
      resize_clips: "yes",
    });
    expect(badFlag.ok).toBe(false);
    if (!badFlag.ok) expect(badFlag.error.code).toBe("invalid_args");

    // Growing without the flag leaves the linked clip at the old
    // length and reports it, with a hint that says how to fix it.
    const grew = await cmd(t, "set_pattern_length", {
      pattern: pattern_id,
      length_ticks: 7680,
    });
    expect(grew.ok).toBe(true);
    if (!grew.ok) return;
    const gv = grew.value as {
      length_ticks: number;
      resized_clips: string[];
      shorter_clips: string[];
      hint?: string;
    };
    expect(gv.length_ticks).toBe(7680);
    expect(gv.resized_clips).toEqual([]);
    expect(gv.shorter_clips).toEqual([clip_id]);
    expect(gv.hint).toContain(clip_id);
    expect(gv.hint).toContain("7680");
    expect(gv.hint).toContain("resize_clips:true");
    expect(await clipLen(t, track, clip_id)).toBe(3840);

    await cmd(t, "undo", {});
    expect(await patternLen(t, pattern_id)).toBe(3840);

    // A second clip trimmed below the old length is linked but its
    // len is not the old length — resize_clips leaves it, and it is
    // still reported shorter.
    const made = await cmd(t, "add_pattern_clip", {
      track,
      slot: slot_id,
      start: 3840,
    });
    if (!made.ok) throw new Error(made.error.message);
    const clip2 = (made.value as { clip_id: string }).clip_id;
    const trimmed = await cmd(t, "trim_clip", { clip: clip2, len: 1920 });
    if (!trimmed.ok) throw new Error(trimmed.error.message);

    const resized = await cmd(t, "set_pattern_length", {
      pattern: pattern_id,
      length_ticks: 7680,
      resize_clips: true,
    });
    expect(resized.ok).toBe(true);
    if (!resized.ok) return;
    const rv = resized.value as {
      resized_clips: string[];
      shorter_clips: string[];
      hint?: string;
    };
    expect(rv.resized_clips).toEqual([clip_id]);
    expect(rv.shorter_clips).toEqual([clip2]);
    expect(rv.hint).toContain(clip2);
    expect(await clipLen(t, track, clip_id)).toBe(7680);
    expect(await clipLen(t, track, clip2)).toBe(1920);

    // The pattern change and the clip resize are one undo step.
    await cmd(t, "undo", {});
    expect(await patternLen(t, pattern_id)).toBe(3840);
    expect(await clipLen(t, track, clip_id)).toBe(3840);
    expect(await clipLen(t, track, clip2)).toBe(1920);
  });
});

describe("FakeTransport pads", () => {
  const kitTrack = async (t: FakeTransport) => {
    const r = await t.dispatch({
      cmd: "add_track",
      args: { kind: "instrument" },
    });
    if (!r.ok) throw new Error(`seed add_track failed: ${r.error.message}`);
    return (r.value as { track_id: string }).track_id;
  };

  const kitPadsOf = async (t: FakeTransport, track: string) => {
    const reply = (await t.query({
      query: "get_track",
      args: { track },
    })) as {
      track: {
        kind: {
          instrument: {
            mode: {
              pads: {
                id: string;
                key: number;
                sample: string;
                choke: number;
                mode: string;
              }[];
            };
          };
        };
      };
    };
    return reply.track.kind.instrument.mode.pads;
  };

  it("add_pad adds a pad with defaults and one undo step", async () => {
    const t = new FakeTransport();
    const track = await kitTrack(t);

    const r = await t.dispatch({
      cmd: "add_pad",
      args: { track, key: 50, sample: "kit:rim" },
    });
    expect(r).toEqual({
      ok: true,
      value: { pad_id: expect.any(String) },
      changed: true,
    });

    const pad = (await kitPadsOf(t, track)).find((p) => p.key === 50);
    expect(pad).toMatchObject({
      sample: "kit:rim",
      choke: 0,
      mode: "one_shot",
    });

    // Optional fields land on the new pad.
    const r2 = await t.dispatch({
      cmd: "add_pad",
      args: { track, key: 51, sample: "kit:clap", choke: 2, mode: "gated" },
    });
    expect(r2.ok).toBe(true);
    expect((await kitPadsOf(t, track)).find((p) => p.key === 51)).toMatchObject(
      { choke: 2, mode: "gated" },
    );

    // A used key is rejected and names the owner plus the used keys.
    const dup = await t.dispatch({
      cmd: "add_pad",
      args: { track, key: 50, sample: "kit:rim" },
    });
    expect(dup.ok).toBe(false);
    if (!dup.ok) {
      expect(dup.error.code).toBe("invalid_args");
      expect(dup.error.message).toContain("key 50 is already used by pad");
      expect(dup.error.message).toContain("Used keys");
      expect(dup.error.message).toContain("update_pad");
    }

    // Missing required fields name them and show an example.
    const noKey = await t.dispatch({
      cmd: "add_pad",
      args: { track, sample: "kit:rim" },
    });
    expect(noKey.ok).toBe(false);
    if (!noKey.ok) {
      expect(noKey.error.message).toContain('add_pad requires "key"');
    }

    // Each add was one commit → two undos remove both new pads.
    await t.dispatch({ cmd: "undo", args: {} });
    await t.dispatch({ cmd: "undo", args: {} });
    const after = await kitPadsOf(t, track);
    expect(after.some((p) => p.key === 50)).toBe(false);
    expect(after.some((p) => p.key === 51)).toBe(false);
  });

  it("remove_pad removes a pad in one undo step; unknown ids list the kit's pads", async () => {
    const t = new FakeTransport();
    const track = await kitTrack(t);
    const pads = await kitPadsOf(t, track);
    const kick = pads.find((p) => p.key === 36);
    expect(kick).toBeTruthy();

    const bad = await t.dispatch({
      cmd: "remove_pad",
      args: { track, pad: "nope" },
    });
    expect(bad.ok).toBe(false);
    if (!bad.ok) {
      expect(bad.error.code).toBe("invalid_args");
      expect(bad.error.message).toContain('unknown pad "nope"');
      expect(bad.error.message).toContain(kick!.id);
    }

    const r = await t.dispatch({
      cmd: "remove_pad",
      args: { track, pad: kick!.id },
    });
    expect(r).toEqual({ ok: true, value: { removed: true }, changed: true });
    expect((await kitPadsOf(t, track)).some((p) => p.id === kick!.id)).toBe(
      false,
    );

    await t.dispatch({ cmd: "undo", args: {} });
    expect((await kitPadsOf(t, track)).some((p) => p.id === kick!.id)).toBe(
      true,
    );
  });

  it("pad commands on an unknown track list the kit tracks", async () => {
    const t = new FakeTransport();
    const track = await kitTrack(t);
    for (const cmd of ["add_pad", "remove_pad"] as const) {
      const r = await t.dispatch({
        cmd,
        args:
          cmd === "add_pad"
            ? { track: "nope", key: 50, sample: "kit:rim" }
            : { track: "nope", pad: "p1" },
      });
      expect(r.ok).toBe(false);
      if (!r.ok) {
        expect(r.error.message).toContain("unknown kit-sampler track");
        expect(r.error.message).toContain(track);
      }
    }
  });
});

describe("FakeTransport slicer", () => {
  const instrumentTrack = async (t: FakeTransport) => {
    const r = await cmd(t, "add_track", { kind: "instrument" });
    if (!r.ok) throw new Error(`seed add_track failed: ${r.error.message}`);
    return (r.value as { track_id: string }).track_id;
  };

  const instrumentOf = async (t: FakeTransport, track: string) => {
    const reply = (await t.query({
      query: "get_track",
      args: { track },
    })) as { track: { kind: { instrument: Record<string, unknown> } } };
    return reply.track.kind.instrument;
  };

  it("set_instrument slicer needs a known audio id", async () => {
    const t = new FakeTransport();
    const track = await instrumentTrack(t);

    // No audio arg → the error names it and lists imported audio ids.
    const noAudio = await cmd(t, "set_instrument", {
      track,
      preset: "slicer",
    });
    expect(noAudio.ok).toBe(false);
    if (!noAudio.ok) {
      expect(noAudio.error.code).toBe("invalid_args");
      expect(noAudio.error.message).toContain(
        'preset "slicer" needs an "audio" arg',
      );
      expect(noAudio.error.message).toContain("import_audio");
    }

    // An unknown audio id → the error lists the imported ids.
    const audio = t.seedAudio({
      name: "break.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 176400,
    });
    const unknown = await cmd(t, "set_instrument", {
      track,
      preset: "slicer",
      audio: "nope",
    });
    expect(unknown.ok).toBe(false);
    if (!unknown.ok) {
      expect(unknown.error.message).toContain('unknown audio "nope"');
      expect(unknown.error.message).toContain(audio);
    }

    // `audio` on another preset is an error.
    const wrongPreset = await cmd(t, "set_instrument", {
      track,
      preset: "808",
      audio,
    });
    expect(wrongPreset.ok).toBe(false);
    if (!wrongPreset.ok) {
      expect(wrongPreset.error.message).toContain(
        '"audio" only applies to preset "slicer"',
      );
    }

    // Happy path: a slicer with one marker at 0, root key 36.
    const r = await cmd(t, "set_instrument", {
      track,
      preset: "slicer",
      audio,
    });
    expect(r.ok).toBe(true);
    const instrument = await instrumentOf(t, track);
    expect(instrument).toMatchObject({
      type: "slicer",
      audio,
      markers_sec: [0],
      root_key: 36,
    });

    // add_track cannot take the slicer preset — the audio id is missing.
    const direct = await cmd(t, "add_track", {
      kind: "instrument",
      instrument_preset: "slicer",
    });
    expect(direct.ok).toBe(false);
    if (!direct.ok) {
      expect(direct.error.message).toContain("add_track cannot take one");
      expect(direct.error.message).toContain("set_instrument");
    }
  });

  it("set_slice_markers validates and is one undo step", async () => {
    const t = new FakeTransport();
    // 4 s of audio → markers below 4.0 are in range.
    const audio = t.seedAudio({
      name: "break.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 176400,
    });
    const track = await instrumentTrack(t);

    // A kit track is not a slicer — the error says how to make one.
    const notSlicer = await cmd(t, "set_slice_markers", {
      track,
      markers_sec: [0, 0.5],
    });
    expect(notSlicer.ok).toBe(false);
    if (!notSlicer.ok) {
      expect(notSlicer.error.code).toBe("invalid_args");
      expect(notSlicer.error.message).toContain("not a slicer");
      expect(notSlicer.error.message).toContain("set_instrument");
    }
    const seeded = await cmd(t, "set_instrument", {
      track,
      preset: "slicer",
      audio,
    });
    expect(seeded.ok).toBe(true);

    // An unknown track lists the valid track ids.
    const badTrack = await cmd(t, "set_slice_markers", {
      track: "nope",
      markers_sec: [0],
    });
    expect(badTrack.ok).toBe(false);
    if (!badTrack.ok) {
      expect(badTrack.error.message).toContain('unknown track "nope"');
      expect(badTrack.error.message).toContain(track);
    }

    // Empty list — a slicer keeps at least one slice start.
    const empty = await cmd(t, "set_slice_markers", {
      track,
      markers_sec: [],
    });
    expect(empty.ok).toBe(false);
    if (!empty.ok) {
      expect(empty.error.message).toContain("at least one slice start");
    }

    // A marker at/past the audio duration (4.0 s) names the index + bound.
    const tooBig = await cmd(t, "set_slice_markers", {
      track,
      markers_sec: [0, 4.0],
    });
    expect(tooBig.ok).toBe(false);
    if (!tooBig.ok) {
      expect(tooBig.error.message).toContain("markers_sec[1]");
      expect(tooBig.error.message).toContain("4.000s");
    }

    // Non-finite and negative markers are rejected per index.
    const bad = await cmd(t, "set_slice_markers", {
      track,
      markers_sec: [0, -0.5],
    });
    expect(bad.ok).toBe(false);
    if (!bad.ok) expect(bad.error.message).toContain("markers_sec[1]");

    // Not strictly increasing — the caller sorts/dedupes, not the command.
    const unsorted = await cmd(t, "set_slice_markers", {
      track,
      markers_sec: [0.5, 0.5],
    });
    expect(unsorted.ok).toBe(false);
    if (!unsorted.ok) {
      expect(unsorted.error.message).toContain("strictly increasing");
    }

    // Same markers as current → changed:false, no undo step.
    const same = await cmd(t, "set_slice_markers", {
      track,
      markers_sec: [0],
    });
    expect(same).toEqual({
      ok: true,
      value: { track_id: track, markers_sec: [0], slices: 1 },
      changed: false,
    });

    const r = await cmd(t, "set_slice_markers", {
      track,
      markers_sec: [0, 0.5, 1.5],
    });
    expect(r).toEqual({
      ok: true,
      value: { track_id: track, markers_sec: [0, 0.5, 1.5], slices: 3 },
      changed: true,
    });
    expect((await instrumentOf(t, track)).markers_sec).toEqual([0, 0.5, 1.5]);

    // One undo step restores [0]; the track stays a slicer.
    const u = await cmd(t, "undo", {});
    expect(u).toEqual({ ok: true, value: { undone: true }, changed: true });
    const instrument = await instrumentOf(t, track);
    expect(instrument.type).toBe("slicer");
    expect(instrument.markers_sec).toEqual([0]);
  });

  it("auto_slice grid matches i*dur/count and is one undo step", async () => {
    const t = new FakeTransport();
    const audio = t.seedAudio({
      name: "break.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 176400,
    });
    const track = await instrumentTrack(t);
    const seeded = await cmd(t, "set_instrument", {
      track,
      preset: "slicer",
      audio,
    });
    expect(seeded.ok).toBe(true);

    // Grid needs count; count takes no sensitivity.
    const noCount = await cmd(t, "auto_slice", { track, method: "grid" });
    expect(noCount.ok).toBe(false);
    if (!noCount.ok) {
      expect(noCount.error.message).toContain('method "grid" needs "count"');
    }
    const badCount = await cmd(t, "auto_slice", {
      track,
      method: "grid",
      count: 0,
    });
    expect(badCount.ok).toBe(false);
    if (!badCount.ok) {
      expect(badCount.error.message).toContain("count must be between 1 and");
    }
    const wrongArg = await cmd(t, "auto_slice", {
      track,
      method: "grid",
      count: 4,
      sensitivity: 0.5,
    });
    expect(wrongArg.ok).toBe(false);
    if (!wrongArg.ok) {
      expect(wrongArg.error.message).toContain(
        'method "grid" takes no "sensitivity"',
      );
    }

    // 4 s / 4 slices → markers at 0, 1, 2, 3.
    const r = await cmd(t, "auto_slice", {
      track,
      method: "grid",
      count: 4,
    });
    expect(r).toEqual({
      ok: true,
      value: {
        track_id: track,
        markers_sec: [0, 1, 2, 3],
        slices: 4,
        method: "grid",
      },
      changed: true,
    });
    expect((await instrumentOf(t, track)).markers_sec).toEqual([0, 1, 2, 3]);

    // One undo step restores [0]; the track stays a slicer.
    const u = await cmd(t, "undo", {});
    expect(u).toEqual({ ok: true, value: { undone: true }, changed: true });
    const instrument = await instrumentOf(t, track);
    expect(instrument.type).toBe("slicer");
    expect(instrument.markers_sec).toEqual([0]);
  });

  it("auto_slice transients writes the canned onsets and reports method", async () => {
    const t = new FakeTransport();
    const audio = t.seedAudio({
      name: "break.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 176400,
    });
    const track = await instrumentTrack(t);
    await cmd(t, "set_instrument", { track, preset: "slicer", audio });

    // Transients takes no count.
    const wrongArg = await cmd(t, "auto_slice", {
      track,
      method: "transients",
      count: 4,
    });
    expect(wrongArg.ok).toBe(false);
    if (!wrongArg.ok) {
      expect(wrongArg.error.message).toContain(
        'method "transients" takes no "count"',
      );
    }

    // The fake's canned onsets: sensitivity 1 keeps all 16 candidates
    // at (2k+1)/32 of the 4 s file → 0.125, 0.375, …, 3.875.
    const r = await cmd(t, "auto_slice", {
      track,
      method: "transients",
      sensitivity: 1,
    });
    const expected = Array.from(
      { length: 16 },
      (_, k) => (4 * (2 * k + 1)) / 32,
    );
    expect(r).toEqual({
      ok: true,
      value: {
        track_id: track,
        markers_sec: expected,
        slices: 16,
        method: "transients",
        truncated: false,
      },
      changed: true,
    });
  });

  it("slicer_to_kit replaces the slicer with one pad per slice", async () => {
    const t = new FakeTransport();
    const audio = t.seedAudio({
      name: "break.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 176400,
    });
    const track = await instrumentTrack(t);
    await cmd(t, "set_instrument", { track, preset: "slicer", audio });
    await cmd(t, "set_slice_markers", {
      track,
      markers_sec: [0, 0.5, 1.5],
    });

    const r = await cmd(t, "slicer_to_kit", { track });
    expect(r.ok).toBe(true);
    if (!r.ok) return;
    const value = r.value as {
      track_id: string;
      pads: { id: string; key: number }[];
      instrument: {
        type: string;
        mode: { type: string; pads: Record<string, unknown>[] };
      };
    };
    expect(value.track_id).toBe(track);
    expect(value.pads.map((p) => p.key)).toEqual([36, 37, 38]);
    expect(value.instrument.type).toBe("sampler");
    expect(value.instrument.mode.type).toBe("kit");
    expect(value.instrument.mode.pads).toHaveLength(3);

    const instrument = await instrumentOf(t, track);
    expect(instrument.type).toBe("sampler");
    const pads = (instrument.mode as { pads: Record<string, unknown>[] }).pads;
    expect(pads).toHaveLength(3);
    // Slice i's pad: key root+i, the slicer's file, [start,end) as a
    // fraction of the 4 s file, 2 ms edge fades, one-shot.
    expect(pads[0]).toMatchObject({
      key: 36,
      sample: audio,
      start: 0,
      end: 0.125,
      attack_ms: 2,
      release_ms: 2,
      mode: "one_shot",
    });
    expect(pads[1]).toMatchObject({ key: 37, start: 0.125, end: 0.375 });
    expect(pads[2]).toMatchObject({ key: 38, start: 0.375, end: 1 });
    expect(typeof pads[0].id).toBe("string");

    // One undo step restores the slicer exactly.
    const u = await cmd(t, "undo", {});
    expect(u).toEqual({ ok: true, value: { undone: true }, changed: true });
    const restored = await instrumentOf(t, track);
    expect(restored.type).toBe("slicer");
    expect(restored.markers_sec).toEqual([0, 0.5, 1.5]);
  });
});

describe("FakeTransport arm/monitor + recording", () => {
  const audioTrack = async (t: FakeTransport) => {
    const r = await cmd(t, "add_track", { kind: "audio" });
    if (!r.ok) throw new Error(r.error.message);
    return (r.value as { track_id: string }).track_id;
  };
  const instrumentTrack = async (t: FakeTransport) => {
    const r = await cmd(t, "add_track", { kind: "instrument" });
    if (!r.ok) throw new Error(r.error.message);
    return (r.value as { track_id: string }).track_id;
  };
  interface TransportReply {
    playing: boolean;
    audible: boolean;
    recording: { start_tick: number; tracks: string[] } | null;
  }
  const getTransport = (t: FakeTransport) =>
    t.query({ query: "get_transport", args: {} }) as Promise<TransportReply>;
  const kindOf = async (t: FakeTransport, track: string) => {
    const ctx = (await t.query({ query: "get_context", args: {} })) as {
      project: {
        tracks: {
          id: string;
          kind: { type: string; arm?: boolean; monitor?: boolean };
        }[];
      };
    };
    return ctx.project.tracks.find((x) => x.id === track)?.kind;
  };

  it("set_track_arm/set_track_monitor flip the flags, no-op on same value, and undo", async () => {
    const t = new FakeTransport();
    const track = await audioTrack(t);

    const arm = await cmd(t, "set_track_arm", { track, arm: true });
    expect(arm).toEqual({
      ok: true,
      value: { track_id: track, arm: true },
      changed: true,
    });
    expect((await kindOf(t, track))?.arm).toBe(true);

    // Setting the current value is a no-op: changed:false, no undo step.
    const noop = await cmd(t, "set_track_arm", { track, arm: true });
    expect(noop).toEqual({
      ok: true,
      value: { track_id: track, arm: true },
      changed: false,
    });

    const mon = await cmd(t, "set_track_monitor", {
      track,
      monitor: true,
    });
    expect(mon).toEqual({
      ok: true,
      value: { track_id: track, monitor: true },
      changed: true,
    });
    expect((await kindOf(t, track))?.monitor).toBe(true);

    // Each change was one undo step, like the other track settings.
    await t.dispatch({ cmd: "undo", args: {} });
    expect((await kindOf(t, track))?.monitor).toBe(false);
    await t.dispatch({ cmd: "undo", args: {} });
    expect((await kindOf(t, track))?.arm).toBe(false);
  });

  it("arm/monitor on an instrument track errors naming the audio track ids", async () => {
    const t = new FakeTransport();
    const inst = await instrumentTrack(t);
    const audio = await audioTrack(t);

    for (const name of ["set_track_arm", "set_track_monitor"] as const) {
      const r = await cmd(t, name, {
        track: inst,
        [name === "set_track_arm" ? "arm" : "monitor"]: true,
      });
      expect(r.ok).toBe(false);
      if (!r.ok) {
        expect(r.error.code).toBe("invalid_args");
        expect(r.error.message).toContain(
          "only audio tracks can be record-armed and monitored",
        );
        expect(r.error.message).toContain(audio);
      }
    }

    // An unknown id lists every track, like unknown_track_err.
    const bad = await cmd(t, "set_track_arm", { track: "nope", arm: true });
    expect(bad.ok).toBe(false);
    if (!bad.ok) {
      expect(bad.error.message).toContain('unknown track "nope"');
      expect(bad.error.message).toContain(inst);
      expect(bad.error.message).toContain(audio);
    }
  });

  it("start_recording needs an armed track, reports the take, and stop_recording clears it", async () => {
    const t = new FakeTransport();
    const a = await audioTrack(t);
    const b = await audioTrack(t);

    // Nothing armed → the error names the audio ids and the fix.
    const none = await cmd(t, "start_recording", {});
    expect(none.ok).toBe(false);
    if (!none.ok) {
      expect(none.error.message).toContain("no audio track is armed");
      expect(none.error.message).toContain("set_track_arm");
      expect(none.error.message).toContain(a);
      expect(none.error.message).toContain(b);
    }

    await cmd(t, "set_track_arm", { track: a, arm: true });
    await cmd(t, "set_playhead", { ticks: 960 });
    const start = await cmd(t, "start_recording", {});
    expect(start).toEqual({
      ok: true,
      value: { recording: true, start_tick: 960, tracks: [a], playing: true },
      changed: false,
    });
    // get_transport reports the running take (only armed tracks land on it).
    expect(await getTransport(t)).toMatchObject({
      playing: true,
      recording: { start_tick: 960, tracks: [a] },
    });

    // A second start while a take runs is rejected.
    const again = await cmd(t, "start_recording", {});
    expect(again.ok).toBe(false);
    if (!again.ok) {
      expect(again.error.message).toContain("already recording since tick 960");
      expect(again.error.message).toContain(a);
    }

    const stop = await cmd(t, "stop_recording", {});
    expect(stop).toEqual({
      ok: true,
      value: { start_tick: 960, tracks: [a] },
      changed: false,
    });
    const after = await getTransport(t);
    expect(after.recording).toBeNull();
    // Playback keeps its state — stop is a separate command.
    expect(after.playing).toBe(true);
  });

  it("start_recording with no audio tracks at all says to create one", async () => {
    const t = new FakeTransport();
    await instrumentTrack(t);
    const r = await cmd(t, "start_recording", {});
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(r.error.message).toContain(
        "no audio track is armed and the project has no audio tracks",
      );
      expect(r.error.message).toContain('add_track: {"kind":"audio"}');
    }
  });

  it("stop_recording errors when not recording", async () => {
    const t = new FakeTransport();
    const r = await cmd(t, "stop_recording", {});
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(r.error.code).toBe("invalid_args");
      expect(r.error.message).toContain("not recording");
      expect(r.error.message).toContain("start_recording");
    }
  });
});

describe("FakeTransport set_active_take", () => {
  /** An audio track with one audio clip plus `extra` seeded takes on
   * top — the stack a re-record lands (each seedTake activates the
   * new take, like core's land_recording). */
  const seedStackedClip = async (t: FakeTransport, extra: number) => {
    const tr = await cmd(t, "add_track", { kind: "audio" });
    if (!tr.ok) throw new Error(tr.error.message);
    const track = (tr.value as { track_id: string }).track_id;
    const a1 = t.seedAudio({
      name: "one.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 44100,
    });
    const made = await cmd(t, "add_audio_clip", {
      track,
      audio: a1,
      start: 0,
      len: 3840,
    });
    if (!made.ok) throw new Error(made.error.message);
    const clip = (made.value as { clip_id: string }).clip_id;
    const a2 = t.seedAudio({
      name: "two.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 22050,
    });
    for (let i = 0; i < extra; i++) t.seedTake(clip, i === 0 ? a2 : a1);
    return { track, clip, audios: [a1, a2] };
  };

  /** One instrument track with one pattern clip — the wrong-kind id. */
  const seedPatternClip = async (t: FakeTransport) => {
    const tr = await cmd(t, "add_track", { kind: "instrument" });
    if (!tr.ok) throw new Error(tr.error.message);
    const track = (tr.value as { track_id: string }).track_id;
    const pat = await cmd(t, "create_pattern", { track });
    if (!pat.ok) throw new Error(pat.error.message);
    const { slot_id } = pat.value as { slot_id: string };
    const made = await cmd(t, "add_pattern_clip", {
      track,
      slot: slot_id,
      start: 0,
    });
    if (!made.ok) throw new Error(made.error.message);
    return (made.value as { clip_id: string }).clip_id;
  };

  const clipOf = async (t: FakeTransport, clip: string) => {
    const ctx = (await t.query({ query: "get_context", args: {} })) as {
      project: {
        tracks: {
          clips: {
            id: string;
            active?: number;
            takes?: unknown[];
            audio?: string;
          }[];
        }[];
      };
    };
    for (const track of ctx.project.tracks) {
      const c = track.clips.find((c) => c.id === clip);
      if (c !== undefined) return c;
    }
    throw new Error(`clip ${clip} not in context`);
  };

  it("switches the active take, no-ops on a repeat pick, and undoes", async () => {
    const t = new FakeTransport();
    const { clip, audios } = await seedStackedClip(t, 1);
    let fired = 0;
    t.onChange(() => fired++);

    // The seeded re-record activated the new take; the context
    // flattens its audio id onto the clip.
    let c = await clipOf(t, clip);
    expect(c.takes).toHaveLength(2);
    expect(c.active).toBe(1);
    expect(c.audio).toBe(audios[1]);

    const r = await cmd(t, "set_active_take", { clip, take: 0 });
    expect(r).toEqual({
      ok: true,
      value: { clip_id: clip, take: 0 },
      changed: true,
    });
    expect(fired).toBe(1);
    c = await clipOf(t, clip);
    expect(c.active).toBe(0);
    expect(c.audio).toBe(audios[0]);

    // Picking the already-active take is a no-op: changed:false, no
    // undo step, no onChange.
    const noop = await cmd(t, "set_active_take", { clip, take: 0 });
    expect(noop).toEqual({
      ok: true,
      value: { clip_id: clip, take: 0 },
      changed: false,
    });
    expect(fired).toBe(1);

    // One undo step returns to take 1 — the no-op added nothing.
    const u = await cmd(t, "undo", {});
    expect(u.ok).toBe(true);
    expect((await clipOf(t, clip)).active).toBe(1);
  });

  it("names the valid range and take count on an out-of-range take", async () => {
    const t = new FakeTransport();
    const { clip } = await seedStackedClip(t, 1);

    const over = await cmd(t, "set_active_take", { clip, take: 2 });
    expect(over.ok).toBe(false);
    if (!over.ok) {
      expect(over.error.code).toBe("invalid_args");
      expect(over.error.message).toContain("out of range");
      expect(over.error.message).toContain(clip);
      expect(over.error.message).toContain("2 takes");
      expect(over.error.message).toContain("0 to 1");
    }
  });

  it("a one-take clip accepts only take 0 and reports '1 take'", async () => {
    const t = new FakeTransport();
    const { clip } = await seedStackedClip(t, 0);

    const r = await cmd(t, "set_active_take", { clip, take: 0 });
    expect(r).toEqual({
      ok: true,
      value: { clip_id: clip, take: 0 },
      changed: false,
    });

    const over = await cmd(t, "set_active_take", { clip, take: 1 });
    expect(over.ok).toBe(false);
    if (!over.ok) {
      expect(over.error.message).toContain("1 take");
      expect(over.error.message).toContain("0 to 0");
    }
  });

  it("rejects a malformed take like serde's u32, an unknown id lists the audio clip ids, a pattern clip says audio only", async () => {
    const t = new FakeTransport();
    const { clip } = await seedStackedClip(t, 1);
    const pclip = await seedPatternClip(t);

    for (const take of [-1, 0.5, "1", undefined]) {
      const bad = await cmd(t, "set_active_take", { clip, take });
      expect(bad.ok).toBe(false);
      if (!bad.ok) {
        expect(bad.error.code).toBe("invalid_args");
        expect(bad.error.message).toContain("non-negative integer");
      }
    }

    // An unknown clip id lists the valid audio clip ids by track.
    const nope = await cmd(t, "set_active_take", { clip: "id999", take: 0 });
    expect(nope.ok).toBe(false);
    if (!nope.ok) {
      expect(nope.error.message).toContain("id999");
      expect(nope.error.message).toContain(clip);
    }

    // A pattern clip errors saying the command needs an audio clip.
    const wrong = await cmd(t, "set_active_take", { clip: pclip, take: 0 });
    expect(wrong.ok).toBe(false);
    if (!wrong.ok) {
      expect(wrong.error.message).toContain("pattern clip");
      expect(wrong.error.message).toContain("audio clips only");
    }
  });
});

describe("FakeTransport latency offset", () => {
  const listDevices = (t: FakeTransport) =>
    t.query({ query: "list_audio_devices", args: {} }) as Promise<{
      latency_offset_ms: number;
    }>;

  it("set_latency_offset validates 0.0–500.0 with a fixable message", async () => {
    const t = new FakeTransport();
    let fired = 0;
    t.onChange(() => fired++);

    for (const bad of [-0.1, 500.1, "10", NaN]) {
      const r = await cmd(t, "set_latency_offset", { ms: bad });
      expect(r.ok).toBe(false);
      if (!r.ok) {
        expect(r.error.code).toBe("invalid_args");
        expect(r.error.message).toContain("0.0 and 500.0");
        expect(r.error.message).toContain('{"ms":10.0}');
      }
    }
    expect(fired).toBe(0);
    expect((await listDevices(t)).latency_offset_ms).toBe(0);
  });

  it("stores the offset, reports it in list_audio_devices, and stays out of undo history", async () => {
    const t = new FakeTransport();
    let fired = 0;
    t.onChange(() => fired++);

    const r = await cmd(t, "set_latency_offset", { ms: 12.5 });
    // Runtime only: changed:false, no onChange, no undo step, no
    // history moment — like the core's latency_offset_ms.
    expect(r).toEqual({
      ok: true,
      value: { latency_offset_ms: 12.5 },
      changed: false,
    });
    expect(fired).toBe(0);
    expect((await listDevices(t)).latency_offset_ms).toBe(12.5);

    const hist = await cmd(t, "list_history", { limit: 1000 });
    expect(hist.ok).toBe(true);
    if (hist.ok) {
      expect((hist.value as { entries: unknown[] }).entries).toHaveLength(0);
    }
    const undo = await cmd(t, "undo", {});
    expect(undo).toEqual({
      ok: true,
      value: { undone: false },
      changed: false,
    });
    expect((await listDevices(t)).latency_offset_ms).toBe(12.5);
  });

  it("run_latency_calibration is a deterministic loopback stand-in that applies the offset", async () => {
    const t = new FakeTransport();
    let fired = 0;
    t.onChange(() => fired++);

    const r = await cmd(t, "run_latency_calibration", {});
    expect(r).toEqual({
      ok: true,
      value: { offset_ms: 10, delay_frames: 480 },
      changed: false,
    });
    expect(fired).toBe(0);
    // The measured offset lands in the same state set_latency_offset
    // writes — and never enters the undo history.
    expect((await listDevices(t)).latency_offset_ms).toBe(10);

    const hist = await cmd(t, "list_history", { limit: 1000 });
    expect(hist.ok).toBe(true);
    if (hist.ok) {
      expect((hist.value as { entries: unknown[] }).entries).toHaveLength(0);
    }
  });
});

describe("FakeTransport audio devices", () => {
  it("set_audio_device with a non-null id and an empty list is invalid_args, like core", async () => {
    const t = new FakeTransport({ devices: [] });
    const r = await cmd(t, "set_audio_device", { id: "usb-dac" });
    expect(r).toEqual({
      ok: false,
      error: {
        code: "invalid_args",
        message:
          "no audio output devices are available (the device list is empty); pass null for the system default",
      },
    });
    // null still picks the system default.
    const def = await cmd(t, "set_audio_device", { id: null });
    expect(def).toEqual({
      ok: true,
      value: { audio_device: null },
      changed: false,
    });
  });

  it("set_input_device with a non-null id and an empty list is invalid_args, like core", async () => {
    const t = new FakeTransport({ inputs: [] });
    const r = await cmd(t, "set_input_device", { id: "usb-mic" });
    expect(r).toEqual({
      ok: false,
      error: {
        code: "invalid_args",
        message:
          "no audio input devices are available (the device list is empty); pass null for the system default",
      },
    });
    const def = await cmd(t, "set_input_device", { id: null });
    expect(def).toEqual({
      ok: true,
      value: { input_device: null },
      changed: false,
    });
  });

  it("an unknown id against a non-empty list names the valid devices", async () => {
    const t = new FakeTransport();
    const r = await cmd(t, "set_audio_device", { id: "nope" });
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(r.error.code).toBe("invalid_args");
      expect(r.error.message).toContain("usb-dac");
    }
    const inp = await cmd(t, "set_input_device", { id: "nope" });
    expect(inp.ok).toBe(false);
    if (!inp.ok) {
      expect(inp.error.code).toBe("invalid_args");
      expect(inp.error.message).toContain("builtin-mic");
    }
  });
});

describe("FakeTransport mixer", () => {
  interface MixerCtx {
    project: {
      tracks: {
        id: string;
        strip: {
          volume_db: number;
          pan: number;
          sends: Record<string, number>;
          fx: { kind: string }[];
        };
      }[];
      returns: {
        id: string;
        name: string;
        strip: {
          volume_db: number;
          pan: number;
          sends: Record<string, number>;
          fx: { kind: string; params: Record<string, number> }[];
        };
      }[];
      master: {
        volume_db: number;
        pan: number;
        sends: Record<string, number>;
        fx: { kind: string; params: Record<string, number> }[];
      };
    };
  }
  const mixerCtx = (t: FakeTransport) =>
    t.query({ query: "get_context", args: {} }) as Promise<MixerCtx>;
  const addTrack = async (t: FakeTransport) => {
    const r = await cmd(t, "add_track", { kind: "audio" });
    expect(r.ok).toBe(true);
    if (r.ok) return (r.value as { track_id: string }).track_id;
    throw new Error("unreachable");
  };

  it("seeds two default returns + a master limiter like the core", async () => {
    const t = new FakeTransport();
    const ctx = await mixerCtx(t);
    expect(ctx.project.returns.map((r) => r.name)).toEqual(["Reverb", "Delay"]);
    // Core's default buses are fully wet stock effects.
    expect(ctx.project.returns[0].strip.fx[0].kind).toBe("reverb");
    expect(ctx.project.returns[0].strip.fx[0].params.mix).toBe(1);
    expect(ctx.project.returns[1].strip.fx[0].kind).toBe("delay");
    expect(ctx.project.master.fx[0].kind).toBe("limiter");
    expect(ctx.project.master.fx[0].params.ceiling_db).toBeCloseTo(-0.3);
  });

  it("set_track_volume/pan address tracks, returns and master; undo steps once", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t);
    const ctx0 = await mixerCtx(t);
    const bus = ctx0.project.returns[0].id;

    const r = await cmd(t, "set_track_volume", {
      track,
      volume_db: -6,
    });
    expect(r).toEqual({
      ok: true,
      value: { track, volume_db: -6 },
      changed: true,
    });
    const p = await cmd(t, "set_track_pan", { track: "master", pan: 0.5 });
    expect(p.ok).toBe(true);
    const b = await cmd(t, "set_track_volume", {
      track: bus,
      volume_db: -3,
    });
    expect(b.ok).toBe(true);

    const ctx = await mixerCtx(t);
    expect(ctx.project.tracks[0].strip.volume_db).toBe(-6);
    expect(ctx.project.master.pan).toBe(0.5);
    expect(ctx.project.returns[0].strip.volume_db).toBe(-3);

    // Same value is a no-op: not changed, no undo step.
    const noop = await cmd(t, "set_track_volume", {
      track,
      volume_db: -6,
    });
    expect(noop.ok).toBe(true);
    if (noop.ok) expect(noop.changed).toBe(false);

    const u = await cmd(t, "undo", {});
    expect(u.ok).toBe(true);
    if (u.ok) expect(u.value).toEqual({ undone: true });
    const ctx2 = await mixerCtx(t);
    expect(ctx2.project.returns[0].strip.volume_db).toBe(0);
    expect(ctx2.project.tracks[0].strip.volume_db).toBe(-6);
  });

  it("rejects out-of-range volume/pan with the range in the message", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t);
    const bad = await cmd(t, "set_track_volume", {
      track,
      volume_db: 12,
    });
    expect(bad.ok).toBe(false);
    if (!bad.ok) {
      expect(bad.error.code).toBe("invalid_args");
      expect(bad.error.message).toContain("-120");
      expect(bad.error.message).toContain("6");
    }
    const badPan = await cmd(t, "set_track_pan", { track, pan: 2 });
    expect(badPan.ok).toBe(false);
    if (!badPan.ok) {
      expect(badPan.error.message).toContain("-1");
      expect(badPan.error.message).toContain("1");
    }
  });

  it("unknown strip targets list track ids, return ids and master", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t);
    const ctx = await mixerCtx(t);
    const bus = ctx.project.returns[0].id;
    const bad = await cmd(t, "set_track_volume", {
      track: "nope",
      volume_db: 0,
    });
    expect(bad.ok).toBe(false);
    if (!bad.ok) {
      expect(bad.error.code).toBe("invalid_args");
      expect(bad.error.message).toContain(track);
      expect(bad.error.message).toContain(bus);
      expect(bad.error.message).toContain("master");
    }
  });

  it("set_send routes a track to a return; null removes it; undo restores", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t);
    const ctx = await mixerCtx(t);
    const bus = ctx.project.returns[0].id;

    const r = await cmd(t, "set_send", {
      track,
      return_id: bus,
      level_db: -12,
    });
    expect(r).toEqual({
      ok: true,
      value: { track, return_id: bus, level_db: -12 },
      changed: true,
    });
    let sends = (await mixerCtx(t)).project.tracks[0].strip.sends;
    expect(sends[bus]).toBe(-12);

    const off = await cmd(t, "set_send", {
      track,
      return_id: bus,
      level_db: null,
    });
    expect(off.ok).toBe(true);
    sends = (await mixerCtx(t)).project.tracks[0].strip.sends;
    expect(sends[bus]).toBeUndefined();

    const u = await cmd(t, "undo", {});
    expect(u.ok).toBe(true);
    sends = (await mixerCtx(t)).project.tracks[0].strip.sends;
    expect(sends[bus]).toBe(-12);
  });

  it("set_send refuses non-track sources and names valid ids", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t);
    const ctx = await mixerCtx(t);
    const bus = ctx.project.returns[0].id;

    // Returns/master can't send (no command exists for their sends).
    const fromMaster = await cmd(t, "set_send", {
      track: "master",
      return_id: bus,
      level_db: 0,
    });
    expect(fromMaster.ok).toBe(false);
    if (!fromMaster.ok) expect(fromMaster.error.message).toContain(track);
    const fromBus = await cmd(t, "set_send", {
      track: bus,
      return_id: bus,
      level_db: 0,
    });
    expect(fromBus.ok).toBe(false);
    if (!fromBus.ok) expect(fromBus.error.message).toContain(track);

    const badTrack = await cmd(t, "set_send", {
      track: "nope",
      return_id: bus,
      level_db: 0,
    });
    expect(badTrack.ok).toBe(false);
    if (!badTrack.ok) expect(badTrack.error.message).toContain(track);

    const badBus = await cmd(t, "set_send", {
      track,
      return_id: "nope",
      level_db: 0,
    });
    expect(badBus.ok).toBe(false);
    if (!badBus.ok) {
      expect(badBus.error.message).toContain(bus);
      expect(badBus.error.message).toContain("Reverb");
    }

    const badLevel = await cmd(t, "set_send", {
      track,
      return_id: bus,
      level_db: 9,
    });
    expect(badLevel.ok).toBe(false);
    if (!badLevel.ok) expect(badLevel.error.message).toContain("6");
  });

  it("add_return creates an empty bus; remove_return drops it and its sends; undo restores both", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t);

    const badName = await cmd(t, "add_return", { name: "  " });
    expect(badName.ok).toBe(false);

    const added = await cmd(t, "add_return", { name: "Chamber" });
    expect(added.ok).toBe(true);
    if (!added.ok) return;
    const rid = (added.value as { return_id: string }).return_id;

    let ctx = await mixerCtx(t);
    const bus = ctx.project.returns.find((r) => r.id === rid)!;
    expect(bus.name).toBe("Chamber");
    // Added returns start empty: unity gain, centered, no fx.
    expect(bus.strip.volume_db).toBe(0);
    expect(bus.strip.pan).toBe(0);
    expect(bus.strip.fx).toHaveLength(0);

    // Names may repeat — the id is what set_send keys on.
    const dupe = await cmd(t, "add_return", { name: "Chamber" });
    expect(dupe.ok).toBe(true);

    await cmd(t, "set_send", { track, return_id: rid, level_db: -9 });
    const gone = await cmd(t, "remove_return", { return_id: rid });
    expect(gone).toEqual({
      ok: true,
      value: { removed: true },
      changed: true,
    });
    ctx = await mixerCtx(t);
    expect(ctx.project.returns.find((r) => r.id === rid)).toBeUndefined();
    expect(ctx.project.tracks[0].strip.sends[rid]).toBeUndefined();

    // Removing an unknown return lists the live ids.
    const bad = await cmd(t, "remove_return", { return_id: "nope" });
    expect(bad.ok).toBe(false);
    if (!bad.ok) {
      for (const r of ctx.project.returns) {
        expect(bad.error.message).toContain(r.id);
      }
    }

    // One undo step restores the bus AND the send.
    const u = await cmd(t, "undo", {});
    expect(u.ok).toBe(true);
    ctx = await mixerCtx(t);
    expect(ctx.project.returns.find((r) => r.id === rid)?.name).toBe("Chamber");
    expect(ctx.project.tracks[0].strip.sends[rid]).toBe(-9);
  });

  it("get_meters shape lists tracks, returns, master in order", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t);
    const ctx = await mixerCtx(t);
    const [reverb, delay] = ctx.project.returns;
    const meters = () =>
      t.query({ query: "get_meters", args: {} }) as Promise<{
        floor_db: number;
        strips: { id: string; kind: string; peak_db: [number, number] }[];
      }>;

    // Stopped: mixer order (tracks, returns, master), all floor.
    let m = await meters();
    expect(m.floor_db).toBe(-96);
    expect(m.strips.map((s) => s.id)).toEqual([
      track,
      reverb.id,
      delay.id,
      "master",
    ]);
    expect(m.strips.map((s) => s.kind)).toEqual([
      "track",
      "return",
      "return",
      "master",
    ]);
    for (const s of m.strips) expect(s.peak_db).toEqual([-96, -96]);

    // Playing with no clips — still the floor everywhere.
    await cmd(t, "play", {});
    m = await meters();
    for (const s of m.strips) expect(s.peak_db).toEqual([-96, -96]);

    // An unmuted track holding a clip reads −12 dBFS; so do master and
    // every return it feeds — an unfed return stays at the floor.
    const audio = t.seedAudio({
      name: "kick.wav",
      sample_rate: 48000,
      channels: 2,
      frames: 48000,
    });
    const clip = await cmd(t, "add_audio_clip", { track, audio, start: 0 });
    expect(clip.ok).toBe(true);
    const send = await cmd(t, "set_send", {
      track,
      return_id: reverb.id,
      level_db: -12,
    });
    expect(send.ok).toBe(true);
    m = await meters();
    expect(m.strips.map((s) => s.peak_db)).toEqual([
      [-12, -12],
      [-12, -12],
      [-96, -96],
      [-12, -12],
    ]);

    // Muting the track silences it, its fed returns and master.
    await cmd(t, "set_track_mute", { track, mute: true });
    m = await meters();
    for (const s of m.strips) expect(s.peak_db).toEqual([-96, -96]);
  });
});

describe("FakeTransport effects", () => {
  interface FxCtx {
    project: {
      tracks: {
        id: string;
        strip: {
          fx: {
            id: string;
            kind: string;
            params: Record<string, number>;
            bypass: boolean;
            sidechain: string | null;
          }[];
        };
      }[];
      returns: { id: string; name: string }[];
      master: { fx: { kind: string }[] };
    };
  }
  const fxCtx = (t: FakeTransport) =>
    t.query({ query: "get_context", args: {} }) as Promise<FxCtx>;
  const addTrack = async (t: FakeTransport, name?: string) => {
    const r = await cmd(t, "add_track", {
      kind: "instrument",
      ...(name !== undefined ? { name } : {}),
    });
    expect(r.ok).toBe(true);
    if (r.ok) return (r.value as { track_id: string }).track_id;
    throw new Error("unreachable");
  };
  const addFx = async (t: FakeTransport, track: string, kind: string) => {
    const r = await cmd(t, "add_effect", { track, kind });
    expect(r.ok).toBe(true);
    if (r.ok) return (r.value as { effect_id: string }).effect_id;
    throw new Error("unreachable");
  };
  const trackFx = async (t: FakeTransport, track: string) =>
    (await fxCtx(t)).project.tracks.find((x) => x.id === track)!.strip.fx;

  it("list_effect_kinds returns the five kinds with their descriptor tables", async () => {
    const t = new FakeTransport();
    const r = (await t.query({
      query: "list_effect_kinds",
      args: {},
    })) as {
      kinds: {
        kind: string;
        name: string;
        params: {
          name: string;
          kind: string;
          min: number;
          max: number;
          default: number;
          unit?: string;
        }[];
      }[];
    };
    expect(r.kinds.map((k) => k.kind)).toEqual([
      "eq",
      "reverb",
      "delay",
      "compressor",
      "limiter",
    ]);
    expect(r.kinds.map((k) => k.name)).toEqual([
      "EQ",
      "Reverb",
      "Delay",
      "Compressor",
      "Limiter",
    ]);
    const eq = r.kinds[0];
    const hpf = eq.params.find((p) => p.name === "hpf_hz")!;
    expect(hpf).toMatchObject({
      kind: "float",
      min: 20,
      max: 20000,
      default: 20,
      unit: "Hz",
    });
    const delay = r.kinds[2];
    expect(delay.params.find((p) => p.name === "sync")!.kind).toBe("int");
    const comp = r.kinds[3];
    expect(comp.params.find((p) => p.name === "threshold_db")).toMatchObject({
      min: -60,
      max: 0,
      default: -18,
    });
    const lim = r.kinds[4];
    expect(lim.params.find((p) => p.name === "ceiling_db")!.default).toBe(-0.3);
  });

  it("add_effect appends a stock-params slot; index inserts; undo drops it", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t);

    const r = await cmd(t, "add_effect", { track, kind: "eq" });
    expect(r.ok).toBe(true);
    if (!r.ok) return;
    const { effect_id, index } = r.value as {
      effect_id: string;
      index: number;
    };
    expect(index).toBe(0);

    let fx = await trackFx(t, track);
    expect(fx).toHaveLength(1);
    expect(fx[0].id).toBe(effect_id);
    expect(fx[0].kind).toBe("eq");
    expect(fx[0].bypass).toBe(false);
    expect(fx[0].sidechain).toBeNull();
    // Stock params come from the descriptor defaults.
    expect(fx[0].params.hpf_hz).toBe(20);
    expect(fx[0].params.peak1_q).toBe(1);

    // `index` inserts at a position, not only at the end.
    const id2 = await addFx(t, track, "reverb");
    const mid = await cmd(t, "add_effect", {
      track,
      kind: "delay",
      index: 1,
    });
    expect(mid.ok).toBe(true);
    fx = await trackFx(t, track);
    expect(fx.map((e) => e.kind)).toEqual(["eq", "delay", "reverb"]);
    expect(fx[2].id).toBe(id2);

    // Out-of-range index states the valid range.
    const bad = await cmd(t, "add_effect", {
      track,
      kind: "delay",
      index: 9,
    });
    expect(bad.ok).toBe(false);
    if (!bad.ok) {
      expect(bad.error.code).toBe("invalid_args");
      expect(bad.error.message).toContain("between 0 and 3");
    }

    // An unknown kind lists the valid kinds.
    const badKind = await cmd(t, "add_effect", { track, kind: "phaser" });
    expect(badKind.ok).toBe(false);
    if (!badKind.ok) {
      for (const k of ["eq", "reverb", "delay", "compressor", "limiter"]) {
        expect(badKind.error.message).toContain(k);
      }
    }

    const u = await cmd(t, "undo", {});
    expect(u.ok).toBe(true);
    fx = await trackFx(t, track);
    expect(fx.map((e) => e.kind)).toEqual(["eq", "reverb"]);
  });

  it("a strip holds at most 8 effects — the 9th add errors naming the chain", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t);
    for (let i = 0; i < 8; i++) {
      await addFx(t, track, i % 2 === 0 ? "eq" : "reverb");
    }
    const ninth = await cmd(t, "add_effect", { track, kind: "delay" });
    expect(ninth.ok).toBe(false);
    if (!ninth.ok) {
      expect(ninth.error.code).toBe("invalid_args");
      expect(ninth.error.message).toContain("8 effects");
      // The message names the chain so the caller can remove one.
      const fx = await trackFx(t, track);
      expect(ninth.error.message).toContain(fx[0].id);
    }
  });

  it("remove_effect and move_effect reorder the chain; unknown effect ids list the chain", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t);
    const a = await addFx(t, track, "eq");
    const b = await addFx(t, track, "reverb");
    const c = await addFx(t, track, "compressor");

    const moved = await cmd(t, "move_effect", {
      track,
      effect: c,
      index: 0,
    });
    expect(moved).toEqual({
      ok: true,
      value: { track, effect: c, index: 0 },
      changed: true,
    });
    let fx = await trackFx(t, track);
    expect(fx.map((e) => e.id)).toEqual([c, a, b]);

    // Moving to the same slot is a no-op: changed:false, no undo step.
    const noop = await cmd(t, "move_effect", {
      track,
      effect: c,
      index: 0,
    });
    expect(noop.ok).toBe(true);
    if (noop.ok) expect(noop.changed).toBe(false);

    // An unknown effect id lists the chain's id (kind) pairs.
    const bad = await cmd(t, "remove_effect", { track, effect: "nope" });
    expect(bad.ok).toBe(false);
    if (!bad.ok) {
      for (const e of [c, a, b]) {
        expect(bad.error.message).toContain(e);
      }
    }

    const gone = await cmd(t, "remove_effect", { track, effect: a });
    expect(gone).toEqual({
      ok: true,
      value: { track, removed: true },
      changed: true,
    });
    fx = await trackFx(t, track);
    expect(fx.map((e) => e.id)).toEqual([c, b]);

    const u = await cmd(t, "undo", {});
    expect(u.ok).toBe(true);
    fx = await trackFx(t, track);
    expect(fx.map((e) => e.id)).toEqual([c, a, b]);
  });

  it("set_effect_bypass toggles; same state is a no-op; undo restores", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t);
    const fx = await addFx(t, track, "delay");

    const r = await cmd(t, "set_effect_bypass", {
      track,
      effect: fx,
      bypass: true,
    });
    expect(r).toEqual({
      ok: true,
      value: { track, effect: fx, bypass: true },
      changed: true,
    });
    expect((await trackFx(t, track))[0].bypass).toBe(true);

    const noop = await cmd(t, "set_effect_bypass", {
      track,
      effect: fx,
      bypass: true,
    });
    expect(noop.ok).toBe(true);
    if (noop.ok) expect(noop.changed).toBe(false);

    await cmd(t, "undo", {});
    expect((await trackFx(t, track))[0].bypass).toBe(false);
  });

  it("set_effect_param validates range and int-ness, writes on success", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t);
    const comp = await addFx(t, track, "compressor");
    const del = await addFx(t, track, "delay");

    const r = await cmd(t, "set_effect_param", {
      track,
      effect: comp,
      param: "threshold_db",
      value: -24,
    });
    expect(r).toEqual({
      ok: true,
      value: {
        track,
        effect: comp,
        param: "threshold_db",
        value: -24,
      },
      changed: true,
    });
    let fx = await trackFx(t, track);
    expect(fx[0].params.threshold_db).toBe(-24);

    // Same value is a no-op.
    const noop = await cmd(t, "set_effect_param", {
      track,
      effect: comp,
      param: "threshold_db",
      value: -24,
    });
    expect(noop.ok).toBe(true);
    if (noop.ok) expect(noop.changed).toBe(false);

    // Out of range states the min..max.
    const bad = await cmd(t, "set_effect_param", {
      track,
      effect: comp,
      param: "threshold_db",
      value: -70,
    });
    expect(bad.ok).toBe(false);
    if (!bad.ok) {
      expect(bad.error.message).toContain("-60");
      expect(bad.error.message).toContain("0");
    }

    // An int param must be a whole number.
    const frac = await cmd(t, "set_effect_param", {
      track,
      effect: del,
      param: "sync",
      value: 0.5,
    });
    expect(frac.ok).toBe(false);
    if (!frac.ok) {
      expect(frac.error.message).toContain("whole number");
    }

    // An unknown param lists the kind's params with ranges.
    const badParam = await cmd(t, "set_effect_param", {
      track,
      effect: comp,
      param: "nonsense",
      value: 1,
    });
    expect(badParam.ok).toBe(false);
    if (!badParam.ok) {
      expect(badParam.error.message).toContain("threshold_db");
      expect(badParam.error.message).toContain("ratio");
    }

    await cmd(t, "undo", {});
    fx = await trackFx(t, track);
    expect(fx[0].params.threshold_db).toBe(-18);
  });

  it("set_compressor_sidechain: tracks only, cycles error sidechain_cycle, null clears", async () => {
    const t = new FakeTransport();
    const a = await addTrack(t, "Kick");
    const b = await addTrack(t, "Bass");
    const comp = await addFx(t, a, "compressor");

    // A non-compressor refuses and names the kind.
    const eq = await addFx(t, a, "eq");
    const wrong = await cmd(t, "set_compressor_sidechain", {
      track: a,
      effect: eq,
      source: b,
    });
    expect(wrong.ok).toBe(false);
    if (!wrong.ok) {
      expect(wrong.error.message).toContain("eq");
      expect(wrong.error.message).toContain("compressor");
    }

    // Source must be a track — a return id or "master" gets the
    // sidechain_source error listing the tracks; an unknown id gets
    // unknown_track.
    const returns = (await fxCtx(t)).project.returns;
    const fromBus = await cmd(t, "set_compressor_sidechain", {
      track: a,
      effect: comp,
      source: returns[0].id,
    });
    expect(fromBus.ok).toBe(false);
    if (!fromBus.ok) {
      expect(fromBus.error.message).toContain(a);
      expect(fromBus.error.message).toContain(b);
    }
    const fromMaster = await cmd(t, "set_compressor_sidechain", {
      track: a,
      effect: comp,
      source: "master",
    });
    expect(fromMaster.ok).toBe(false);
    const unknown = await cmd(t, "set_compressor_sidechain", {
      track: a,
      effect: comp,
      source: "nope",
    });
    expect(unknown.ok).toBe(false);
    if (!unknown.ok) {
      expect(unknown.error.message).toContain("unknown track");
    }

    // The strip's own track closes a cycle: sidechain_cycle naming
    // the path and the cycle-free sources.
    const selfLoop = await cmd(t, "set_compressor_sidechain", {
      track: a,
      effect: comp,
      source: a,
    });
    expect(selfLoop.ok).toBe(false);
    if (!selfLoop.ok) {
      expect(selfLoop.error.code).toBe("sidechain_cycle");
      expect(selfLoop.error.message).toContain(a);
      expect(selfLoop.error.message).toContain(b);
    }

    const ok = await cmd(t, "set_compressor_sidechain", {
      track: a,
      effect: comp,
      source: b,
    });
    expect(ok).toEqual({
      ok: true,
      value: { track: a, effect: comp, source: b },
      changed: true,
    });
    let fx = await trackFx(t, a);
    expect(fx[0].sidechain).toBe(b);

    // B's compressor may not sidechain back to A — that closes a
    // cycle through B → A → B.
    const compB = await addFx(t, b, "compressor");
    const back = await cmd(t, "set_compressor_sidechain", {
      track: b,
      effect: compB,
      source: a,
    });
    expect(back.ok).toBe(false);
    if (!back.ok) expect(back.error.code).toBe("sidechain_cycle");

    // Same source is a no-op; null clears.
    const noop = await cmd(t, "set_compressor_sidechain", {
      track: a,
      effect: comp,
      source: b,
    });
    expect(noop.ok).toBe(true);
    if (noop.ok) expect(noop.changed).toBe(false);
    const cleared = await cmd(t, "set_compressor_sidechain", {
      track: a,
      effect: comp,
      source: null,
    });
    expect(cleared.ok).toBe(true);
    fx = await trackFx(t, a);
    expect(fx[0].sidechain).toBeNull();

    await cmd(t, "undo", {});
    fx = await trackFx(t, a);
    expect(fx[0].sidechain).toBe(b);
  });

  it("remove_track clears sidechains pointing at the removed track; undo restores", async () => {
    const t = new FakeTransport();
    const a = await addTrack(t, "Kick");
    const b = await addTrack(t, "Bass");
    const comp = await addFx(t, a, "compressor");
    await cmd(t, "set_compressor_sidechain", {
      track: a,
      effect: comp,
      source: b,
    });

    await cmd(t, "remove_track", { track: b });
    let fx = await trackFx(t, a);
    expect(fx[0].sidechain).toBeNull();

    await cmd(t, "undo", {});
    fx = await trackFx(t, a);
    expect(fx[0].sidechain).toBe(b);
  });
});

describe("FakeTransport automation commands mirror core", () => {
  interface AutoCtx {
    project: {
      tracks: {
        id: string;
        automation?: {
          id: string;
          target: Record<string, unknown>;
          points: { ticks: number; value: number }[];
        }[];
        strip: { fx: { id: string; kind: string }[] };
      }[];
      returns: { id: string; name: string }[];
    };
  }
  const autoCtx = (t: FakeTransport) =>
    t.query({ query: "get_context", args: {} }) as Promise<AutoCtx>;
  const lanesOf = async (t: FakeTransport, track: string) =>
    (await autoCtx(t)).project.tracks.find((x) => x.id === track)!.automation;
  const addTrack = async (t: FakeTransport) => {
    const r = await cmd(t, "add_track", { kind: "instrument" });
    expect(r.ok).toBe(true);
    if (r.ok) return (r.value as { track_id: string }).track_id;
    throw new Error("unreachable");
  };
  const addLane = async (
    t: FakeTransport,
    track: string,
    target: Record<string, unknown> = { kind: "volume" },
  ) => {
    const r = await cmd(t, "add_automation_lane", { track, target });
    if (!r.ok) throw new Error(`add_lane failed: ${r.error.message}`);
    return (r.value as { lane_id: string }).lane_id;
  };

  it("add → set → get_context shows the lane's points sorted by ticks", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t);
    let fired = 0;
    t.onChange(() => fired++);

    const add = await cmd(t, "add_automation_lane", {
      track,
      target: { kind: "volume" },
    });
    expect(add.ok).toBe(true);
    const lane = (add as { value: { lane_id: string } }).value.lane_id;

    // Tracks created by add_track start with an empty lane list.
    const set = await cmd(t, "set_automation_points", {
      track,
      lane,
      points: [
        { ticks: 3840, value: -20 },
        { ticks: 0, value: -10 },
        { ticks: 1920, value: 6 },
      ],
    });
    expect(set).toEqual({
      ok: true,
      value: { track, lane, points: 3 },
      changed: true,
    });
    expect(fired).toBe(2);

    const lanes = await lanesOf(t, track);
    expect(lanes).toHaveLength(1);
    expect(lanes![0].id).toBe(lane);
    expect(lanes![0].target).toEqual({ kind: "volume" });
    expect(lanes![0].points).toEqual([
      { ticks: 0, value: -10 },
      { ticks: 1920, value: 6 },
      { ticks: 3840, value: -20 },
    ]);
  });

  it("rejects duplicate ticks after sorting", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t);
    const lane = await addLane(t, track);
    let fired = 0;
    t.onChange(() => fired++);

    const r = await cmd(t, "set_automation_points", {
      track,
      lane,
      points: [
        { ticks: 960, value: -6 },
        { ticks: 0, value: 0 },
        { ticks: 960, value: -12 },
      ],
    });
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(r.error.code).toBe("invalid_args");
      expect(r.error.message).toContain("tick 960");
    }
    expect(fired).toBe(0);
    expect((await lanesOf(t, track))![0].points).toEqual([]);
  });

  it("rejects an out-of-range value and names the target's range", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t);
    const lane = await addLane(t, track);

    const r = await cmd(t, "set_automation_points", {
      track,
      lane,
      points: [{ ticks: 0, value: -200 }],
    });
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(r.error.message).toContain("-120");
      expect(r.error.message).toContain("6");
      expect(r.error.message).toContain("-200");
    }
    // And non-finite values fail the same way.
    const nan = await cmd(t, "set_automation_points", {
      track,
      lane,
      points: [{ ticks: 0, value: Number.NaN }],
    });
    expect(nan.ok).toBe(false);
  });

  it("rejects duplicate ticks, >4096 points and non-integer ticks", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t);
    const lane = await addLane(t, track);

    const tooMany = await cmd(t, "set_automation_points", {
      track,
      lane,
      points: Array.from({ length: 4097 }, (_, i) => ({
        ticks: i,
        value: 0,
      })),
    });
    expect(tooMany.ok).toBe(false);
    if (!tooMany.ok) expect(tooMany.error.message).toContain("4096");

    const frac = await cmd(t, "set_automation_points", {
      track,
      lane,
      points: [{ ticks: 1.5, value: 0 }],
    });
    expect(frac.ok).toBe(false);
    const neg = await cmd(t, "set_automation_points", {
      track,
      lane,
      points: [{ ticks: -1, value: 0 }],
    });
    expect(neg.ok).toBe(false);
    const notArray = await cmd(t, "set_automation_points", {
      track,
      lane,
      points: "nope",
    });
    expect(notArray.ok).toBe(false);
  });

  it("one lane per target — the duplicate error names the existing lane", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t);
    const lane = await addLane(t, track);

    const dup = await cmd(t, "add_automation_lane", {
      track,
      target: { kind: "volume" },
    });
    expect(dup.ok).toBe(false);
    if (!dup.ok) expect(dup.error.message).toContain(`"${lane}"`);
    expect(await lanesOf(t, track)).toHaveLength(1);

    // A different target is fine — pan lands beside volume.
    const pan = await addLane(t, track, { kind: "pan" });
    expect(typeof pan).toBe("string");
    expect(await lanesOf(t, track)).toHaveLength(2);
  });

  it("only tracks carry lanes — master and returns are rejected with valid ids", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t);
    const ctx = await autoCtx(t);

    const master = await cmd(t, "add_automation_lane", {
      track: "master",
      target: { kind: "volume" },
    });
    expect(master.ok).toBe(false);
    if (!master.ok) {
      expect(master.error.message).toContain("only tracks carry");
      expect(master.error.message).toContain(track);
    }
    const ret = await cmd(t, "add_automation_lane", {
      track: ctx.project.returns[0].id,
      target: { kind: "volume" },
    });
    expect(ret.ok).toBe(false);
    const bogus = await cmd(t, "add_automation_lane", {
      track: "nope",
      target: { kind: "volume" },
    });
    expect(bogus.ok).toBe(false);
  });

  it("a send lane needs a return id that exists", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t);
    const ctx = await autoCtx(t);
    const ret = ctx.project.returns[0];

    const send = await cmd(t, "add_automation_lane", {
      track,
      target: { kind: "send", return_id: ret.id },
    });
    expect(send.ok).toBe(true);

    const bogus = await cmd(t, "add_automation_lane", {
      track,
      target: { kind: "send", return_id: "no-such-return" },
    });
    expect(bogus.ok).toBe(false);
    if (!bogus.ok) {
      expect(bogus.error.message).toContain("Valid targets");
    }
  });

  it("the same point list is a no-op: changed:false and no undo step", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t);
    const lane = await addLane(t, track);
    const points = [
      { ticks: 0, value: -10 },
      { ticks: 1920, value: 6 },
    ];
    await cmd(t, "set_automation_points", { track, lane, points });
    let fired = 0;
    t.onChange(() => fired++);

    const again = await cmd(t, "set_automation_points", {
      track,
      lane,
      // Unsorted input compares equal after the sort — still a no-op.
      points: [...points].reverse(),
    });
    expect(again).toEqual({
      ok: true,
      value: { track, lane, points: 2 },
      changed: false,
    });
    expect(fired).toBe(0);

    // One undo undoes the original set — the no-op pushed nothing.
    await cmd(t, "undo", {});
    expect((await lanesOf(t, track))![0].points).toEqual([]);
  });

  it("remove_automation_lane removes it and undo restores it with its points", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t);
    const lane = await addLane(t, track);
    const points = [{ ticks: 0, value: -10 }];
    await cmd(t, "set_automation_points", { track, lane, points });

    const r = await cmd(t, "remove_automation_lane", { track, lane });
    expect(r).toEqual({
      ok: true,
      value: { track, removed: true },
      changed: true,
    });
    expect(await lanesOf(t, track)).toEqual([]);

    await cmd(t, "undo", {});
    const lanes = await lanesOf(t, track);
    expect(lanes).toHaveLength(1);
    expect(lanes![0].id).toBe(lane);
    expect(lanes![0].points).toEqual(points);

    // Removing an unknown lane lists what the track has.
    const bad = await cmd(t, "remove_automation_lane", {
      track,
      lane: "no-lane",
    });
    expect(bad.ok).toBe(false);
    if (!bad.ok) expect(bad.error.message).toContain(lane);
  });

  it("removing an effect or return drops the lanes that targeted it", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t);
    const ctx = await autoCtx(t);
    const ret = ctx.project.returns[0];

    const fx = await cmd(t, "add_effect", { track, kind: "reverb" });
    expect(fx.ok).toBe(true);
    const effectId = (fx as { value: { effect_id: string } }).value.effect_id;

    await addLane(t, track, {
      kind: "effect_param",
      effect: effectId,
      param: "decay_s",
    });
    await addLane(t, track, { kind: "send", return_id: ret.id });
    expect(await lanesOf(t, track)).toHaveLength(2);

    await cmd(t, "remove_effect", { track, effect: effectId });
    let lanes = await lanesOf(t, track);
    expect(lanes).toHaveLength(1);
    expect(lanes![0].target).toEqual({ kind: "send", return_id: ret.id });

    await cmd(t, "remove_return", { return_id: ret.id });
    lanes = await lanesOf(t, track);
    expect(lanes).toEqual([]);

    // Both drops share the removal's commit: undoing the return
    // removal restores the send lane too.
    await cmd(t, "undo", {});
    lanes = await lanesOf(t, track);
    expect(lanes).toHaveLength(1);
    expect(lanes![0].target).toEqual({ kind: "send", return_id: ret.id });
  });
});

describe("FakeTransport energy curve mirrors core", () => {
  interface EnergyCtx {
    project: { energy: { tick: number; value: number }[] };
  }
  const energyOf = async (t: FakeTransport) =>
    ((await t.query({ query: "get_context", args: {} })) as EnergyCtx).project
      .energy;

  it("set → get_context shows the curve sorted by tick; an empty list clears it", async () => {
    const t = new FakeTransport();
    let fired = 0;
    t.onChange(() => fired++);

    const r = await cmd(t, "set_energy_points", {
      points: [
        { tick: 15360, value: 0.9 },
        { tick: 0, value: 0.2 },
      ],
    });
    expect(r).toEqual({ ok: true, value: { points: 2 }, changed: true });
    expect(fired).toBe(1);
    expect(await energyOf(t)).toEqual([
      { tick: 0, value: 0.2 },
      { tick: 15360, value: 0.9 },
    ]);

    const clear = await cmd(t, "set_energy_points", { points: [] });
    expect(clear).toEqual({ ok: true, value: { points: 0 }, changed: true });
    expect(await energyOf(t)).toEqual([]);
  });

  it("rejects an out-of-range/non-finite value naming its index and the 0–1 range", async () => {
    const t = new FakeTransport();
    let fired = 0;
    t.onChange(() => fired++);

    const r = await cmd(t, "set_energy_points", {
      points: [
        { tick: 0, value: 0.5 },
        { tick: 3840, value: 1.5 },
      ],
    });
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(r.error.code).toBe("invalid_args");
      expect(r.error.message).toContain("index 1");
      expect(r.error.message).toContain("0–1");
      expect(r.error.message).toContain("1.5");
    }
    const nan = await cmd(t, "set_energy_points", {
      points: [{ tick: 0, value: Number.NaN }],
    });
    expect(nan.ok).toBe(false);
    expect(fired).toBe(0);
    expect(await energyOf(t)).toEqual([]);
  });

  it("rejects duplicate ticks naming the tick, >512 points naming the cap, and malformed points", async () => {
    const t = new FakeTransport();

    const dup = await cmd(t, "set_energy_points", {
      points: [
        { tick: 960, value: 0.5 },
        { tick: 0, value: 0.2 },
        { tick: 960, value: 0.8 },
      ],
    });
    expect(dup.ok).toBe(false);
    if (!dup.ok) {
      expect(dup.error.message).toContain("tick 960");
      expect(dup.error.message).toContain("once");
    }

    const tooMany = await cmd(t, "set_energy_points", {
      points: Array.from({ length: 513 }, (_, i) => ({
        tick: i,
        value: 0.5,
      })),
    });
    expect(tooMany.ok).toBe(false);
    if (!tooMany.ok) {
      expect(tooMany.error.message).toContain("512");
      expect(tooMany.error.message).toContain("fewer breakpoints");
    }

    const badTick = await cmd(t, "set_energy_points", {
      points: [{ tick: -4, value: 0.5 }],
    });
    expect(badTick.ok).toBe(false);
    const fracTick = await cmd(t, "set_energy_points", {
      points: [{ tick: 1.5, value: 0.5 }],
    });
    expect(fracTick.ok).toBe(false);
    const notArray = await cmd(t, "set_energy_points", { points: "nope" });
    expect(notArray.ok).toBe(false);
    expect(await energyOf(t)).toEqual([]);
  });

  it("the same curve is a no-op (changed:false, no undo step); undo restores the previous curve", async () => {
    const t = new FakeTransport();
    const first = [
      { tick: 0, value: 0.2 },
      { tick: 3840, value: 1 },
    ];
    await cmd(t, "set_energy_points", { points: first });
    const second = [...first, { tick: 15360, value: 0.4 }];
    await cmd(t, "set_energy_points", { points: second });

    // Unsorted re-send of the same curve: no commit, no undo step.
    let fired = 0;
    t.onChange(() => fired++);
    const again = await cmd(t, "set_energy_points", {
      points: [...second].reverse(),
    });
    expect(again).toEqual({ ok: true, value: { points: 3 }, changed: false });
    expect(fired).toBe(0);

    // One undo lands on the first curve, a second clears it entirely.
    await cmd(t, "undo", {});
    expect(await energyOf(t)).toEqual(first);
    await cmd(t, "undo", {});
    expect(await energyOf(t)).toEqual([]);

    // Redo walks forward the same way.
    await cmd(t, "redo", {});
    expect(await energyOf(t)).toEqual(first);
  });
});

describe("FakeTransport fill_from_curve mirrors core", () => {
  const BAR = 3840;

  interface FillCtx {
    project: {
      sections: { id: string; name: string; start: number; end: number }[];
      tracks: {
        id: string;
        clips: { id: string; start: number; muted: boolean }[];
      }[];
    };
    branch?: { id: string; name: string | null };
  }
  const ctx = (t: FakeTransport) =>
    t.query({ query: "get_context", args: {} }) as Promise<FillCtx>;

  /** Track ids with ≥1 unmuted clip STARTING inside `start..end` — the
   * "sounding" set crates/core/tests/fill.rs listens for. */
  const sounding = (
    project: FillCtx["project"],
    start: number,
    end: number,
  ): string[] =>
    project.tracks
      .filter((t) =>
        t.clips.some((c) => start <= c.start && c.start < end && !c.muted),
      )
      .map((t) => t.id);

  /** One track with `role`, a 1-bar pattern and a clip at bar 1 — the
   * fixture unit crates/core/tests/fill.rs builds on. */
  const addTrackWithRole = async (t: FakeTransport, role: string) => {
    const tr = await cmd(t, "add_track", { kind: "instrument", name: role });
    if (!tr.ok) throw new Error(tr.error.message);
    const track = (tr.value as { track_id: string }).track_id;
    const sr = await cmd(t, "set_track_role", { track, role });
    if (!sr.ok) throw new Error(sr.error.message);
    const pat = await cmd(t, "create_pattern", { track });
    if (!pat.ok) throw new Error(pat.error.message);
    const made = await cmd(t, "add_pattern_clip", {
      track,
      slot: (pat.value as { slot_id: string }).slot_id,
      start: 0,
      len: BAR,
    });
    if (!made.ok) throw new Error(made.error.message);
    return track;
  };

  /** One track per ladder rung (drums → fx), in arrange order. */
  const fiveRoleTracks = async (t: FakeTransport) => {
    const ids: string[] = [];
    for (const role of ["drums", "bass", "chords", "lead", "fx"]) {
      ids.push(await addTrackWithRole(t, role));
    }
    return ids;
  };

  /** The classic shape: quiet Intro/Outro around a loud Hook —
   * sections over bars 1–4 / 5–8 / 9–12, per-section means ≈0.1 /
   * ≈0.95 / ≈0.1 (the steps sit one tick inside each edge). */
  const shape = async (t: FakeTransport) => {
    for (const [name, start, end] of [
      ["Intro", 0, 4 * BAR],
      ["Hook", 4 * BAR, 8 * BAR],
      ["Outro", 8 * BAR, 12 * BAR],
    ] as const) {
      const r = await cmd(t, "add_section", { name, start, end });
      if (!r.ok) throw new Error(r.error.message);
    }
    const r = await cmd(t, "set_energy_points", {
      points: [
        { tick: 0, value: 0.1 },
        { tick: 4 * BAR - 1, value: 0.1 },
        { tick: 4 * BAR, value: 0.95 },
        { tick: 8 * BAR - 1, value: 0.95 },
        { tick: 8 * BAR, value: 0.1 },
      ],
    });
    if (!r.ok) throw new Error(r.error.message);
  };

  interface FillValue {
    branch_id: string;
    name: string;
    sections: {
      section: string;
      name: string;
      mean_energy: number;
      active_tracks: string[];
      active_roles: string[];
    }[];
  }

  it("high-energy sections activate more roles; the plan lands in a NEW branch", async () => {
    const t = new FakeTransport();
    const tracks = await fiveRoleTracks(t);
    const [drums, bass] = tracks;
    await shape(t);

    const r = await cmd(t, "fill_from_curve", {});
    expect(r.ok).toBe(true);
    if (!r.ok) return;
    // Like create_branch: the live doc is untouched, nothing to undo.
    expect(r.changed).toBe(false);
    const v = r.value as FillValue;
    expect(v.name).toBe("fill-1");
    expect(v.sections).toHaveLength(3);
    const report = (name: string) => {
      const s = v.sections.find((s) => s.name === name);
      if (s === undefined) throw new Error(`report missing ${name}`);
      return s;
    };
    expect(report("Hook").active_roles).toEqual([
      "drums",
      "bass",
      "chords",
      "lead",
      "fx",
    ]);
    expect(report("Intro").active_roles).toEqual(["drums"]);
    expect(report("Outro").active_roles).toEqual(["drums"]);

    // Nothing changed yet — the arrangement lives in the new branch.
    expect((await ctx(t)).branch?.id).toBe("main");
    const sw = await cmd(t, "switch_branch", { branch: v.branch_id });
    expect(sw.ok).toBe(true);
    const proj = (await ctx(t)).project;
    const count = (name: string) => {
      const s = proj.sections.find((s) => s.name === name)!;
      return sounding(proj, s.start, s.end).length;
    };
    expect(count("Hook")).toBeGreaterThan(count("Intro"));
    expect(count("Hook")).toBeGreaterThan(count("Outro"));

    // The ladder's first rung is the last one standing in quiet
    // sections — and it alone.
    for (const name of ["Intro", "Outro"]) {
      const s = proj.sections.find((s) => s.name === name)!;
      expect(sounding(proj, s.start, s.end)).toEqual([drums]);
    }

    // The quiet sections' thinness is a mute, not a delete: bass's
    // bar-1 clip is still there, muted.
    const bassTrack = proj.tracks.find((t) => t.id === bass)!;
    expect(bassTrack.clips.some((c) => c.start === 0 && c.muted)).toBe(true);

    // The hook's extra parts are real clips tiled across the section:
    // 4 one-bar copies, first starting exactly at the section start.
    const hook = proj.sections.find((s) => s.name === "Hook")!;
    for (const tr of proj.tracks) {
      const starts = tr.clips
        .filter((c) => hook.start <= c.start && c.start < hook.end && !c.muted)
        .map((c) => c.start);
      expect(starts).toHaveLength(4);
      expect(Math.min(...starts)).toBe(hook.start);
    }

    // The branch doc got its ONE "Fill from curve" commit: the newest
    // moment on the fill branch is it.
    const hist = await cmd(t, "list_history", { limit: 1 });
    expect(hist.ok).toBe(true);
    if (hist.ok) {
      const entries = (hist.value as { entries: { message: string }[] })
        .entries;
      expect(entries[0]?.message).toBe("Fill from curve");
    }
  });

  it("leaves get_context untouched and mints a fresh branch each call", async () => {
    const t = new FakeTransport();
    await fiveRoleTracks(t);
    await shape(t);

    const before = await ctx(t);
    const lbBefore = await cmd(t, "list_branches", {});
    if (!lbBefore.ok) throw new Error(lbBefore.error.message);
    const countBefore = (lbBefore.value as { branches: unknown[] }).branches
      .length;

    const d1 = await cmd(t, "fill_from_curve", {});
    expect(d1.ok).toBe(true);
    if (!d1.ok) return;
    expect(d1.changed).toBe(false);
    // get_context is byte-identical and still on main.
    expect(await ctx(t)).toEqual(before);
    expect((await ctx(t)).branch?.id).toBe("main");

    // A second fill makes a SECOND branch — never reuses or switches.
    const d2 = await cmd(t, "fill_from_curve", {});
    expect(d2.ok).toBe(true);
    if (!d1.ok || !d2.ok) return;
    const v1 = d1.value as FillValue;
    const v2 = d2.value as FillValue;
    expect(v2.branch_id).not.toBe(v1.branch_id);
    expect(v1.name).toBe("fill-1");
    expect(v2.name).toBe("fill-2");
    expect((await ctx(t)).branch?.id).toBe("main");

    const lbAfter = await cmd(t, "list_branches", {});
    expect(lbAfter.ok).toBe(true);
    if (lbAfter.ok) {
      expect((lbAfter.value as { branches: unknown[] }).branches.length).toBe(
        countBefore + 2,
      );
    }
  });

  it("errors name the command that fixes them; a taken name lists existing branches", async () => {
    const t = new FakeTransport();

    let r = await cmd(t, "fill_from_curve", {});
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.message).toContain("add_section");

    await cmd(t, "add_section", { name: "Intro", start: 0, end: 4 * BAR });
    r = await cmd(t, "fill_from_curve", {});
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.message).toContain("set_energy_points");

    await cmd(t, "set_energy_points", {
      points: [{ tick: 0, value: 0.5 }],
    });
    r = await cmd(t, "fill_from_curve", {});
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.message).toContain("add_pattern_clip");

    // With material in place a named fill succeeds; reusing the name
    // errors listing the existing branch names.
    await fiveRoleTracks(t);
    const named = await cmd(t, "fill_from_curve", { name: "hooked" });
    expect(named.ok).toBe(true);
    if (named.ok) {
      expect((named.value as FillValue).name).toBe("hooked");
    }
    r = await cmd(t, "fill_from_curve", { name: "hooked" });
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(r.error.message).toContain("already exists");
      expect(r.error.message).toContain("hooked");
      expect(r.error.message).toContain("main");
    }
  });

  it("same seed → same plan; rotation stays inside the same-role run", async () => {
    const t = new FakeTransport();
    const drumIds = (await fiveRoleTracks(t)).slice(0, 1);
    drumIds.push(await addTrackWithRole(t, "drums"));
    await shape(t);

    const r1 = await cmd(t, "fill_from_curve", { seed: 42 });
    const r2 = await cmd(t, "fill_from_curve", { seed: 42 });
    expect(r1.ok && r2.ok).toBe(true);
    if (!r1.ok || !r2.ok) return;
    const v1 = r1.value as FillValue;
    const v2 = r2.value as FillValue;
    expect(v1.branch_id).not.toBe(v2.branch_id);
    // Same seed → same active_tracks per section.
    expect(v1.sections).toEqual(v2.sections);
    // Whichever drums track leads, roles stay ladder-ordered and the
    // Intro leader is always a drums track.
    expect(v1.sections[0].active_roles).toEqual(["drums"]);
    expect(v1.sections[1].active_roles).toEqual([
      "drums",
      "drums",
      "bass",
      "chords",
      "lead",
      "fx",
    ]);
    expect(drumIds).toContain(v1.sections[0].active_tracks[0]);
  });
});

interface MlStatusReply {
  runtime_available: boolean;
  models: {
    name: string;
    ready: boolean;
    downloading: boolean;
    bytes_done: number;
    bytes_total: number;
    error?: string;
  }[];
  indexing: {
    folder: string;
    state: string;
    done: number;
    total: number;
    failed: number;
    error?: string;
  }[];
}

const mlStatus = (t: FakeTransport) =>
  t.query({ query: "ml_status", args: {} }) as Promise<MlStatusReply>;

const ML_LIBRARY = {
  folders: ["/samples/drums"],
  files: ["/samples/drums/deep_kick_01.wav", "/samples/drums/notes.txt"],
};

describe("FakeTransport ML (download_model / ml_status)", () => {
  it("ml_status reports the runtime flag, the manifest and per-folder indexing", async () => {
    const t = new FakeTransport({ library: ML_LIBRARY });
    const s = await mlStatus(t);
    expect(s.runtime_available).toBe(true);
    expect(s.models).toHaveLength(2);
    const m = s.models[0];
    expect(m.name).toBe("clap");
    expect(m.ready).toBe(false);
    expect(m.downloading).toBe(false);
    // No download entry yet: zero counters like the headless host.
    expect(m.bytes_done).toBe(0);
    expect(m.bytes_total).toBe(0);
    // The stem-split model is the manifest's second entry.
    const m2 = s.models[1];
    expect(m2.name).toBe("htdemucs");
    expect(m2.ready).toBe(false);
    expect(m2.downloading).toBe(false);
    expect(m2.bytes_done).toBe(0);
    expect(m2.bytes_total).toBe(0);
    // One audio file under the folder; indexing waits on the model,
    // so an idle entry reports zero counts like the headless host.
    expect(s.indexing).toEqual([
      {
        folder: "/samples/drums",
        state: "idle",
        done: 0,
        total: 0,
        failed: 0,
      },
    ]);
  });

  it("download_model validates the name, then flips the model to ready", async () => {
    const t = new FakeTransport({ library: ML_LIBRARY });
    const bad = await cmd(t, "download_model", { name: "bert" });
    expect(bad.ok).toBe(false);
    if (!bad.ok) {
      expect(bad.error.code).toBe("invalid_args");
      expect(bad.error.message).toContain("clap");
    }

    const r = await cmd(t, "download_model", { name: "clap" });
    expect(r.ok).toBe(true);
    if (r.ok) {
      expect((r.value as { status: string }).status).toBe("downloading");
    }
    // A second call finds nothing left to fetch.
    const again = await cmd(t, "download_model", { name: "clap" });
    expect(again.ok).toBe(true);
    if (again.ok) {
      expect((again.value as { status: string }).status).toBe("ready");
    }

    // The fake's fetch + indexing finish inside the call.
    const s = await mlStatus(t);
    expect(s.models[0].ready).toBe(true);
    expect(s.models[0].downloading).toBe(false);
    expect(s.models[0].bytes_done).toBe(s.models[0].bytes_total);
    expect(s.indexing[0]).toMatchObject({
      folder: "/samples/drums",
      state: "ready",
      done: 1,
      total: 1,
    });
  });

  it("search_samples vibe/both error before the CLAP download, then answer in contract shape", async () => {
    const t = new FakeTransport({ library: ML_LIBRARY });
    await expect(
      t.query({
        query: "search_samples",
        args: { query: "kick", mode: "vibe" },
      }),
    ).rejects.toThrow('download_model {"name":"clap"}');
    await expect(
      t.query({
        query: "search_samples",
        args: { query: "kick", mode: "both" },
      }),
    ).rejects.toThrow('download_model {"name":"clap"}');

    await cmd(t, "download_model", { name: "clap" });

    // The fake cannot embed audio: vibe alone matches nothing but the
    // reply keeps the contract's shape.
    const vibe = (await t.query({
      query: "search_samples",
      args: { query: "kick", mode: "vibe" },
    })) as { results: unknown[]; total: number; vibe_status: string };
    expect(vibe.results).toEqual([]);
    expect(vibe.total).toBe(0);
    expect(vibe.vibe_status).toBe("ready");

    // `both` = the name results plus (here zero) vibe hits.
    const both = (await t.query({
      query: "search_samples",
      args: { query: "kick", mode: "both" },
    })) as {
      results: { name: string; source: string }[];
      total: number;
      vibe_status: string;
    };
    expect(both.vibe_status).toBe("ready");
    const names = both.results.map((r) => `${r.source}:${r.name}`);
    expect(names).toContain("kit:kick");
    expect(names).toContain("folder:deep_kick_01");

    // An unknown mode still lists the valid ones.
    await expect(
      t.query({
        query: "search_samples",
        args: { query: "kick", mode: "smell" },
      }),
    ).rejects.toThrow('"vibe"');
  });
});

interface FakeSlotReply {
  id: string;
  track: string;
  active: number;
  variants: { pattern_id: string; origin: { type: string } | null }[];
}

interface FakePatternReply {
  pattern: {
    id: string;
    name: string;
    length_ticks: number;
    notes: { key: number; start: number; len: number }[];
    origin: { type: string };
  };
}

interface FakeTrackReply {
  track: {
    id: string;
    clips: {
      type: string;
      slot?: string;
      start: number;
      len: number;
    }[];
    kind: {
      type: string;
      instrument?: {
        mode?: {
          type: string;
          pads?: { id: string; key: number; sample: string }[];
        };
      };
    };
  };
  slots: { id: string; variants: string[] }[];
}

describe("FakeTransport hum_to_notes / beatbox_to_pattern", () => {
  const addTrack = async (t: FakeTransport, preset: string) => {
    const r = await cmd(t, "add_track", {
      kind: "instrument",
      instrument_preset: preset,
    });
    if (!r.ok) throw new Error(r.error.message);
    return (r.value as { track_id: string }).track_id;
  };
  const addAudioTrack = async (t: FakeTransport) => {
    const r = await cmd(t, "add_track", { kind: "audio" });
    if (!r.ok) throw new Error(r.error.message);
    return (r.value as { track_id: string }).track_id;
  };
  const addPattern = async (t: FakeTransport, track: string) => {
    const r = await cmd(t, "create_pattern", { track });
    if (!r.ok) throw new Error(r.error.message);
    return r.value as { pattern_id: string; slot_id: string };
  };
  const getSlot = (t: FakeTransport, slot: string) =>
    t.query({ query: "get_slot", args: { slot } }) as Promise<FakeSlotReply>;
  const getPattern = (t: FakeTransport, pattern: string) =>
    t.query({
      query: "get_pattern",
      args: { pattern },
    }) as Promise<FakePatternReply>;
  const getTrack = (t: FakeTransport, track: string) =>
    t.query({
      query: "get_track",
      args: { track },
    }) as Promise<FakeTrackReply>;
  const undoLabels = (t: FakeTransport) =>
    t
      .query({ query: "undo_history", args: { limit: 5 } })
      .then((v) =>
        (v as { undo: { label: string }[] }).undo.map((e) => e.label),
      );
  interface JobStatus {
    job_id: string;
    kind: string;
    state: string;
    progress: number;
    bars_done?: number;
    bars_total?: number;
    error?: string;
    result?: { pattern_id?: string; hits?: number; labeler?: string };
  }
  const jobStatus = (t: FakeTransport, job_id: string) =>
    t.query({ query: "job_status", args: { job_id } }) as Promise<JobStatus>;
  /** A running `record_bars` take's job id — the dispatch's reply. */
  const startTake = async (
    t: FakeTransport,
    name: "hum_to_notes" | "beatbox_to_pattern",
    args: Record<string, unknown>,
  ) => {
    const r = await cmd(t, name, args);
    expect(r.ok).toBe(true);
    if (!r.ok) throw new Error(r.error.message);
    const v = r.value as { job_id: string; bars: number };
    expect(v.job_id).toMatch(/^capture-/);
    return v;
  };

  it("record_bars returns a job: one bar per poll, the poll after lands a new active alternative — one undo step", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t, "synth_basic");
    const { slot_id } = await addPattern(t, track);
    const clip = await cmd(t, "add_pattern_clip", {
      track,
      slot: slot_id,
      start: 0,
    });
    expect(clip.ok).toBe(true);

    const { job_id, bars } = await startTake(t, "hum_to_notes", {
      track,
      record_bars: 4,
    });
    expect(bars).toBe(4);
    // The dispatch only started the job — nothing landed yet.
    expect((await getSlot(t, slot_id)).variants).toHaveLength(1);

    // One bar per poll; the take is still running on the last bar.
    for (let i = 1; i <= 4; i++) {
      const st = await jobStatus(t, job_id);
      expect(st).toMatchObject({
        job_id,
        kind: "hum_to_notes",
        state: "running",
        bars_done: i,
        bars_total: 4,
      });
    }
    // The poll after the last bar runs the model and lands the take.
    const done = await jobStatus(t, job_id);
    expect(done.state).toBe("done");
    expect(done.bars_done).toBe(4);
    const pid = done.result?.pattern_id as string;
    expect(typeof pid).toBe("string");

    const slot = await getSlot(t, slot_id);
    expect(slot.variants).toHaveLength(2);
    expect(slot.active).toBe(1);
    expect(slot.variants[1].pattern_id).toBe(pid);
    expect(slot.variants[1].origin).toEqual({ type: "hum" });

    // The stand-in take: C4 E4 G4 C5 quarter notes in bar 1.
    const { pattern } = await getPattern(t, pid);
    expect(pattern.name).toBe("Hum 1");
    expect(pattern.length_ticks).toBe(3840);
    expect(pattern.notes.map((n) => [n.key, n.start, n.len])).toEqual([
      [60, 0, 960],
      [64, 960, 960],
      [67, 1920, 960],
      [72, 2880, 960],
    ]);

    expect((await undoLabels(t))[0]).toBe("Hum to notes");
    const u = await cmd(t, "undo", {});
    expect(u.ok).toBe(true);
    expect((await getSlot(t, slot_id)).variants).toHaveLength(1);
  });

  it("a track with no clip gets a fresh slot plus a pattern clip at tick 0", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t, "synth_basic");
    await addPattern(t, track); // a slot exists but nothing is on the timeline

    const { job_id } = await startTake(t, "hum_to_notes", {
      track,
      record_bars: 2,
    });
    // bars 1, 2, then the landing poll.
    await jobStatus(t, job_id);
    await jobStatus(t, job_id);
    const done = await jobStatus(t, job_id);
    expect(done.state).toBe("done");
    const pid = done.result?.pattern_id as string;

    const { track: tr, slots } = await getTrack(t, track);
    expect(slots).toHaveLength(2);
    const fresh = slots.find(
      (s) => s.variants.length === 1 && s.variants[0] === pid,
    );
    expect(fresh).toBeDefined();
    expect(tr.clips).toHaveLength(1);
    expect(tr.clips[0]).toMatchObject({
      type: "pattern_clip",
      slot: fresh!.id,
      start: 0,
      len: 3840,
    });
    expect((await undoLabels(t))[0]).toBe("Hum to notes");
  });

  it("the audio|record_bars source check mirrors core: exactly one, bars 1–16, known audio id", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t, "synth_basic");

    // Neither: names both spellings of the source.
    const neither = await cmd(t, "hum_to_notes", { track });
    expect(neither.ok).toBe(false);
    if (!neither.ok) {
      expect(neither.error.message).toContain(
        "needs one of `audio` (an id from get_context → project.audio) or `record_bars`",
      );
    }
    // Both: says to drop one.
    const both = await cmd(t, "hum_to_notes", {
      track,
      audio: "a1",
      record_bars: 4,
    });
    expect(both.ok).toBe(false);
    if (!both.ok) {
      expect(both.error.message).toContain(
        "takes exactly one of `audio` or `record_bars`, not both",
      );
    }
    // Out-of-range and non-integer bars name the 1–16 bound — and the
    // source check runs before the track check, like validate_*.
    for (const bars of [0, 17, 2.5]) {
      const r = await cmd(t, "beatbox_to_pattern", {
        track: "nope",
        record_bars: bars,
      });
      expect(r.ok).toBe(false);
      if (!r.ok) {
        expect(r.error.message).toContain(
          "record_bars must be between 1 and 16",
        );
      }
    }
    // An unknown audio id lists the imported ones.
    const audio = t.seedAudio({
      name: "take.wav",
      sample_rate: 44100,
      channels: 1,
      frames: 44100,
    });
    const unknown = await cmd(t, "hum_to_notes", {
      track,
      audio: "nope",
    });
    expect(unknown.ok).toBe(false);
    if (!unknown.ok) {
      expect(unknown.error.message).toContain("unknown audio");
      expect(unknown.error.message).toContain(audio);
    }
    // A known audio id is a valid source.
    const ok = await cmd(t, "hum_to_notes", { track, audio });
    expect(ok.ok).toBe(true);
  });

  it("track-kind errors name the right track ids: melodic for hum, kit for beatbox", async () => {
    const t = new FakeTransport();
    const synth = await addTrack(t, "synth_basic");
    const kit = await addTrack(t, "starter_kit");
    const audio = await addAudioTrack(t);

    const humKit = await cmd(t, "hum_to_notes", {
      track: kit,
      record_bars: 4,
    });
    expect(humKit.ok).toBe(false);
    if (!humKit.ok) {
      expect(humKit.error.message).toContain(
        "hum_to_notes works on melodic instrument tracks (synth, melodic sampler, slicer)",
      );
      expect(humKit.error.message).toContain(`${synth} ("Synth", synth)`);
    }
    const humAudio = await cmd(t, "hum_to_notes", {
      track: audio,
      record_bars: 4,
    });
    expect(humAudio.ok).toBe(false);
    if (!humAudio.ok) {
      expect(humAudio.error.message).toContain("an audio track");
      expect(humAudio.error.message).toContain(`${synth} ("Synth", synth)`);
    }
    const humUnknown = await cmd(t, "hum_to_notes", {
      track: "nope",
      record_bars: 4,
    });
    expect(humUnknown.ok).toBe(false);
    if (!humUnknown.ok) {
      expect(humUnknown.error.message).toContain("unknown track");
    }

    const boxSynth = await cmd(t, "beatbox_to_pattern", {
      track: synth,
      record_bars: 4,
    });
    expect(boxSynth.ok).toBe(false);
    if (!boxSynth.ok) {
      expect(boxSynth.error.message).toContain(
        "beatbox_to_pattern works on kit tracks",
      );
      expect(boxSynth.error.message).toContain(`${kit} ("Drums")`);
    }
    const boxAudio = await cmd(t, "beatbox_to_pattern", {
      track: audio,
      record_bars: 4,
    });
    expect(boxAudio.ok).toBe(false);
    if (!boxAudio.ok) {
      expect(boxAudio.error.message).toContain("an audio track");
      expect(boxAudio.error.message).toContain(`${kit} ("Drums")`);
    }
    const boxUnknown = await cmd(t, "beatbox_to_pattern", {
      track: "nope",
      record_bars: 4,
    });
    expect(boxUnknown.ok).toBe(false);
    if (!boxUnknown.ok) {
      expect(boxUnknown.error.message).toContain("unknown track");
    }
  });

  it("beatbox_to_pattern maps hits onto the kit's pads and lands one-step notes on the grid", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t, "starter_kit");
    const { slot_id } = await addPattern(t, track);
    await cmd(t, "add_pattern_clip", { track, slot: slot_id, start: 0 });

    const { job_id } = await startTake(t, "beatbox_to_pattern", {
      track,
      record_bars: 1,
    });
    // One bar, then the landing poll — its result counts the hits and
    // names the labeler.
    const running = await jobStatus(t, job_id);
    expect(running).toMatchObject({
      kind: "beatbox_to_pattern",
      state: "running",
      bars_done: 1,
      bars_total: 1,
    });
    const done = await jobStatus(t, job_id);
    expect(done.state).toBe("done");
    const pid = done.result?.pattern_id as string;
    expect(done.result?.hits).toBe(12);
    expect(done.result?.labeler).toBe("clap+spectral");

    const slot = await getSlot(t, slot_id);
    expect(slot.active).toBe(1);
    expect(slot.variants[1].pattern_id).toBe(pid);
    expect(slot.variants[1].origin).toEqual({ type: "beatbox" });

    // Kick on beats 1+3 (key 36), snare on 2+4 (38), hat on every
    // 8th (42) — one-step notes sorted by (start, key).
    const { pattern } = await getPattern(t, pid);
    expect(pattern.name).toBe("Beatbox 1");
    expect(pattern.notes.map((n) => [n.key, n.start, n.len])).toEqual([
      [36, 0, 240],
      [42, 0, 240],
      [42, 480, 240],
      [38, 960, 240],
      [42, 960, 240],
      [42, 1440, 240],
      [36, 1920, 240],
      [42, 1920, 240],
      [42, 2400, 240],
      [38, 2880, 240],
      [42, 2880, 240],
      [42, 3360, 240],
    ]);
    expect((await undoLabels(t))[0]).toBe("Beatbox to pattern");
  });

  it("a kit missing a pad family errors listing its pads before any write", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t, "starter_kit");
    const { slot_id } = await addPattern(t, track);
    await cmd(t, "add_pattern_clip", { track, slot: slot_id, start: 0 });
    // Remove both hat pads so the "hat" label has no mapping.
    const { track: tr } = await getTrack(t, track);
    const hats =
      tr.kind.instrument?.mode?.type === "kit"
        ? (tr.kind.instrument.mode.pads ?? []).filter((p) =>
            p.sample.startsWith("kit:hat"),
          )
        : [];
    expect(hats).toHaveLength(2);
    for (const p of hats) {
      const rm = await cmd(t, "remove_pad", { track, pad: p.id });
      expect(rm.ok).toBe(true);
    }

    const r = await cmd(t, "beatbox_to_pattern", {
      track,
      record_bars: 4,
    });
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(r.error.message).toContain('has no pad for beatbox label "hat"');
      expect(r.error.message).toContain("Pads on this kit:");
    }
    // Nothing landed: the slot still has its single variant.
    expect((await getSlot(t, slot_id)).variants).toHaveLength(1);
  });

  it("cancel_job stops a running take — nothing lands, no undo step", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t, "synth_basic");
    const { slot_id } = await addPattern(t, track);
    await cmd(t, "add_pattern_clip", { track, slot: slot_id, start: 0 });
    const undoBefore = (await undoLabels(t)).length;

    const { job_id } = await startTake(t, "hum_to_notes", {
      track,
      record_bars: 8,
    });
    const running = await jobStatus(t, job_id);
    expect(running.state).toBe("running");
    expect(running.bars_done).toBe(1);

    const c = await cmd(t, "cancel_job", { job_id });
    expect(c).toEqual({
      ok: true,
      value: { job_id, state: "cancelled" },
      changed: false,
    });
    // The cancelled record is what job_status keeps reporting.
    const st = await jobStatus(t, job_id);
    expect(st.state).toBe("cancelled");
    expect(st.bars_done).toBe(1);
    // The slot and the undo stack are untouched.
    expect((await getSlot(t, slot_id)).variants).toHaveLength(1);
    expect((await undoLabels(t)).length).toBe(undoBefore);
  });

  it("transport stop cancels a running take like cancel_job", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t, "starter_kit");
    const { slot_id } = await addPattern(t, track);
    await cmd(t, "add_pattern_clip", { track, slot: slot_id, start: 0 });

    const { job_id } = await startTake(t, "beatbox_to_pattern", {
      track,
      record_bars: 4,
    });
    await jobStatus(t, job_id);
    const s = await cmd(t, "stop", {});
    expect(s.ok).toBe(true);
    expect((await jobStatus(t, job_id)).state).toBe("cancelled");
    expect((await getSlot(t, slot_id)).variants).toHaveLength(1);
  });

  it("a second take and start_recording are refused while a take runs", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t, "synth_basic");
    const kit = await addTrack(t, "starter_kit");
    const { job_id } = await startTake(t, "hum_to_notes", {
      track,
      record_bars: 4,
    });

    const second = await cmd(t, "beatbox_to_pattern", {
      track: kit,
      record_bars: 2,
    });
    expect(second.ok).toBe(false);
    if (!second.ok) {
      expect(second.error.code).toBe("recording_in_progress");
      expect(second.error.message).toContain(job_id);
    }
    const sameTrack = await cmd(t, "hum_to_notes", {
      track,
      record_bars: 2,
    });
    expect(sameTrack.ok).toBe(false);
    const rec = await cmd(t, "start_recording", {});
    expect(rec.ok).toBe(false);
    if (!rec.ok) {
      expect(rec.error.code).toBe("recording_in_progress");
      expect(rec.error.message).toContain(job_id);
    }

    // After the take is cancelled both commands work again.
    await cmd(t, "cancel_job", { job_id });
    const retry = await cmd(t, "hum_to_notes", { track, record_bars: 1 });
    expect(retry.ok).toBe(true);
  });

  it("a doc swap ends a running take with error — the parked record is what job_status reports", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t, "synth_basic");
    const { job_id } = await startTake(t, "hum_to_notes", {
      track,
      record_bars: 8,
    });
    const br = await cmd(t, "create_branch", { name: "alt" });
    expect(br.ok).toBe(true);
    const branch = (br as { value?: { branch_id?: string } }).value
      ?.branch_id as string;
    const sw = await cmd(t, "switch_branch", { branch });
    expect(sw.ok).toBe(true);
    // The take belonged to the project it armed on — the swap ends it
    // with error and job_status keeps reporting the parked record.
    const st = await jobStatus(t, job_id);
    expect(st.state).toBe("error");
    expect(st.error).toContain("the project changed");

    const { job_id: job2 } = await startTake(t, "hum_to_notes", {
      track,
      record_bars: 4,
    });
    const np = await cmd(t, "new_project", {});
    expect(np.ok).toBe(true);
    // Same ending through new_project: error, never landed.
    const st2 = await jobStatus(t, job2);
    expect(st2.state).toBe("error");
    await expect(jobStatus(t, "nope")).rejects.toThrow(/unknown job/);
  });

  it("a take rolls the transport and hands it back when it ends", async () => {
    const t = new FakeTransport();
    const track = await addTrack(t, "synth_basic");
    const { slot_id } = await addPattern(t, track);
    await cmd(t, "add_pattern_clip", { track, slot: slot_id, start: 0 });
    const transport = () =>
      t.query({ query: "get_transport", args: {} }) as Promise<{
        playing: boolean;
      }>;

    // Armed from stopped, the take plays; the landing hands the
    // transport back stopped + rewound.
    const { job_id } = await startTake(t, "hum_to_notes", {
      track,
      record_bars: 1,
    });
    expect((await transport()).playing).toBe(true);
    await jobStatus(t, job_id); // bar 1
    expect((await jobStatus(t, job_id)).state).toBe("done");
    expect((await transport()).playing).toBe(false);

    // Armed mid-play, the take leaves the transport alone: cancel it
    // and playback still rolls.
    await cmd(t, "play", {});
    const { job_id: job2 } = await startTake(t, "hum_to_notes", {
      track,
      record_bars: 8,
    });
    await jobStatus(t, job2);
    await cmd(t, "cancel_job", { job_id: job2 });
    expect((await transport()).playing).toBe(true);
    await cmd(t, "stop", {});
  });
});

describe("FakeTransport taste", () => {
  interface TasteReply {
    active: {
      id: string;
      name: string;
      stats: Record<string, unknown>;
      notes: string[];
    };
    profiles: { id: string; name: string }[];
  }
  const getTaste = (t: FakeTransport) =>
    t.query({ query: "get_taste", args: {} }) as Promise<TasteReply>;

  it("add_taste_note appends to the active profile and get_taste shows it", async () => {
    const t = new FakeTransport();
    const r = await cmd(t, "add_taste_note", { text: " hats ~60% velocity " });
    expect(r).toEqual({ ok: true, value: { index: 0 }, changed: false });

    const taste = await getTaste(t);
    expect(taste.active.id).toBe("tp-fake-default");
    expect(taste.active.name).toBe("My taste");
    expect(taste.active.notes).toEqual(["hats ~60% velocity"]);
    expect(taste.profiles).toEqual([
      { id: "tp-fake-default", name: "My taste" },
    ]);
    // Stats arrive in the wire shape with sound_centroids summarized.
    expect(taste.active.stats.swing).toEqual({ n: 0, mean: 0 });
    // No undo entry — taste is app data, not project data.
    expect((await getContext(t)).can_undo).toBe(false);

    // Over-long or empty text names the 1–280 bound (after trimming).
    for (const text of ["   ", "x".repeat(281)]) {
      const bad = await cmd(t, "add_taste_note", { text });
      expect(bad.ok).toBe(false);
      if (!bad.ok) {
        expect(bad.error.code).toBe("invalid_args");
        expect(bad.error.message).toMatch(/1–280/);
      }
    }
  });

  it("remove_taste_note with a bad index lists the valid indices and notes", async () => {
    const t = new FakeTransport();
    await cmd(t, "add_taste_note", { text: "likes swung 16ths" });
    const bad = await cmd(t, "remove_taste_note", { index: 5 });
    expect(bad.ok).toBe(false);
    if (!bad.ok) {
      expect(bad.error.code).toBe("invalid_args");
      expect(bad.error.message).toContain("0..0");
      expect(bad.error.message).toContain("likes swung 16ths");
    }
    const r = await cmd(t, "remove_taste_note", { index: 0 });
    expect(r).toEqual({
      ok: true,
      value: { index: 0, count: 0 },
      changed: false,
    });
    expect((await getTaste(t)).active.notes).toEqual([]);
  });

  it("edit_taste_note replaces the note in place, with add/remove's errors", async () => {
    const t = new FakeTransport();
    await cmd(t, "add_taste_note", { text: "hats ~60% velocity" });
    await cmd(t, "add_taste_note", { text: "soft kick" });

    // Trimming like add_taste_note; the other note stays put.
    const r = await cmd(t, "edit_taste_note", {
      index: 1,
      text: "  dry kick  ",
    });
    expect(r).toEqual({
      ok: true,
      value: { index: 1, text: "dry kick" },
      changed: false,
    });
    expect((await getTaste(t)).active.notes).toEqual([
      "hats ~60% velocity",
      "dry kick",
    ]);

    // A bad index reuses remove's out-of-range text, listing notes.
    const bad = await cmd(t, "edit_taste_note", { index: 5, text: "x" });
    expect(bad.ok).toBe(false);
    if (!bad.ok) {
      expect(bad.error.code).toBe("invalid_args");
      expect(bad.error.message).toContain("0..1");
      expect(bad.error.message).toContain("hats ~60% velocity");
    }

    // Empty or over-long text reuses add's 1–280 bound.
    for (const text of ["   ", "x".repeat(281)]) {
      const badText = await cmd(t, "edit_taste_note", { index: 0, text });
      expect(badText.ok).toBe(false);
      if (!badText.ok) {
        expect(badText.error.code).toBe("invalid_args");
        expect(badText.error.message).toMatch(/1–280/);
      }
    }
    expect((await getTaste(t)).active.notes).toEqual([
      "hats ~60% velocity",
      "dry kick",
    ]);
    // Taste is app data: still no undo entry.
    expect((await getContext(t)).can_undo).toBe(false);
  });

  it("export → import → set_active_taste: get_taste reports the imported profile", async () => {
    const t = new FakeTransport();
    await cmd(t, "add_taste_note", { text: "hats ~60% velocity" });
    const ex = await cmd(t, "export_taste", { path: "/fake/my.taste" });
    expect(ex).toEqual({
      ok: true,
      value: { path: "/fake/my.taste", profile_id: "tp-fake-default" },
      changed: false,
    });

    // The exported id is already taken → the import gets a fresh one,
    // and the profile is NOT activated on import.
    const im = await cmd(t, "import_taste", { path: "/fake/my.taste" });
    if (!im.ok) throw new Error(im.error.message);
    const pid = im.value as { profile_id: string; name: string };
    expect(pid.profile_id).not.toBe("tp-fake-default");
    expect(pid.profile_id.startsWith("tp")).toBe(true);
    expect(pid.name).toBe("My taste");
    expect((await getTaste(t)).active.id).toBe("tp-fake-default");

    const act = await cmd(t, "set_active_taste", {
      profile_id: pid.profile_id,
    });
    expect(act).toEqual({
      ok: true,
      value: { profile_id: pid.profile_id, name: "My taste" },
      changed: false,
    });
    const taste = await getTaste(t);
    expect(taste.active.id).toBe(pid.profile_id);
    expect(taste.active.notes).toEqual(["hats ~60% velocity"]);
    expect(taste.profiles).toHaveLength(2);
    // Still no undo entry after the whole taste flow.
    expect((await getContext(t)).can_undo).toBe(false);

    // An unknown profile id lists the valid ids with names.
    const nope = await cmd(t, "set_active_taste", { profile_id: "tp-nope" });
    expect(nope.ok).toBe(false);
    if (!nope.ok) {
      expect(nope.error.message).toContain("tp-nope");
      expect(nope.error.message).toContain("tp-fake-default");
      expect(nope.error.message).toContain(pid.profile_id);
    }

    // A path not ending in .taste errors with a fixed example.
    const badPath = await cmd(t, "export_taste", { path: "/fake/my.json" });
    expect(badPath.ok).toBe(false);
    if (!badPath.ok) expect(badPath.error.message).toContain(".taste");

    // An unknown import path errors invalid_args like core.
    const noFile = await cmd(t, "import_taste", {
      path: "/fake/missing.taste",
    });
    expect(noFile.ok).toBe(false);
    if (!noFile.ok) expect(noFile.error.message).toContain("missing.taste");
  });

  it("export_taste redacts paths and file names in notes ([file])", async () => {
    const t = new FakeTransport();
    await cmd(t, "add_taste_note", {
      text: "hats from /home/ada/kick.wav and loop.mp3, keep 3.14",
    });
    const ex = await cmd(t, "export_taste", { path: "/fake/redact.taste" });
    expect(ex.ok).toBe(true);
    const file = t.fakeTasteFiles.get("/fake/redact.taste")!;
    expect(file).toContain("[file]");
    expect(file).not.toContain("/home/ada");
    expect(file).not.toContain("kick.wav");
    expect(file).not.toContain("loop.mp3");
    expect(file).toContain("3.14");
    // The stored profile keeps the full note text — redaction is
    // export-only.
    expect((await getTaste(t)).active.notes[0]).toContain("/home/ada/kick.wav");
    // The redacted file imports cleanly.
    const im = await cmd(t, "import_taste", { path: "/fake/redact.taste" });
    expect(im.ok).toBe(true);
  });
});

interface ScaleNotesReply {
  root: string;
  scale: string;
  notes: { key: number; name: string }[];
  keys: number[];
}

const scaleNotes = (t: FakeTransport, args: Record<string, unknown>) =>
  t.query({ query: "scale_notes", args }) as Promise<ScaleNotesReply>;

const noteNames = (r: ScaleNotesReply) => r.notes.map((n) => n.name);

describe("FakeTransport scale_notes", () => {
  it("scale_notes spells in the key's accidentals", async () => {
    const t = new FakeTransport();

    // The default project key is C minor — flats, not D#/G#/A#.
    const cMinor = await scaleNotes(t, { low: 60, high: 71 });
    expect(cMinor.root).toBe("C");
    expect(cMinor.scale).toBe("minor");
    expect(noteNames(cMinor)).toEqual([
      "C4",
      "D4",
      "Eb4",
      "F4",
      "G4",
      "Ab4",
      "Bb4",
    ]);
    // keys = the notes' keys, in order.
    expect(cMinor.keys).toEqual(cMinor.notes.map((n) => n.key));
    expect(cMinor.keys).toEqual([60, 62, 63, 65, 67, 68, 70]);

    // Sharp keys spell sharp.
    const eMajor = await scaleNotes(t, {
      root: "E",
      scale: "major",
      low: 64,
      high: 75,
    });
    expect(eMajor.root).toBe("E");
    expect(noteNames(eMajor)).toEqual([
      "E4",
      "F#4",
      "G#4",
      "A4",
      "B4",
      "C#5",
      "D#5",
    ]);

    // Natural roots can still be flat keys: F major has Bb.
    const fMajor = await scaleNotes(t, {
      root: "F",
      scale: "major",
      low: 65,
      high: 76,
    });
    expect(noteNames(fMajor)).toEqual([
      "F4",
      "G4",
      "A4",
      "Bb4",
      "C5",
      "D5",
      "E5",
    ]);

    // A root arg written flat keeps that spelling.
    const ebMajor = await scaleNotes(t, {
      root: "Eb",
      scale: "major",
      low: 63,
      high: 74,
    });
    expect(ebMajor.root).toBe("Eb");
    expect(noteNames(ebMajor)).toEqual([
      "Eb4",
      "F4",
      "G4",
      "Ab4",
      "Bb4",
      "C5",
      "D5",
    ]);

    // A stored/written sharp root still picks the flat spelling when it
    // has fewer accidentals: D# major answers as Eb major.
    const dSharp = await scaleNotes(t, {
      root: "D#",
      scale: "major",
      low: 63,
      high: 74,
    });
    expect(dSharp.root).toBe("Eb");
    expect(noteNames(dSharp)).toEqual(noteNames(ebMajor));

    // Bb written flat stays flat even though Bb major has only two.
    const bbMajor = await scaleNotes(t, {
      root: "Bb",
      scale: "major",
      low: 70,
      high: 81,
    });
    expect(bbMajor.root).toBe("Bb");
    expect(noteNames(bbMajor)).toEqual([
      "Bb4",
      "C5",
      "D5",
      "Eb5",
      "F5",
      "G5",
      "A5",
    ]);

    // Short scales take the parent's accidental type: C blues follows
    // C minor (flat) so its tritone is Gb, not F#.
    const cBlues = await scaleNotes(t, {
      root: "C",
      scale: "blues",
      low: 60,
      high: 71,
    });
    expect(noteNames(cBlues)).toEqual(["C4", "Eb4", "F4", "Gb4", "G4", "Bb4"]);

    // F minor pentatonic follows F minor — flats.
    const fPent = await scaleNotes(t, {
      root: "F",
      scale: "minor_pentatonic",
      low: 65,
      high: 76,
    });
    expect(noteNames(fPent)).toEqual(["F4", "Ab4", "Bb4", "C5", "Eb5"]);

    // E major pentatonic follows E major — sharps.
    const ePent = await scaleNotes(t, {
      root: "E",
      scale: "major_pentatonic",
      low: 64,
      high: 75,
    });
    expect(noteNames(ePent)).toEqual(["E4", "F#4", "G#4", "B4", "C#5"]);

    // Chromatic is sharps unless the root arg was written flat.
    const chromSharp = await scaleNotes(t, {
      root: "C",
      scale: "chromatic",
      low: 60,
      high: 63,
    });
    expect(noteNames(chromSharp)).toEqual(["C4", "C#4", "D4", "D#4"]);
    const chromFlat = await scaleNotes(t, {
      root: "Db",
      scale: "chromatic",
      low: 60,
      high: 63,
    });
    expect(chromFlat.root).toBe("Db");
    expect(noteNames(chromFlat)).toEqual(["C4", "Db4", "D4", "Eb4"]);
  });
});

describe("FakeTransport multiplayer (M15)", () => {
  const peers = (t: FakeTransport) =>
    t.query({ query: "list_peers", args: {} }) as Promise<{
      peers: {
        peer: string;
        name: string | null;
        connected: boolean;
        presence: {
          view: unknown;
          target: unknown;
          selection: unknown;
          playing: boolean;
          agent_busy: boolean;
        } | null;
      }[];
      display_name: string | null;
      hosting: boolean;
      joined: boolean;
      following: string | null;
      recent_edits: unknown[];
    }>;

  it("create_invite mints a rdaw1 ticket and list_peers reports hosting", async () => {
    const t = new FakeTransport();
    const r = await cmd(t, "create_invite", {});
    expect(r).toEqual({
      ok: true,
      value: { ticket: expect.stringMatching(/^rdaw1fake/) },
      changed: false,
    });
    expect(await peers(t)).toEqual({
      peers: [],
      display_name: null,
      hosting: true,
      joined: false,
      following: null,
      recent_edits: [],
    });
    // A second mint is a different ticket (net rotates the secret).
    const again = await cmd(t, "create_invite", {});
    expect(again.ok).toBe(true);
    if (r.ok && again.ok) {
      const a = r.value as { ticket: string };
      const b = again.value as { ticket: string };
      expect(b.ticket).not.toBe(a.ticket);
    }
  });

  it("join rejects a garbage ticket with invalid_ticket and stays offline", async () => {
    const t = new FakeTransport();
    for (const ticket of ["garbage", "", "rdaw1", "rdaw1not b64!!"]) {
      const r = await cmd(t, "join", { ticket });
      expect(r.ok).toBe(false);
      if (!r.ok) expect(r.error.code).toBe("invalid_ticket");
    }
    expect(await peers(t)).toEqual({
      peers: [],
      display_name: null,
      hosting: false,
      joined: false,
      following: null,
      recent_edits: [],
    });
  });

  it("join accepts a rdaw1 ticket, swaps in an empty doc and reports joined", async () => {
    const t = new FakeTransport();
    // The live project is REPLACED by the host's — seed a track first
    // so the swap is observable.
    await cmd(t, "add_track", { kind: "audio" });
    const r = await cmd(t, "join", { ticket: "rdaw1fake00000001" });
    expect(r).toEqual({
      ok: true,
      value: { joined: true, peer: expect.any(String), syncing: true },
      changed: true,
    });
    expect(await peers(t)).toEqual({
      peers: [],
      display_name: null,
      hosting: false,
      joined: true,
      following: null,
      recent_edits: [],
    });
    // reset_for_join's bare doc: no tracks, no stock mixer, no undo.
    const ctx = (await t.query({ query: "get_context", args: {} })) as {
      project: { tracks: unknown[]; returns: unknown[] };
      can_undo: boolean;
    };
    expect(ctx.project.tracks).toEqual([]);
    expect(ctx.project.returns).toEqual([]);
    expect(ctx.can_undo).toBe(false);
  });

  it("leave with no session errors not_joined; after create_invite it ends hosting", async () => {
    const t = new FakeTransport();
    const offline = await cmd(t, "leave", {});
    expect(offline.ok).toBe(false);
    if (!offline.ok) expect(offline.error.code).toBe("not_joined");

    await cmd(t, "create_invite", {});
    const left = await cmd(t, "leave", {});
    expect(left).toEqual({
      ok: true,
      value: { left: true },
      changed: false,
    });
    expect(await peers(t)).toEqual({
      peers: [],
      display_name: null,
      hosting: false,
      joined: false,
      following: null,
      recent_edits: [],
    });
  });

  it("revoke_invites errors not_hosting until create_invite ran, then returns revoked", async () => {
    const t = new FakeTransport();
    const cold = await cmd(t, "revoke_invites", {});
    expect(cold.ok).toBe(false);
    if (!cold.ok) expect(cold.error.code).toBe("not_hosting");

    await cmd(t, "create_invite", {});
    const r = await cmd(t, "revoke_invites", {});
    expect(r).toEqual({
      ok: true,
      value: { revoked: true },
      changed: false,
    });
    // Tickets die but the hosting session itself stays up.
    expect((await peers(t)).hosting).toBe(true);
  });

  it("join while hosting errors already_hosting; create_invite while joined errors already_joined; new_project ends the session", async () => {
    const t = new FakeTransport();
    await cmd(t, "create_invite", {});
    const hosted = await cmd(t, "join", { ticket: "rdaw1fake00000002" });
    expect(hosted.ok).toBe(false);
    if (!hosted.ok) expect(hosted.error.code).toBe("already_hosting");

    // A project swap severs the sync links, like headless's
    // end_sessions — hosting stops with the old doc.
    await cmd(t, "new_project", {});
    expect(await peers(t)).toEqual({
      peers: [],
      display_name: null,
      hosting: false,
      joined: false,
      following: null,
      recent_edits: [],
    });

    const joined = await cmd(t, "join", { ticket: "rdaw1fake00000003" });
    expect(joined.ok).toBe(true);
    const invite = await cmd(t, "create_invite", {});
    expect(invite.ok).toBe(false);
    if (!invite.ok) expect(invite.error.code).toBe("already_joined");
  });

  it("follow_peer outside a session errors not_in_session", async () => {
    const t = new FakeTransport();
    for (const peer of [null, "somebody"]) {
      const r = await cmd(t, "follow_peer", { peer });
      expect(r.ok).toBe(false);
      if (!r.ok) {
        expect(r.error.code).toBe("not_in_session");
        expect(r.error.message).toBe(
          "not in a multiplayer session — create_invite or join first",
        );
      }
    }
  });

  it("follow_peer with null inside a session unfollows and succeeds", async () => {
    const t = new FakeTransport();
    await cmd(t, "create_invite", {});
    const r = await cmd(t, "follow_peer", { peer: null });
    expect(r).toEqual({
      ok: true,
      value: { following: null },
      changed: false,
    });
    // Runtime only: not undoable, no doc write.
    expect((await getContext(t)).can_undo).toBe(false);
  });

  it("follow_peer to an unknown peer errors and lists the connected peers", async () => {
    const t = new FakeTransport();
    await cmd(t, "join", { ticket: "rdaw1fake00000001" });
    const r = await cmd(t, "follow_peer", { peer: "somebody" });
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(r.error.code).toBe("invalid_args");
      // The fake has no wire, so the connected-peers list is "none".
      expect(r.error.message).toBe(
        'unknown peer "somebody". Connected peers: none',
      );
    }
  });

  it("list_peers reports following (null in the fake) and the session flags", async () => {
    const t = new FakeTransport();
    expect((await peers(t)).following).toBeNull();
    await cmd(t, "create_invite", {});
    await cmd(t, "follow_peer", { peer: null });
    expect(await peers(t)).toEqual({
      peers: [],
      display_name: null,
      hosting: true,
      joined: false,
      following: null,
      recent_edits: [],
    });
    // leave ends the session and clears the follow pick.
    await cmd(t, "leave", {});
    expect(await peers(t)).toEqual({
      peers: [],
      display_name: null,
      hosting: false,
      joined: false,
      following: null,
      recent_edits: [],
    });
  });

  it("set_display_name validates like core and list_peers reports it back", async () => {
    const t = new FakeTransport();
    // Trims and stores; the reply and list_peers both carry it.
    const r = await cmd(t, "set_display_name", { name: "  Sam  " });
    expect(r).toEqual({
      ok: true,
      value: { display_name: "Sam" },
      changed: false,
    });
    expect((await peers(t)).display_name).toBe("Sam");

    // Core's rules: control characters and >32 chars are invalid_args.
    const ctrl = await cmd(t, "set_display_name", { name: "a\nb" });
    expect(ctrl.ok).toBe(false);
    if (!ctrl.ok) {
      expect(ctrl.error.code).toBe("invalid_args");
      expect(ctrl.error.message).toBe(
        'name must not contain control characters (newlines, tabs) — pass a single-line name. Example: {"name":"Sam"}',
      );
    }
    const long = await cmd(t, "set_display_name", {
      name: "x".repeat(33),
    });
    expect(long.ok).toBe(false);
    if (!long.ok) {
      expect(long.error.code).toBe("invalid_args");
      expect(long.error.message).toBe(
        'name is 33 characters; the limit is 32 — pass a shorter name. Example: {"name":"Sam"}',
      );
    }
    // Exactly 32 chars passes; a non-string arg is invalid_args (the
    // drift guard fires {} at every tool).
    expect(
      (await cmd(t, "set_display_name", { name: "y".repeat(32) })).ok,
    ).toBe(true);
    const bad = await cmd(t, "set_display_name", {});
    expect(bad.ok).toBe(false);
    if (!bad.ok) expect(bad.error.code).toBe("invalid_args");

    // Empty clears it — and the rejections never touched the stored
    // name: "y…" is still what list_peers reports until the clear.
    expect((await peers(t)).display_name).toBe("y".repeat(32));
    const clear = await cmd(t, "set_display_name", { name: "" });
    expect(clear).toEqual({
      ok: true,
      value: { display_name: null },
      changed: false,
    });
    expect((await peers(t)).display_name).toBeNull();
    // Runtime only: nothing here was undoable.
    expect((await getContext(t)).can_undo).toBe(false);
  });
});
