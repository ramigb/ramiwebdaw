import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { FakeTransport } from "./transport/fake";
import { clearPadPick } from "./padSelection";

afterEach(() => {
  cleanup();
  clearPadPick();
});

const KICK = 36; // starter-kit kick pad key
const SNARE = 38;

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

const updatePadCalls = (spy: { mock: { calls: unknown[][] } }) =>
  spy.mock.calls.filter(([c]) => (c as { cmd?: string }).cmd === "update_pad");

/** The first kit track's id and its pad on `key`, via the transport
 * queries the UI itself uses. */
const getKitPad = async (transport: FakeTransport, key: number) => {
  const ctx = (await transport.query({
    query: "get_context",
    args: {},
  })) as { project: { tracks: { id: string }[] } };
  const track = ctx.project.tracks[0].id;
  const reply = (await transport.query({
    query: "get_track",
    args: { track },
  })) as {
    track: {
      kind: { instrument: { mode: { pads: { id: string; key: number }[] } } };
    };
  };
  const pad = reply.track.kind.instrument.mode.pads.find((p) => p.key === key);
  return { track, pad };
};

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

    // The drag itself never commits — only the release does — but the
    // runtime-only preview command reaches the engine fast path.
    fireEvent.input(slider, { target: { value: "1000" } });
    fireEvent.input(slider, { target: { value: "1500" } });
    fireEvent.input(slider, { target: { value: "1200" } });
    await new Promise((r) => setTimeout(r, 0));
    expect(paramCalls(spy)).toHaveLength(0);
    const previews = spy.mock.calls.filter(
      ([c]) => (c as { cmd?: string }).cmd === "preview_param",
    );
    expect(previews.length).toBeGreaterThan(0);
    expect(previews[0][0]).toEqual({
      cmd: "preview_param",
      args: {
        target: { kind: "instrument_param", track: trackId, param: "cutoff_hz" },
        value: 1000,
      },
    });

    fireEvent.change(slider, { target: { value: "1200" } });
    // The release value must not flash back to the stale mirrored cutoff
    // while the commit is in flight.
    expect((slider as HTMLInputElement).value).toBe("1200");
    expect(slider.closest(".knob-control")?.textContent).toContain("1200");
    await waitFor(() => expect(paramCalls(spy)).toHaveLength(1));
    expect(paramCalls(spy)[0][0]).toEqual({
      cmd: "set_instrument_param",
      args: { track: trackId, param: "cutoff_hz", value: 1200 },
    });
  });

  it("DVN-1 Osmium appears as a preset with grouped controls that commit normally", async () => {
    const { transport, trackId, getByTestId, queryByTestId } =
      await renderProject("osmium");
    const params = await waitFor(() => getByTestId("instrument-params"));

    expect(getByTestId("instrument-preset").textContent).toContain(
      "DVN-1 Osmium",
    );
    expect(params.querySelectorAll("details.osmium-section").length).toBe(5);
    expect(getByTestId("osmium-section-voice").textContent).toContain("Voice");
    expect(getByTestId("osmium-section-modulation").textContent).toContain(
      "Modulation",
    );

    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.change(getByTestId("param-os_mod1_amt"), {
      target: { value: "0.5" },
    });
    await waitFor(() => expect(paramCalls(spy)).toHaveLength(1));
    expect(paramCalls(spy)[0][0]).toEqual({
      cmd: "set_instrument_param",
      args: { track: trackId, param: "os_mod1_amt", value: 0.5 },
    });

    // One click folds the whole knob block away, one brings it back.
    fireEvent.click(getByTestId("instrument-params-toggle"));
    expect(queryByTestId("instrument-params")).toBeNull();
    fireEvent.click(getByTestId("instrument-params-toggle"));
    expect(queryByTestId("instrument-params")).not.toBeNull();
  });

  it("a melodic sampler shows capitalized labels and its root as a note name", async () => {
    const { transport, trackId, getByTestId } =
      await renderProject("sampler_melodic");
    const params = await waitFor(() => getByTestId("instrument-params"));

    // The wire names stay lowercase; only the visible labels are
    // capitalized ("Sample", "Root").
    const names = [...params.querySelectorAll(".iparam-name")].map(
      (el) => el.textContent,
    );
    expect(names).toContain("Sample");
    expect(names).toContain("Root");

    // Root 35 reads as the note name "B1", not the number.
    const rootLabel = getByTestId("param-root").closest("label");
    expect(rootLabel?.querySelector(".iparam-value")?.textContent).toBe("B1");

    // A release still dispatches the MIDI number, not a name.
    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.change(getByTestId("param-root"), {
      target: { value: "60" },
    });
    await waitFor(() => expect(paramCalls(spy)).toHaveLength(1));
    expect(paramCalls(spy)[0][0]).toEqual({
      cmd: "set_instrument_param",
      args: { track: trackId, param: "root", value: 60 },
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

  it("a pending Slicer pick on a kit track shows only the Source row, not the kit controls", async () => {
    const { getByTestId, queryByTestId } = await renderProject("starter_kit");
    // Sanity: the kit controls are there before the pick.
    await waitFor(() => getByTestId("pad-strip"));
    expect(queryByTestId("capture-beatbox")).toBeTruthy();

    fireEvent.change(getByTestId("instrument-preset"), {
      target: { value: "slicer" },
    });

    // The pending pick shows the one-line hint and the Source/Import…
    // row — and nothing else: no kit pad strip, no Beatbox capture,
    // no params. The kit is untouched until a file is chosen.
    await waitFor(() => getByTestId("slicer-pick-hint"));
    expect(getByTestId("slicer-pick-hint").textContent).toContain(
      "Pick a file to slice",
    );
    expect(getByTestId("slicer-audio-import")).toBeTruthy();
    expect(getByTestId("slicer-audio-empty")).toBeTruthy();
    expect(queryByTestId("pad-strip")).toBeNull();
    expect(queryByTestId("capture-beatbox")).toBeNull();
    expect(queryByTestId("instrument-params")).toBeNull();
    expect(queryByTestId("instrument-next")).toBeNull();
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

  it("a kit track shows the per-pad settings strip with labeled controls", async () => {
    const { transport, getByTestId } = await renderProject("starter_kit");
    const { pad } = await getKitPad(transport, KICK);

    // The first pad is selected by default; every pad control is
    // labeled and reads its range from the descriptors. Row length
    // trails the get_pattern query.
    const strip = await waitFor(() => getByTestId("pad-strip"));
    await waitFor(() => getByTestId("pad-row-length"));
    expect((getByTestId("pad-select") as HTMLSelectElement).value).toBe(
      pad!.id,
    );
    for (const id of [
      "pad-param-gain_db",
      "pad-param-pan",
      "pad-param-pitch",
      "pad-param-start",
      "pad-param-end",
      "pad-param-attack_ms",
      "pad-param-decay_ms",
      "pad-param-sustain",
      "pad-param-release_ms",
      "pad-choke",
      "pad-mode",
      "pad-row-length",
      "pad-remove",
    ]) {
      expect(strip.querySelector(`[data-testid="${id}"]`)).toBeTruthy();
    }
  });

  it("pad gain slider commits one update_pad on release", async () => {
    const { transport, trackId, getByTestId } =
      await renderProject("starter_kit");
    const { pad } = await getKitPad(transport, KICK);
    const slider = await waitFor(() => getByTestId("pad-param-gain_db"));
    const spy = vi.spyOn(transport, "dispatch");

    // The drag itself never dispatches — only the release commits.
    fireEvent.input(slider, { target: { value: "-6" } });
    fireEvent.input(slider, { target: { value: "-3" } });
    await new Promise((r) => setTimeout(r, 0));
    expect(updatePadCalls(spy)).toHaveLength(0);

    fireEvent.change(slider, { target: { value: "-3" } });
    expect((slider as HTMLInputElement).value).toBe("-3");
    expect(slider.closest(".knob-control")?.textContent).toContain("-3");
    await waitFor(() => expect(updatePadCalls(spy)).toHaveLength(1));
    expect(updatePadCalls(spy)[0][0]).toEqual({
      cmd: "update_pad",
      args: { track: trackId, pad: pad!.id, gain_db: -3 },
    });
  });

  it("pad strip choke and mode dispatch update_pad per change", async () => {
    const { transport, trackId, getByTestId } =
      await renderProject("starter_kit");
    const { pad } = await getKitPad(transport, KICK);
    await waitFor(() => getByTestId("pad-choke"));
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.change(getByTestId("pad-choke"), { target: { value: "2" } });
    expect(spy).toHaveBeenCalledWith({
      cmd: "update_pad",
      args: { track: trackId, pad: pad!.id, choke: 2 },
    });
    await waitFor(() =>
      expect((getByTestId("pad-choke") as HTMLSelectElement).value).toBe("2"),
    );

    fireEvent.change(getByTestId("pad-mode"), {
      target: { value: "gated" },
    });
    expect(spy).toHaveBeenCalledWith({
      cmd: "update_pad",
      args: { track: trackId, pad: pad!.id, mode: "gated" },
    });
    await waitFor(() =>
      expect((getByTestId("pad-mode") as HTMLSelectElement).value).toBe(
        "gated",
      ),
    );
  });

  it("pad strip mute and solo buttons dispatch update_pad and reflect state", async () => {
    const { transport, trackId, getByTestId } =
      await renderProject("starter_kit");
    const { pad } = await getKitPad(transport, KICK);
    await waitFor(() => getByTestId("pad-mute"));
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.click(getByTestId("pad-mute"));
    expect(spy).toHaveBeenCalledWith({
      cmd: "update_pad",
      args: { track: trackId, pad: pad!.id, mute: true },
    });
    await waitFor(() =>
      expect(getByTestId("pad-mute").getAttribute("aria-pressed")).toBe("true"),
    );

    fireEvent.click(getByTestId("pad-solo"));
    expect(spy).toHaveBeenCalledWith({
      cmd: "update_pad",
      args: { track: trackId, pad: pad!.id, solo: true },
    });
    await waitFor(() =>
      expect(getByTestId("pad-solo").getAttribute("aria-pressed")).toBe("true"),
    );
  });

  it("pad strip row length dispatches set_row_length", async () => {
    const { transport, patternId, getByTestId, queryAllByTestId } =
      await renderProject("starter_kit");
    const spy = vi.spyOn(transport, "dispatch");

    const input = await waitFor(() => getByTestId("pad-row-length"));
    fireEvent.change(input, { target: { value: "12" } });
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_row_length",
      args: { pattern: patternId, key: KICK, steps: 12 },
    });
    // The kick row re-renders 12 cells from the re-queried pattern.
    await waitFor(() =>
      expect(queryAllByTestId(/^step-36-\d+$/)).toHaveLength(12),
    );
  });

  it("pad strip remove dispatches remove_pad and drops the row", async () => {
    const { transport, trackId, getByTestId, queryByTestId } =
      await renderProject("starter_kit");
    const { pad } = await getKitPad(transport, SNARE);
    expect(pad).toBeTruthy();

    // Pick the snare pad in the strip's own picker (kick is default).
    const select = await waitFor(() => getByTestId("pad-select"));
    fireEvent.change(select, { target: { value: pad!.id } });
    await waitFor(() =>
      expect((getByTestId("pad-select") as HTMLSelectElement).value).toBe(
        pad!.id,
      ),
    );

    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.click(getByTestId("pad-remove"));
    expect(spy).toHaveBeenCalledWith({
      cmd: "remove_pad",
      args: { track: trackId, pad: pad!.id },
    });
    await waitFor(() => expect(queryByTestId(`step-row-${SNARE}`)).toBeNull());
  });

  it("the Slicer Source Import… button reveals a docked path field and loads the file in one undo step", async () => {
    const transport = new FakeTransport();
    // The fake cannot read files: answer import_audio with a seeded
    // id like a real core would; set_instrument then runs for real.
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
    const real = transport.dispatch.bind(transport);
    const spy = vi
      .spyOn(transport, "dispatch")
      .mockImplementation(
        (cmd: unknown, opts?: Parameters<FakeTransport["dispatch"]>[1]) =>
          (cmd as { cmd: string }).cmd === "import_audio"
            ? Promise.resolve({
                ok: true,
                value: { audio_id: audio },
                changed: true,
              } as const)
            : real(cmd, opts),
      );
    const utils = render(() => <App transport={transport} />);
    await waitFor(() => utils.getByTestId("instrument-preset"));

    // A pending Slicer pick shows the Source row with the Import…
    // button; outside Tauri it reveals the docked path field.
    fireEvent.change(utils.getByTestId("instrument-preset"), {
      target: { value: "slicer" },
    });
    fireEvent.click(
      await waitFor(() => utils.getByTestId("slicer-audio-import")),
    );
    const input = await waitFor(() => utils.getByTestId("slicer-import-input"));
    fireEvent.input(input, { target: { value: "/music/break.wav" } });
    fireEvent.click(utils.getByTestId("slicer-import-submit"));

    await waitFor(() => utils.getByTestId("slicer-view"));
    const TX_CMDS = new Set([
      "begin_tx",
      "import_audio",
      "set_instrument",
      "end_tx",
    ]);
    const cmds = spy.mock.calls
      .map(([c]) => (c as { cmd: string }).cmd)
      .filter((c) => TX_CMDS.has(c));
    expect(cmds).toEqual([
      "begin_tx",
      "import_audio",
      "set_instrument",
      "end_tx",
    ]);
    expect(spy).toHaveBeenCalledWith({
      cmd: "begin_tx",
      args: { label: "Import audio for Slicer" },
    });
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_instrument",
      args: { track: track_id, preset: "slicer", audio },
    });
    // The pick resolved: the Source select shows the new file.
    expect(
      (utils.getByTestId("slicer-audio-pick") as HTMLSelectElement).value,
    ).toBe(audio);
  });

  it("a rejected Slicer import shows an actionable error, not raw tool text", async () => {
    const transport = new FakeTransport();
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

    fireEvent.change(utils.getByTestId("instrument-preset"), {
      target: { value: "slicer" },
    });
    fireEvent.click(
      await waitFor(() => utils.getByTestId("slicer-audio-import")),
    );
    const input = await waitFor(() => utils.getByTestId("slicer-import-input"));
    fireEvent.input(input, { target: { value: "/gone.wav" } });
    fireEvent.click(utils.getByTestId("slicer-import-submit"));

    const line = await waitFor(() => utils.getByTestId("instrument-error"));
    expect(line.textContent).toContain("Couldn't import gone.wav");
    expect(line.textContent).toContain("only WAV and MP3 files work");
    expect(line.textContent).not.toContain("import_audio");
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
