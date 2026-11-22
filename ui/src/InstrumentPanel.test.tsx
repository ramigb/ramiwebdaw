import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { FakeTransport } from "./transport/fake";

afterEach(cleanup);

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

/** Seed one instrument track of the given preset with a one-bar pattern. */
const seedTrack = async (transport: FakeTransport, preset: string) => {
  const { track_id } = await dispatch(transport, {
    cmd: "add_track",
    args: { kind: "instrument", instrument_preset: preset },
  });
  const { pattern_id } = await dispatch(transport, {
    cmd: "create_pattern",
    args: { track: track_id },
  });
  return { trackId: track_id as string, patternId: pattern_id as string };
};

const renderProject = async (
  preset: string,
  opts: { playing?: boolean; playhead?: number } = {},
) => {
  const transport = new FakeTransport();
  const { trackId, patternId } = await seedTrack(transport, preset);
  if (opts.playhead !== undefined) {
    await transport.dispatch({
      cmd: "set_playhead",
      args: { ticks: opts.playhead },
    });
  }
  if (opts.playing) {
    await transport.dispatch({ cmd: "play", args: {} });
  }
  const utils = render(() => <App transport={transport} />);
  await waitFor(() => utils.getByTestId("step-grid"));
  return { transport, trackId, patternId, ...utils };
};

const paramCalls = (spy: { mock: { calls: unknown[][] } }) =>
  spy.mock.calls.filter(
    ([c]) => (c as { cmd?: string }).cmd === "set_instrument_param",
  );

describe("instrument panel", () => {
  it("changing the preset dispatches set_instrument once", async () => {
    const { transport, trackId, getByTestId } =
      await renderProject("synth_basic");
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.change(getByTestId("instrument-preset"), {
      target: { value: "808" },
    });

    await waitFor(() =>
      expect(spy).toHaveBeenCalledWith({
        cmd: "set_instrument",
        args: { track: trackId, preset: "808" },
      }),
    );
    const calls = spy.mock.calls.filter(
      ([c]) => (c as { cmd?: string }).cmd === "set_instrument",
    );
    expect(calls).toHaveLength(1);
  });

  it("a cutoff drag previews locally and dispatches one set_instrument_param on release", async () => {
    const { transport, trackId, getByTestId } =
      await renderProject("synth_basic");
    const slider = await waitFor(() => getByTestId("param-cutoff_hz"));
    const spy = vi.spyOn(transport, "dispatch");

    // The drag itself never dispatches — only the release commits.
    fireEvent.input(slider, { target: { value: "1000" } });
    fireEvent.input(slider, { target: { value: "1500" } });
    fireEvent.input(slider, { target: { value: "1200" } });
    await new Promise((r) => setTimeout(r, 0));
    expect(paramCalls(spy)).toHaveLength(0);

    fireEvent.change(slider, { target: { value: "1200" } });
    await waitFor(() => expect(paramCalls(spy)).toHaveLength(1));
    expect(paramCalls(spy)[0][0]).toEqual({
      cmd: "set_instrument_param",
      args: { track: trackId, param: "cutoff_hz", value: 1200 },
    });
  });

  it("a kit track shows the next-step hint instead of params", async () => {
    const { getByTestId, queryByTestId } = await renderProject("starter_kit");
    await waitFor(() =>
      expect(getByTestId("instrument-next").textContent).toContain(
        "Click steps in Steps (F6)",
      ),
    );
    expect(queryByTestId("param-cutoff_hz")).toBeNull();
  });

  it("a slicer track shows the slicer view in the detail strip", async () => {
    const transport = new FakeTransport();
    const audio = transport.seedAudio({
      name: "break.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 176400,
    });
    const { track_id } = await dispatch(transport, {
      cmd: "add_track",
      args: { kind: "instrument" },
    });
    await dispatch(transport, {
      cmd: "set_instrument",
      args: { track: track_id, preset: "slicer", audio },
    });
    await dispatch(transport, {
      cmd: "create_pattern",
      args: { track: track_id },
    });
    const utils = render(() => <App transport={transport} />);

    await waitFor(() => utils.getByTestId("slicer-view"));
    // The preset picker labels the kind; Steps stays the main view so
    // the slices can be played from step rows.
    expect(utils.getByTestId("instrument-preset").textContent).toContain(
      "Slicer",
    );
    expect(utils.getByTestId("step-sequencer")).toBeTruthy();
    expect(utils.queryByTestId("instrument-params")).toBeNull();
  });

  it("picking Slicer then an audio dispatches one set_instrument with audio", async () => {
    const transport = new FakeTransport();
    const audio = transport.seedAudio({
      name: "break.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 176400,
    });
    const { track_id } = await dispatch(transport, {
      cmd: "add_track",
      args: { kind: "instrument" },
    });
    await dispatch(transport, {
      cmd: "create_pattern",
      args: { track: track_id },
    });
    const utils = render(() => <App transport={transport} />);
    await waitFor(() => utils.getByTestId("instrument-preset"));
    const spy = vi.spyOn(transport, "dispatch");

    // The Slicer pick alone never dispatches — it waits for a file.
    fireEvent.change(utils.getByTestId("instrument-preset"), {
      target: { value: "slicer" },
    });
    const pick = await waitFor(() => utils.getByTestId("slicer-audio-pick"));
    await new Promise((r) => setTimeout(r, 0));
    const setInstrumentCalls = () =>
      spy.mock.calls.filter(
        ([c]) => (c as { cmd?: string }).cmd === "set_instrument",
      );
    expect(setInstrumentCalls()).toHaveLength(0);

    // Picking the file commits the whole change in one command.
    fireEvent.change(pick, { target: { value: audio } });
    await waitFor(() =>
      expect(spy).toHaveBeenCalledWith({
        cmd: "set_instrument",
        args: { track: track_id, preset: "slicer", audio },
      }),
    );
    expect(setInstrumentCalls()).toHaveLength(1);

    // The track is a slicer now: the Slicer view swaps in and the
    // same select stays as its Source picker on the chosen file.
    await waitFor(() => utils.getByTestId("slicer-view"));
    expect(
      (utils.getByTestId("slicer-audio-pick") as HTMLSelectElement).value,
    ).toBe(audio);
  });

  it("picking Slicer with no imported audio shows slicer-audio-empty and dispatches nothing", async () => {
    const { transport, getByTestId } = await renderProject("synth_basic");
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.change(getByTestId("instrument-preset"), {
      target: { value: "slicer" },
    });

    const hint = await waitFor(() => getByTestId("slicer-audio-empty"));
    expect(hint.textContent).toContain("Import an audio file first");
    await new Promise((r) => setTimeout(r, 0));
    expect(
      spy.mock.calls.filter(
        ([c]) => (c as { cmd?: string }).cmd === "set_instrument",
      ),
    ).toHaveLength(0);
  });

  it("the Browser Instruments menu dispatches add_track with the picked preset", async () => {
    const transport = new FakeTransport();
    const utils = render(() => <App transport={transport} />);
    const spy = vi.spyOn(transport, "dispatch");
    const item = await waitFor(() =>
      utils.getByTestId("browser-instrument-808"),
    );

    fireEvent.click(item);

    await waitFor(() =>
      expect(spy).toHaveBeenCalledWith({
        cmd: "add_track",
        args: { kind: "instrument", instrument_preset: "808" },
      }),
    );
  });

  it("record-armed PC keys write notes on a synth track's pattern", async () => {
    const { transport, patternId, getByRole, getByTestId } =
      await renderProject("synth_basic", { playing: true, playhead: 400 });
    const spy = vi.spyOn(transport, "dispatch");
    // Wait until the transport mirror reports playing before arming.
    await waitFor(() =>
      expect(getByRole("button", { name: "Stop" })).toBeTruthy(),
    );

    fireEvent.click(getByTestId("record-toggle"));
    // KeyQ is base+12 → key 60; a synth plays every key, so a failed
    // kit audition must not block the note.
    fireEvent.keyDown(window, { code: "KeyQ", key: "q" });

    await waitFor(() =>
      expect(spy).toHaveBeenCalledWith({
        cmd: "add_notes",
        args: {
          pattern: patternId,
          notes: [{ key: 60, start: 480, len: 240 }],
        },
      }),
    );
  });
});
