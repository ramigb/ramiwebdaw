/**
 * "Split stems" on audio clips (docs/product.md §6.16): a toolbar
 * button for exactly one selected audio clip and a right-click clip
 * menu both dispatch ONE `split_stems` on the clip's audio; the
 * docked toolbar row polls `job_status` (~500 ms) for progress,
 * Cancel sends ONE `cancel_job`, and a model-missing error offers
 * ONE `download_model {"name":"htdemucs"}` with `ml_status`
 * progress — every state change through the transport, nothing
 * mutated locally.
 */
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { FakeTransport } from "./transport/fake";

afterEach(cleanup);

const BAR = 3840;

const dispatch = async (
  transport: FakeTransport,
  cmd: { cmd: string; args: Record<string, unknown> },
) => {
  const r = await transport.dispatch(
    cmd as Parameters<FakeTransport["dispatch"]>[0],
  );
  if (!r.ok) throw new Error(`seed dispatch failed: ${r.error.message}`);
  return r.value as Record<string, unknown>;
};

/** Render the app and focus the playlist through the `show` command —
 * the same path F5 takes. `vi.waitFor` (not the testing-library one)
 * so the fake-timer stories keep working. */
const renderPlaylist = async (transport: FakeTransport) => {
  const utils = render(() => <App transport={transport} />);
  await dispatch(transport, { cmd: "show", args: { view: "playlist" } });
  await vi.waitFor(() => utils.getByTestId("playlist"));
  return utils;
};

/** An audio track with one audio clip on a seeded file (the fake's
 * htdemucs download is NOT run — callers that split do it). */
const seedAudioClip = async (transport: FakeTransport) => {
  const { track_id } = await dispatch(transport, {
    cmd: "add_track",
    args: { kind: "audio" },
  });
  const audio = transport.seedAudio({
    name: "amen.wav",
    sample_rate: 44100,
    channels: 2,
    frames: 44100,
  });
  const clip = (
    await dispatch(transport, {
      cmd: "add_audio_clip",
      args: { track: track_id, audio, start: 0, len: 2 * BAR },
    })
  ).clip_id as string;
  return { track: track_id as string, audio, clip };
};

/** A track with one pattern clip. */
const seedPatternClip = async (transport: FakeTransport) => {
  const { track_id } = await dispatch(transport, {
    cmd: "add_track",
    args: { kind: "instrument" },
  });
  const { pattern_id } = await dispatch(transport, {
    cmd: "create_pattern",
    args: { track: track_id },
  });
  const clip = (
    await dispatch(transport, {
      cmd: "add_pattern_clip",
      args: { track: track_id, pattern: pattern_id, start: 0, len: BAR },
    })
  ).clip_id as string;
  return { track: track_id as string, clip };
};

/** Left-click select like the clip-gesture tests use. */
const selectClip = (
  utils: { getByTestId: (id: string) => HTMLElement },
  clip: string,
  opts: { shiftKey?: boolean } = {},
) => {
  fireEvent.mouseDown(utils.getByTestId(`playlist-clip-${clip}`), {
    clientX: 5,
    button: 0,
    shiftKey: opts.shiftKey ?? false,
  });
  fireEvent.mouseUp(window, { clientX: 5 });
};

const callsOf = (spy: { mock: { calls: unknown[][] } }, name: string) =>
  spy.mock.calls.filter(([c]) => (c as { cmd?: string }).cmd === name);

const queriesOf = (spy: { mock: { calls: unknown[][] } }, name: string) =>
  spy.mock.calls.filter(([q]) => (q as { query?: string }).query === name);

describe("playlist split stems", () => {
  it("the button shows only for exactly one selected audio clip and dispatches split_stems with its clip id (core splits just that region)", async () => {
    const transport = new FakeTransport();
    await dispatch(transport, {
      cmd: "download_model",
      args: { name: "htdemucs" },
    });
    const { clip: audioClip, audio } = await seedAudioClip(transport);
    const { clip: patternClip } = await seedPatternClip(transport);
    const utils = await renderPlaylist(transport);
    const { getByTestId, queryByTestId } = utils;

    // No selection → no button.
    expect(queryByTestId("clip-split-stems")).toBeNull();
    // A pattern clip is no stem target.
    selectClip(utils, patternClip);
    expect(queryByTestId("clip-split-stems")).toBeNull();
    // Two selected clips → hidden again.
    selectClip(utils, audioClip);
    await vi.waitFor(() => getByTestId("clip-split-stems"));
    selectClip(utils, patternClip, { shiftKey: true });
    expect(queryByTestId("clip-split-stems")).toBeNull();

    // A plain click on a clip already in the selection keeps the
    // group (that is how group drags work) — shift-click the pattern
    // clip OFF instead to return to one selected audio clip.
    selectClip(utils, patternClip, { shiftKey: true });
    const button = await vi.waitFor(() => getByTestId("clip-split-stems"));
    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.click(button);
    await vi.waitFor(() =>
      expect(callsOf(spy, "split_stems")).toEqual([
        [{ cmd: "split_stems", args: { audio: audioClip } }],
      ]),
    );
  });

  it("right-click selects an audio clip and docks the clip menu; its item dispatches the same split_stems", async () => {
    const transport = new FakeTransport();
    await dispatch(transport, {
      cmd: "download_model",
      args: { name: "htdemucs" },
    });
    const { clip: audioClip, audio } = await seedAudioClip(transport);
    const { clip: patternClip } = await seedPatternClip(transport);
    const utils = await renderPlaylist(transport);
    const { getByTestId, queryByTestId } = utils;

    // Pattern clips get no menu.
    fireEvent.contextMenu(getByTestId(`playlist-clip-${patternClip}`));
    expect(screen.queryByTestId("clip-menu")).toBeNull();

    fireEvent.contextMenu(getByTestId(`playlist-clip-${audioClip}`));
    const menu = await vi.waitFor(() => screen.getByTestId("clip-menu"));
    // The click selected the clip it opened on.
    expect(
      getByTestId(`playlist-clip-${audioClip}`).getAttribute("aria-selected"),
    ).toBe("true");

    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.click(
      menu.querySelector("[data-testid='clip-menu-split-stems']")!,
    );
    await vi.waitFor(() =>
      expect(callsOf(spy, "split_stems")).toEqual([
        [{ cmd: "split_stems", args: { audio: audioClip } }],
      ]),
    );
    // The menu closed on the pick.
    expect(screen.queryByTestId("clip-menu")).toBeNull();
  });

  it("the progress row shows the polled percentage and Cancel dispatches one cancel_job", async () => {
    vi.useFakeTimers();
    const transport = new FakeTransport();
    await dispatch(transport, {
      cmd: "download_model",
      args: { name: "htdemucs" },
    });
    const { clip } = await seedAudioClip(transport);
    const utils = await renderPlaylist(transport);
    const { getByTestId, queryByTestId } = utils;
    try {
      selectClip(utils, clip);
      const button = await vi.waitFor(() => getByTestId("clip-split-stems"));
      const querySpy = vi.spyOn(transport, "query");
      const dispatchSpy = vi.spyOn(transport, "dispatch");
      fireEvent.click(button);

      // First poll (immediate): the fake job reports 1/3 — the spy
      // counts the call before its reply lands, so the progressbar
      // readout is asserted inside the wait.
      await vi.waitFor(() =>
        expect(queriesOf(querySpy, "job_status").length).toBe(1),
      );
      await vi.waitFor(() => {
        const bar = utils.getByRole("progressbar", {
          name: "Stem split progress",
        });
        expect(bar.getAttribute("aria-valuenow")).toBe("33");
        expect(bar.textContent).toContain("33%");
      });

      // The job_id the row polls is what cancel_job must carry.
      const jobId = (
        queriesOf(querySpy, "job_status")[0][0] as {
          args: { job_id: string };
        }
      ).args.job_id;

      // Second poll: 2/3.
      await vi.advanceTimersByTimeAsync(500);
      await vi.waitFor(() =>
        expect(
          utils
            .getByRole("progressbar", {
              name: "Stem split progress",
            })
            .getAttribute("aria-valuenow"),
        ).toBe("67"),
      );

      fireEvent.click(getByTestId("stem-split-cancel"));
      await vi.waitFor(() =>
        expect(callsOf(dispatchSpy, "cancel_job")).toEqual([
          [{ cmd: "cancel_job", args: { job_id: jobId } }],
        ]),
      );

      // The next poll sees the cancelled job → the row's note shows.
      await vi.advanceTimersByTimeAsync(500);
      await vi.waitFor(() => getByTestId("stem-split-cancelled"));
      expect(queryByTestId("stem-split-progress")).toBeNull();
      // The split never reached done → no stem tracks landed.
      expect(
        utils.container.querySelectorAll("[data-testid^='playlist-lane-']"),
      ).toHaveLength(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it("polling stops after done and the landed stem tracks arrive through the mirror", async () => {
    vi.useFakeTimers();
    const transport = new FakeTransport();
    await dispatch(transport, {
      cmd: "download_model",
      args: { name: "htdemucs" },
    });
    const { clip } = await seedAudioClip(transport);
    const utils = await renderPlaylist(transport);
    const { getByTestId, queryByTestId } = utils;
    try {
      selectClip(utils, clip);
      fireEvent.click(await vi.waitFor(() => getByTestId("clip-split-stems")));
      const querySpy = vi.spyOn(transport, "query");

      // Polls 1–3: 33% → 67% → done; the row disappears and the four
      // stem tracks land through the host's doc change (mirror
      // refetches — nothing local).
      await vi.waitFor(() =>
        expect(queriesOf(querySpy, "job_status").length).toBe(1),
      );
      await vi.advanceTimersByTimeAsync(1000);
      await vi.waitFor(() =>
        expect(queryByTestId("stem-split-row")).toBeNull(),
      );
      const laneCount = () =>
        utils.container.querySelectorAll("[data-testid^='playlist-lane-']")
          .length;
      await vi.waitFor(() => expect(laneCount()).toBe(5));

      // No more polls after the terminal state.
      const calls = queriesOf(querySpy, "job_status").length;
      await vi.advanceTimersByTimeAsync(2000);
      expect(queriesOf(querySpy, "job_status").length).toBe(calls);
    } finally {
      vi.useRealTimers();
    }
  });

  it("the model-missing error offers Download stem model → one download_model, then Split stems works", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedAudioClip(transport);
    const utils = await renderPlaylist(transport);
    const { getByTestId } = utils;
    selectClip(utils, clip);
    fireEvent.click(await vi.waitFor(() => getByTestId("clip-split-stems")));

    // The failed dispatch docks its error in the row; the raw detail
    // (title tooltip) names the download_model fix, so the download
    // button shows.
    const error = await vi.waitFor(() => getByTestId("stem-split-error"));
    expect(error.title).toContain("download_model");
    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.click(getByTestId("stem-download-model"));
    await vi.waitFor(() =>
      expect(callsOf(spy, "download_model")).toEqual([
        [{ cmd: "download_model", args: { name: "htdemucs" } }],
      ]),
    );

    // ml_status reports the instant fake download as ready — the row
    // says to press Split stems again.
    await vi.waitFor(() =>
      expect(getByTestId("stem-model-progress").textContent).toContain("ready"),
    );

    // …and the retry now starts a job.
    fireEvent.click(getByTestId("clip-split-stems"));
    await vi.waitFor(() => expect(callsOf(spy, "split_stems")).toHaveLength(1));
    await vi.waitFor(() => getByTestId("stem-split-progress"));
  });
});

const tracksOf = async (t: FakeTransport) =>
  (
    (await t.query({ query: "get_context", args: {} })) as {
      project: { tracks: { id: string; clips: unknown[] }[] };
    }
  ).project.tracks;

describe("playlist transcribe to notes", () => {
  it("a first-time user selects an audio clip, presses Transcribe to notes and gets a piano track of notes in one undo step", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedAudioClip(transport);
    const utils = await renderPlaylist(transport);
    const tracksBefore = (await tracksOf(transport)).length;
    selectClip(utils, clip);
    const button = await vi.waitFor(() => utils.getByTestId("clip-transcribe"));
    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.click(button);
    await vi.waitFor(() => expect(callsOf(spy, "end_tx")).toHaveLength(1));
    const t = callsOf(spy, "transcribe_audio");
    expect(t).toHaveLength(1);
    expect((t[0][0] as { args: { source: string } }).args.source).toBe(clip);
    const tracks = await tracksOf(transport);
    expect(tracks.length).toBe(tracksBefore + 1);
    expect(tracks[tracks.length - 1].clips.length).toBe(1);
    // The begin_tx…end_tx grouping (one undo step) is real-core
    // behavior — e2e/transcribe.spec.ts checks it; the fake has no tx.
  });

  it("a clip longer than 64 bars transcribes its first 64 bars and says so in plain words", async () => {
    const transport = new FakeTransport();
    const { track_id } = await dispatch(transport, {
      cmd: "add_track",
      args: { kind: "audio" },
    });
    const audio = transport.seedAudio({
      name: "song.mp3",
      sample_rate: 44100,
      channels: 2,
      frames: 44100 * 240,
    });
    const clip = (
      await dispatch(transport, {
        cmd: "add_audio_clip",
        args: { track: track_id, audio, start: 0, len: 70 * BAR },
      })
    ).clip_id as string;
    const utils = await renderPlaylist(transport);
    selectClip(utils, clip);
    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.click(
      await vi.waitFor(() => utils.getByTestId("clip-transcribe")),
    );
    const note = await vi.waitFor(() =>
      utils.getByTestId("clip-transcribe-note"),
    );
    expect(note.textContent).toContain("first 64 bars");
    const args = (
      callsOf(spy, "transcribe_audio")[0][0] as {
        args: { range?: { start_sec: number; end_sec: number } };
      }
    ).args;
    // 64 bars at the default 90 BPM: 64 × 4 beats × 60/90 s.
    expect(args.range?.start_sec).toBe(0);
    expect(args.range?.end_sec).toBeCloseTo((64 * 4 * 60) / 90, 6);
  });

  it("a recording at another tempo says so and names the tempo to set", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedAudioClip(transport);
    const utils = await renderPlaylist(transport);
    selectClip(utils, clip);
    // The fake has no beat tracker: add the host's tempo fields.
    const real = transport.dispatch.bind(transport);
    vi.spyOn(transport, "dispatch").mockImplementation(async (c) => {
      const r = await real(c);
      return (c as { cmd?: unknown }).cmd === "transcribe_audio" && r.ok
        ? {
            ...r,
            value: {
              ...(r.value as object),
              source_bpm: 107.5,
              tempo_warning: "off grid",
            },
          }
        : r;
    });
    fireEvent.click(
      await vi.waitFor(() => utils.getByTestId("clip-transcribe")),
    );
    const note = await vi.waitFor(() =>
      utils.getByTestId("clip-transcribe-note"),
    );
    expect(note.textContent).toContain("Set the tempo to 107.5");
  });

  it("the clip menu offers the same Transcribe to notes", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedAudioClip(transport);
    const utils = await renderPlaylist(transport);
    fireEvent.contextMenu(utils.getByTestId(`playlist-clip-${clip}`), {
      clientX: 5,
    });
    const menu = await vi.waitFor(() => screen.getByTestId("clip-menu"));
    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.click(
      menu.querySelector("[data-testid='clip-menu-transcribe']")!,
    );
    await vi.waitFor(() =>
      expect(callsOf(spy, "transcribe_audio")).toHaveLength(1),
    );
    expect(screen.queryByTestId("clip-menu")).toBeNull();
  });
});
