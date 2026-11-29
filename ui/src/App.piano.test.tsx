import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { FakeTransport } from "./transport/fake";

afterEach(cleanup);

// A starter project like the rdaw-headless default: one kit-sampler
// track with a one-bar (3840-tick) pattern open in the step sequencer.
const renderProject = async (
  opts: { playing?: boolean; playhead?: number } = {},
) => {
  const transport = new FakeTransport();
  const tr = await transport.dispatch({
    cmd: "add_track",
    args: { kind: "instrument" },
  });
  const trackId = tr.ok
    ? (tr.value as { track_id?: string }).track_id
    : undefined;
  if (trackId === undefined) throw new Error("add_track failed");
  const pr = await transport.dispatch({
    cmd: "create_pattern",
    args: { track: trackId },
  });
  const patternId = pr.ok
    ? (pr.value as { pattern_id?: string }).pattern_id
    : undefined;
  if (patternId === undefined) throw new Error("create_pattern failed");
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

const auditionCalls = (spy: { mock: { calls: unknown[][] } }) =>
  spy.mock.calls.filter(
    ([c]) => (c as { cmd?: string }).cmd === "audition_note",
  );

const addNotesCalls = (spy: { mock: { calls: unknown[][] } }) =>
  spy.mock.calls.filter(([c]) => (c as { cmd?: string }).cmd === "add_notes");

const flush = () => new Promise((r) => setTimeout(r, 0));

describe("PC keyboard as piano", () => {
  it("Z auditions on a synth track too — the kit-only gate is gone", async () => {
    const transport = new FakeTransport();
    const tr = await transport.dispatch({
      cmd: "add_track",
      args: { kind: "instrument", instrument_preset: "synth_basic" },
    });
    const trackId = tr.ok
      ? (tr.value as { track_id?: string }).track_id
      : undefined;
    if (trackId === undefined) throw new Error("add_track failed");
    await transport.dispatch({
      cmd: "create_pattern",
      args: { track: trackId },
    });
    const utils = render(() => <App transport={transport} />);
    await waitFor(() => utils.getByTestId("step-grid"));
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.keyDown(window, { code: "KeyZ", key: "z" });
    await waitFor(() =>
      expect(spy).toHaveBeenCalledWith({
        cmd: "audition_note",
        args: { track: trackId, key: 48 },
      }),
    );
  });

  it("Z dispatches audition_note with key 48 on the first track", async () => {
    const { transport, trackId } = await renderProject();
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.keyDown(window, { code: "KeyZ", key: "z" });
    expect(spy).toHaveBeenCalledWith({
      cmd: "audition_note",
      args: { track: trackId, key: 48 },
    });
  });

  it("the PC keyboard toggle turns letter-key notes off and back on", async () => {
    const { transport, getByTestId } = await renderProject();
    const spy = vi.spyOn(transport, "dispatch");
    const toggle = getByTestId("pc-keys-toggle");
    expect(toggle.getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-pressed")).toBe("false");
    fireEvent.keyDown(window, { code: "KeyZ", key: "z" });
    await flush();
    expect(auditionCalls(spy)).toHaveLength(0);
    fireEvent.click(toggle);
    fireEvent.keyDown(window, { code: "KeyZ", key: "z" });
    await waitFor(() => expect(auditionCalls(spy)).toHaveLength(1));
  });

  it("Ctrl+Z still undoes and does not audition", async () => {
    const { transport } = await renderProject();
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.keyDown(window, { code: "KeyZ", key: "z", ctrlKey: true });
    expect(spy).toHaveBeenCalledWith({ cmd: "undo", args: {} });
    expect(auditionCalls(spy)).toHaveLength(0);
  });

  it("ignores auto-repeated keydown", async () => {
    const { transport } = await renderProject();
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.keyDown(window, { code: "KeyZ", key: "z", repeat: true });
    expect(auditionCalls(spy)).toHaveLength(0);
  });

  it("= shifts the octave: Equal then Z auditions key 60", async () => {
    const { transport, trackId, getByTestId } = await renderProject();
    const spy = vi.spyOn(transport, "dispatch");
    expect(getByTestId("octave-readout").textContent).toBe("Octave C3");

    fireEvent.keyDown(window, { code: "Equal", key: "=" });
    expect(getByTestId("octave-readout").textContent).toBe("Octave C4");

    fireEvent.keyDown(window, { code: "KeyZ", key: "z" });
    expect(spy).toHaveBeenCalledWith({
      cmd: "audition_note",
      args: { track: trackId, key: 60 },
    });
  });

  it("armed + playing writes add_notes at the quantized playhead", async () => {
    const { transport, patternId, getByRole } = await renderProject({
      playing: true,
      playhead: 400,
    });
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.click(getByRole("button", { name: "Record" }));
    // KeyQ is base+12 → key 60, the starter kit's perc_1 pad.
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

  it("writes nothing when record is not armed", async () => {
    const { transport } = await renderProject({
      playing: true,
      playhead: 400,
    });
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.keyDown(window, { code: "KeyQ", key: "q" });
    await flush();

    expect(auditionCalls(spy)).toHaveLength(1);
    expect(addNotesCalls(spy)).toHaveLength(0);
  });

  it("armed + playing does not write a key the kit cannot play", async () => {
    const { transport, getByRole, queryByTestId } = await renderProject({
      playing: true,
      playhead: 400,
    });
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.click(getByRole("button", { name: "Record" }));
    // KeyZ at base 48 → key 48, which has no pad on the starter kit:
    // the failed audition is silent and record mode writes nothing.
    fireEvent.keyDown(window, { code: "KeyZ", key: "z" });
    await flush();

    expect(auditionCalls(spy)).toHaveLength(1);
    expect(addNotesCalls(spy)).toHaveLength(0);
    expect(queryByTestId("tempo-error")).toBeNull();
  });
});

describe("MIDI controller", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("a note-on auditions with its velocity; a velocity-0 note-on plays nothing", async () => {
    const input = {
      name: "Keys",
      onmidimessage: null as null | ((e: { data: Uint8Array }) => void),
    };
    vi.stubGlobal("navigator", {
      ...navigator,
      requestMIDIAccess: () =>
        Promise.resolve({
          inputs: new Map([["1", input]]),
          onstatechange: null,
        }),
    });
    const { transport, trackId, getByTestId } = await renderProject();
    await waitFor(() =>
      expect(getByTestId("midi-status").hasAttribute("data-connected")).toBe(
        true,
      ),
    );
    const spy = vi.spyOn(transport, "dispatch");

    input.onmidimessage?.({ data: new Uint8Array([0x90, 60, 127]) });
    input.onmidimessage?.({ data: new Uint8Array([0x90, 60, 0]) });
    await flush();
    expect(auditionCalls(spy)).toEqual([
      [
        {
          cmd: "audition_note",
          args: { track: trackId, key: 60, velocity: 1 },
        },
      ],
    ]);
  });
});
