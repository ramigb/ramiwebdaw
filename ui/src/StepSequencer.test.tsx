import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { FakeTransport } from "./transport/fake";
import { clearPadPick } from "./padSelection";
import { SAMPLE_DROP } from "./sampleDrag";
import { bindPeers, inSession, peerColor, pollPeers } from "./peers";

afterEach(() => {
  cleanup();
  // The fake mints the same ids per transport — a leaked pad pick
  // would still resolve in the next test's kit.
  clearPadPick();
  // The peers store is module-level — drop any session a test bound.
  bindPeers(null);
});

const KICK = 36; // starter-kit kick pad key
const SNARE = 38;

const pointer = (
  el: Element,
  type: string,
  init: MouseEventInit,
) => fireEvent(el, new MouseEvent(type, { bubbles: true, ...init }));

const windowPointer = (type: string, init: MouseEventInit) =>
  window.dispatchEvent(new MouseEvent(type, init));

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

const seedKit = async (transport: FakeTransport) => {
  const { track_id } = await dispatch(transport, {
    cmd: "add_track",
    args: { kind: "instrument" },
  });
  const { pattern_id } = await dispatch(transport, {
    cmd: "create_pattern",
    args: { track: track_id },
  });
  return pattern_id as string;
};

const renderWithKit = async () => {
  const transport = new FakeTransport();
  const pattern = await seedKit(transport);
  const utils = render(() => <App transport={transport} />);
  await waitFor(() => utils.getByTestId("step-grid"));
  return { transport, pattern, ...utils };
};

const seedSlicer = async (transport: FakeTransport) => {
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
    cmd: "set_slice_markers",
    args: { track: track_id, markers_sec: [0, 0.5, 1.5] },
  });
  const { pattern_id } = await dispatch(transport, {
    cmd: "create_pattern",
    args: { track: track_id },
  });
  return pattern_id as string;
};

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

const getPattern = async (transport: FakeTransport, pattern: string) => {
  const reply = (await transport.query({
    query: "get_pattern",
    args: { pattern },
  })) as {
    pattern: {
      notes: { id: string; key: number; start: number }[];
      swing: number;
      row_lengths: Record<string, number>;
      length_ticks: number;
    };
  };
  return reply.pattern;
};

describe("step sequencer", () => {
  it("clicking a cell dispatches toggle_step and lights it from the re-queried pattern", async () => {
    const { transport, pattern, getByTestId } = await renderWithKit();
    const spy = vi.spyOn(transport, "dispatch");
    const cell = () => getByTestId("step-36-0");
    expect(cell().getAttribute("aria-pressed")).toBe("false");

    fireEvent.click(cell());
    expect(spy).toHaveBeenCalledWith({
      cmd: "toggle_step",
      args: { pattern, key: KICK, step: 0 },
    });
    await waitFor(() =>
      expect(cell().getAttribute("aria-pressed")).toBe("true"),
    );

    // The grid renders what get_pattern reports, not local state.
    const notes = (await getPattern(transport, pattern)).notes;
    expect(notes).toEqual([expect.objectContaining({ key: KICK, start: 0 })]);

    fireEvent.click(cell());
    await waitFor(() =>
      expect(cell().getAttribute("aria-pressed")).toBe("false"),
    );
  });

  it("holding right-click and dragging down over on-cells erases them in one remove_notes commit", async () => {
    const { transport, pattern, getByTestId } = await renderWithKit();
    await dispatch(transport, {
      cmd: "toggle_step",
      args: { pattern, key: KICK, step: 0 },
    });
    await dispatch(transport, {
      cmd: "toggle_step",
      args: { pattern, key: SNARE, step: 0 },
    });
    await waitFor(() => {
      expect(getByTestId(`step-${KICK}-0`).getAttribute("aria-pressed")).toBe(
        "true",
      );
      expect(getByTestId(`step-${SNARE}-0`).getAttribute("aria-pressed")).toBe(
        "true",
      );
    });
    const seeded = (await getPattern(transport, pattern)).notes.map((n) => n.id);
    expect(seeded).toHaveLength(2);
    const spy = vi.spyOn(transport, "dispatch");

    pointer(getByTestId(`step-${KICK}-0`), "pointerdown", {
      button: 2,
      clientX: 10,
      clientY: 10,
    });
    pointer(getByTestId(`step-${SNARE}-0`), "pointermove", {
      button: 2,
      buttons: 2,
      clientX: 10,
      clientY: 44,
    });
    expect(
      spy.mock.calls.filter(
        ([c]) => (c as { cmd?: string }).cmd === "remove_notes",
      ),
    ).toHaveLength(0);
    windowPointer("pointerup", { button: 2, clientX: 10, clientY: 44 });

    await waitFor(() => {
      const removes = spy.mock.calls
        .map(([c]) => c as { cmd: string; args: Record<string, unknown> })
        .filter((c) => c.cmd === "remove_notes");
      expect(removes).toHaveLength(1);
      expect(removes[0].args.pattern).toBe(pattern);
      expect(removes[0].args.note_ids).toEqual(expect.arrayContaining(seeded));
      expect(removes[0].args.note_ids).toHaveLength(2);
    });
    await waitFor(() => {
      expect(getByTestId(`step-${KICK}-0`).getAttribute("aria-pressed")).toBe(
        "false",
      );
      expect(getByTestId(`step-${SNARE}-0`).getAttribute("aria-pressed")).toBe(
        "false",
      );
    });
  });

  it("a right-click tap (no drag) erases that one step", async () => {
    const { transport, pattern, getByTestId } = await renderWithKit();
    await dispatch(transport, {
      cmd: "toggle_step",
      args: { pattern, key: KICK, step: 0 },
    });
    await waitFor(() =>
      expect(getByTestId(`step-${KICK}-0`).getAttribute("aria-pressed")).toBe(
        "true",
      ),
    );
    const spy = vi.spyOn(transport, "dispatch");
    const pos = { button: 2, clientX: 10, clientY: 10 };

    // An empty cell: nothing to erase, nothing dispatched.
    pointer(getByTestId(`step-${SNARE}-0`), "pointerdown", pos);
    windowPointer("pointerup", pos);
    pointer(getByTestId(`step-${KICK}-0`), "pointerdown", pos);
    windowPointer("pointerup", pos);

    await waitFor(() =>
      expect(getByTestId(`step-${KICK}-0`).getAttribute("aria-pressed")).toBe(
        "false",
      ),
    );
    const removes = spy.mock.calls.filter(
      ([c]) => (c as { cmd?: string }).cmd === "remove_notes",
    );
    expect(removes).toHaveLength(1);
  });

  it("clicking a pad name plays it through audition_note", async () => {
    const { transport, getByTestId } = await renderWithKit();
    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.click(getByTestId(`pad-name-${SNARE}`));
    expect(spy).toHaveBeenCalledWith(
      expect.objectContaining({
        cmd: "audition_note",
        args: expect.objectContaining({ key: SNARE }),
      }),
    );
  });

  it("a step number moves the playhead into the pattern's first clip, or says to place it", async () => {
    const { transport, getByTestId } = await renderWithKit();
    fireEvent.click(getByTestId("beat-num-2"));
    await waitFor(() =>
      expect(getByTestId("step-error").textContent).toContain(
        "isn't playing anywhere in the Playlist yet",
      ),
    );

    const ctx = (await transport.query({ query: "get_context", args: {} })) as {
      project: { tracks: { id: string }[]; slots: Record<string, unknown> };
    };
    const track = ctx.project.tracks[0].id;
    const slot = Object.keys(ctx.project.slots)[0];
    await dispatch(transport, {
      cmd: "add_pattern_clip",
      args: { track, slot, start: 7680 },
    });
    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.click(getByTestId("beat-num-2"));
    await waitFor(() =>
      expect(spy).toHaveBeenCalledWith({
        cmd: "set_playhead",
        args: { ticks: 7680 + 960 },
      }),
    );
  });

  it("the eraser removes every repetition represented by a polymeter cell", async () => {
    const { transport, pattern, getByTestId } = await renderWithKit();
    await dispatch(transport, {
      cmd: "set_row_length",
      args: { pattern, key: KICK, steps: 12 },
    });
    await dispatch(transport, {
      cmd: "toggle_step",
      args: { pattern, key: KICK, step: 0 },
    });
    await waitFor(() =>
      expect(getByTestId(`step-${KICK}-0`).getAttribute("aria-pressed")).toBe(
        "true",
      ),
    );
    const seeded = (await getPattern(transport, pattern)).notes.map((n) => n.id);
    expect(seeded).toHaveLength(2);
    const spy = vi.spyOn(transport, "dispatch");
    const cell = () => getByTestId(`step-${KICK}-0`);

    pointer(cell(), "pointerdown", { button: 2, clientX: 10, clientY: 10 });
    pointer(cell(), "pointermove", {
      button: 2,
      buttons: 2,
      clientX: 10,
      clientY: 20,
    });
    windowPointer("pointerup", { button: 2, clientX: 10, clientY: 20 });

    await waitFor(() => {
      const removes = spy.mock.calls
        .map(([c]) => c as { cmd: string; args: Record<string, unknown> })
        .filter((c) => c.cmd === "remove_notes");
      expect(removes).toHaveLength(1);
      expect(removes[0].args.note_ids).toEqual(expect.arrayContaining(seeded));
      expect(removes[0].args.note_ids).toHaveLength(2);
    });
  });

  it("a 12-step row shows 12 cells and toggling step 0 writes every position ≡ 0 (mod 12)", async () => {
    const { transport, pattern, getByTestId, queryAllByTestId } =
      await renderWithKit();
    const cells = (key: number) =>
      queryAllByTestId(new RegExp(`^step-${key}-\\d+$`));
    expect(cells(KICK)).toHaveLength(16);
    expect(cells(SNARE)).toHaveLength(16);

    // Row length lives in the Instrument panel's pad strip; kick is
    // the default selected pad.
    const len = await waitFor(() => getByTestId("pad-row-length"));
    fireEvent.change(len, { target: { value: "12" } });
    await waitFor(() => expect(cells(KICK)).toHaveLength(12));
    // Other rows keep the pattern length.
    expect(cells(SNARE)).toHaveLength(16);
    expect(getByTestId(`step-${KICK}-11`)).toBeTruthy();
    expect(queryAllByTestId(`step-${KICK}-12`)).toHaveLength(0);

    fireEvent.click(getByTestId(`step-${KICK}-0`));
    await waitFor(() =>
      expect(getByTestId(`step-${KICK}-0`).getAttribute("aria-pressed")).toBe(
        "true",
      ),
    );

    // Core polymeter semantics: notes at every position ≡ 0 (mod 12)
    // across the 16-step pattern → ticks 0 and 2880.
    const starts = (await getPattern(transport, pattern)).notes
      .filter((n) => n.key === KICK)
      .map((n) => n.start)
      .sort((a, b) => a - b);
    expect(starts).toEqual([0, 2880]);
  });

  it("commits swing once on change, never per input event", async () => {
    const { transport, pattern, getByTestId } = await renderWithKit();
    const spy = vi.spyOn(transport, "dispatch");
    const swing = getByTestId("swing-input");

    fireEvent.input(swing, { target: { value: "30" } });
    fireEvent.input(swing, { target: { value: "60" } });
    expect(
      spy.mock.calls.filter(
        ([c]) => (c as { cmd?: string }).cmd === "set_swing",
      ),
    ).toHaveLength(0);

    fireEvent.change(swing, { target: { value: "60" } });
    // The history scrubber also refetches list_history on each change —
    // count the edit command only.
    expect(
      spy.mock.calls.filter(
        ([c]) => (c as { cmd?: string }).cmd === "set_swing",
      ),
    ).toHaveLength(1);
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_swing",
      args: { pattern, amount: 0.6 },
    });
    await waitFor(() =>
      expect((getByTestId("swing-input") as HTMLInputElement).value).toBe("60"),
    );
  });

  it("sets the pattern length in steps via set_pattern_length", async () => {
    const { transport, pattern, getByTestId, queryAllByTestId } =
      await renderWithKit();
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.change(getByTestId("pattern-length-input"), {
      target: { value: "8" },
    });
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_pattern_length",
      args: { pattern, length_ticks: 8 * 240, resize_clips: true },
    });
    await waitFor(() =>
      expect(queryAllByTestId(/^step-36-\d+$/)).toHaveLength(8),
    );
  });

  it("shows the core's error inline when a command is rejected", async () => {
    const { getByTestId, queryByTestId } = await renderWithKit();
    expect(queryByTestId("step-error")).toBeNull();

    // 0 steps → 0 ticks, below the 240-tick minimum.
    fireEvent.change(getByTestId("pattern-length-input"), {
      target: { value: "0" },
    });
    await waitFor(() => {
      // Plain language on screen; the raw field name stays on the
      // title tooltip.
      expect(getByTestId("step-error").textContent).toContain(
        "Couldn't set the pattern length",
      );
      expect(getByTestId("step-error").title).toContain("length_ticks");
    });
  });

  it("selecting an on-cell opens the docked strip and commits vel via update_notes", async () => {
    const { transport, pattern, getByTestId, queryByTestId } =
      await renderWithKit();
    fireEvent.click(getByTestId(`step-${KICK}-0`));
    await waitFor(() =>
      expect(getByTestId(`step-${KICK}-0`).getAttribute("aria-pressed")).toBe(
        "true",
      ),
    );
    expect(queryByTestId("step-detail")).toBeNull();

    fireEvent.click(getByTestId(`step-${KICK}-0`), { shiftKey: true });
    await waitFor(() => getByTestId("step-vel-input"));

    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.change(getByTestId("step-vel-input"), {
      target: { value: "0.5" },
    });
    expect(spy).toHaveBeenCalledWith(
      expect.objectContaining({
        cmd: "update_notes",
        args: expect.objectContaining({
          pattern,
          updates: [expect.objectContaining({ vel: 0.5 })],
        }),
      }),
    );

    // Pitch commits a detune update the same way.
    fireEvent.change(getByTestId("step-pitch-input"), {
      target: { value: "-2" },
    });
    expect(spy).toHaveBeenCalledWith(
      expect.objectContaining({
        cmd: "update_notes",
        args: expect.objectContaining({
          updates: [expect.objectContaining({ detune: -2 })],
        }),
      }),
    );
  });

  it("empty project offers a New drum pattern button dispatching add_track, create_pattern, add_pattern_clip", async () => {
    const transport = new FakeTransport();
    const utils = render(() => <App transport={transport} />);
    const spy = vi.spyOn(transport, "dispatch");

    const button = await waitFor(() => utils.getByTestId("new-pattern-button"));
    fireEvent.click(button);
    await waitFor(() => utils.getByTestId("step-grid"));

    // The history scrubber refetches list_history after each change —
    // assert the edit commands only.
    const calls = spy.mock.calls.filter(
      ([c]) =>
        !["list_history", "begin_tx", "end_tx"].includes(
          (c as { cmd?: string }).cmd ?? "",
        ),
    );
    const cmds = calls.map(([c]) => (c as { cmd?: string }).cmd);
    expect(cmds.slice(0, 3)).toEqual([
      "add_track",
      "create_pattern",
      "add_pattern_clip",
    ]);
    // create_pattern targets the track add_track returned.
    const trackId = (calls[0][0] as { args: Record<string, unknown> }).args;
    expect(trackId.kind).toBe("instrument");
    expect(
      (calls[1][0] as { args: Record<string, unknown> }).args.track,
    ).toBeTruthy();
  });

  it("dropping a kit sample on a row dispatches update_pad with that row's pad id", async () => {
    const { transport, getByTestId } = await renderWithKit();
    const spy = vi.spyOn(transport, "dispatch");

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
    const pad = reply.track.kind.instrument.mode.pads.find(
      (p) => p.key === SNARE,
    );
    expect(pad).toBeTruthy();

    const row = getByTestId(`step-row-${SNARE}`);
    expect(row.textContent).toContain("snare");
    row.dispatchEvent(
      new CustomEvent(SAMPLE_DROP, { detail: "kit:crash" }),
    );

    expect(spy).toHaveBeenCalledWith({
      cmd: "update_pad",
      args: { track, pad: pad!.id, sample: "kit:crash" },
    });
    // The row label re-renders from the re-queried track, not local state.
    await waitFor(() =>
      expect(getByTestId(`step-row-${SNARE}`).textContent).toContain("crash"),
    );
  });

  it("pad_strip_add_pad_dispatches_add_pad", async () => {
    const { transport, getByTestId } = await renderWithKit();
    const { track } = await getKitPad(transport, KICK);
    const spy = vi.spyOn(transport, "dispatch");

    // The starter kit uses keys 35–70; 40 is the lowest free key ≥ 36.
    fireEvent.click(getByTestId("add-pad"));
    expect(spy).toHaveBeenCalledWith({
      cmd: "add_pad",
      args: { track, key: 40, sample: "kit:kick" },
    });
    // The new row renders from the re-queried track, not local state.
    await waitFor(() => getByTestId("step-row-40"));
    expect(getByTestId("step-row-40").textContent).toContain("kick");
  });

  it("step rows show only pad name and steps", async () => {
    const { getByTestId, queryByTestId } = await renderWithKit();

    const row = getByTestId(`step-row-${KICK}`);
    expect(getByTestId(`pad-name-${KICK}`).textContent).toBe("kick");
    expect(row.querySelector(".step-cells")).toBeTruthy();
    // Pad name button + step cells — the per-row pad controls moved to
    // the Instrument panel's strip.
    expect(row.children).toHaveLength(2);
    for (const key of [KICK, SNARE]) {
      expect(queryByTestId(`pad-choke-${key}`)).toBeNull();
      expect(queryByTestId(`pad-mode-${key}`)).toBeNull();
      expect(queryByTestId(`remove-pad-${key}`)).toBeNull();
      expect(queryByTestId(`row-length-${key}`)).toBeNull();
    }
  });

  it("step grid shows beat numbers", async () => {
    const { getByTestId } = await renderWithKit();
    const beats = getByTestId("step-beats");
    for (const n of [1, 2, 3, 4]) {
      const b = getByTestId(`beat-num-${n}`);
      expect(b.textContent).toBe(String(n));
      expect(beats.contains(b)).toBe(true);
    }
  });

  it("clicking a pad name shows its settings strip in the Instrument panel", async () => {
    const { transport, getByTestId } = await renderWithKit();
    const { pad } = await getKitPad(transport, SNARE);
    expect(pad).toBeTruthy();

    fireEvent.click(getByTestId(`pad-name-${SNARE}`));

    // The strip labels the clicked pad and offers its controls.
    await waitFor(() =>
      expect((getByTestId("pad-select") as HTMLSelectElement).value).toBe(
        pad!.id,
      ),
    );
    await waitFor(() => getByTestId("pad-param-gain_db"));
    expect(getByTestId(`pad-name-${SNARE}`).getAttribute("aria-pressed")).toBe(
      "true",
    );
    expect(
      getByTestId(`step-row-${SNARE}`).classList.contains("pad-selected"),
    ).toBe(true);
  });

  it("slicer track shows one row per slice", async () => {
    const transport = new FakeTransport();
    const pattern = await seedSlicer(transport);
    const utils = render(() => <App transport={transport} />);
    await waitFor(() => utils.getByTestId("step-grid"));

    // 3 markers on the default root 36 → rows at keys 36, 37, 38.
    const rows = utils
      .queryAllByTestId(/^step-row-\d+$/)
      .map((r) => r.getAttribute("data-testid"));
    expect(rows).toEqual(["step-row-36", "step-row-37", "step-row-38"]);
    expect(utils.getByTestId("step-row-36").textContent).toContain("Slice 1");
    expect(utils.getByTestId("step-row-37").textContent).toContain("Slice 2");
    expect(utils.getByTestId("step-row-38").textContent).toContain("Slice 3");

    // Toggling step 0 on row 2 writes the note at key 37.
    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.click(utils.getByTestId("step-37-0"));
    expect(spy).toHaveBeenCalledWith({
      cmd: "toggle_step",
      args: { pattern, key: 37, step: 0 },
    });
    await waitFor(() =>
      expect(utils.getByTestId("step-37-0").getAttribute("aria-pressed")).toBe(
        "true",
      ),
    );
  });

  it("slicer rows show only a name and steps, and no pad strip", async () => {
    const transport = new FakeTransport();
    await seedSlicer(transport);
    const utils = render(() => <App transport={transport} />);
    await waitFor(() => utils.getByTestId("step-row-36"));

    for (const key of [36, 37, 38]) {
      // Slices have no pads: the row is a plain label plus its cells.
      expect(utils.queryByTestId(`pad-name-${key}`)).toBeNull();
      expect(utils.getByTestId(`step-${key}-0`)).toBeTruthy();
    }
    // A slicer has no pads, so no add-pad row and no pad strip.
    expect(utils.queryByTestId("add-pad")).toBeNull();
    expect(utils.queryByTestId("add-pad-row")).toBeNull();
    expect(utils.queryByTestId("pad-strip")).toBeNull();
  });

  it("pad row mute and solo buttons dispatch update_pad and dim silenced rows", async () => {
    const transport = new FakeTransport();
    const { track_id } = await dispatch(transport, {
      cmd: "add_track",
      args: { kind: "instrument", preset: "starter_kit" },
    });
    const { pattern_id } = await dispatch(transport, {
      cmd: "create_pattern",
      args: { track: track_id },
    });
    await dispatch(transport, {
      cmd: "add_pattern_clip",
      args: { track: track_id, pattern: pattern_id, start: 0 },
    });
    await dispatch(transport, {
      cmd: "show",
      args: { view: "steps", target: pattern_id },
    });
    const utils = render(() => <App transport={transport} />);
    const muteKick = await waitFor(() => utils.getByTestId("pad-mute-36"));
    const soloKick = utils.getByTestId("pad-solo-36");
    const spy = vi.spyOn(transport, "dispatch");

    // Mute kick (key 36): kick row dims, snare (key 38) stays undimmed.
    fireEvent.click(muteKick);
    expect(spy).toHaveBeenCalledWith(
      expect.objectContaining({
        cmd: "update_pad",
        args: expect.objectContaining({ track: track_id, mute: true }),
      }),
    );
    await waitFor(() =>
      expect(
        utils.getByTestId("step-row-36").classList.contains("dimmed"),
      ).toBe(true),
    );
    expect(
      utils.getByTestId("step-row-38").classList.contains("dimmed"),
    ).toBe(false);

    // Unmute kick and solo kick: kick undimmed, snare dimmed.
    fireEvent.click(utils.getByTestId("pad-mute-36"));
    await waitFor(() =>
      expect(
        utils.getByTestId("step-row-36").classList.contains("dimmed"),
      ).toBe(false),
    );
    fireEvent.click(utils.getByTestId("pad-solo-36"));
    await waitFor(() =>
      expect(
        utils.getByTestId("step-row-38").classList.contains("dimmed"),
      ).toBe(true),
    );
    expect(
      utils.getByTestId("step-row-36").classList.contains("dimmed"),
    ).toBe(false);
  });

  it("with a track but no pattern the button adds a pattern and its clip at bar 1", async () => {
    const transport = new FakeTransport();
    const { track_id } = await dispatch(transport, {
      cmd: "add_track",
      args: { kind: "instrument" },
    });
    const utils = render(() => <App transport={transport} />);
    const spy = vi.spyOn(transport, "dispatch");

    const button = await waitFor(() => utils.getByTestId("new-pattern-button"));
    fireEvent.click(button);
    await waitFor(() => utils.getByTestId("step-grid"));

    // The history scrubber refetches list_history after each change —
    // assert the edit commands only.
    const calls = spy.mock.calls.filter(
      ([c]) =>
        !["list_history", "begin_tx", "end_tx"].includes(
          (c as { cmd?: string }).cmd ?? "",
        ),
    );
    const cmds = calls.map(([c]) => (c as { cmd?: string }).cmd);
    expect(cmds).toEqual(["create_pattern", "add_pattern_clip"]);
    expect(
      (calls[1][0] as { args: Record<string, unknown> }).args,
    ).toMatchObject({ track: track_id, start: 0 });
    expect((calls[0][0] as { args: Record<string, unknown> }).args.track).toBe(
      track_id,
    );
  });
});

describe("step sequencer remote-edit flashes", () => {
  /** Bind the peers store through the app's SharePanel against a
   * mutable list_peers reply — push recent_edits, then pollPeers(). */
  const mockListPeers = (
    transport: FakeTransport,
    reply: Record<string, unknown>,
  ) => {
    const real = transport.query.bind(transport);
    vi.spyOn(transport, "query").mockImplementation((q) =>
      (q as { query?: string }).query === "list_peers"
        ? Promise.resolve(reply)
        : real(q),
    );
  };

  const replyWith = () => ({
    peers: [{ peer: "peer-cc", name: "Sam", connected: true }],
    hosting: true,
    joined: false,
    following: null,
    recent_edits: [] as {
      seq: number;
      peer: string | null;
      doc_peer: string;
      agent: boolean;
      entities: string[];
    }[],
  });

  it("a pad edit rings its row and a track edit the grid, with one name tag each", async () => {
    const transport = new FakeTransport();
    await seedKit(transport);
    const reply = replyWith();
    reply.peers.push({ peer: "peer-dd", name: "Kim", connected: true });
    mockListPeers(transport, reply);
    const utils = render(() => <App transport={transport} />);
    await waitFor(() => utils.getByTestId("step-grid"));
    await waitFor(() => expect(inSession()).toBe(true));

    const { track, pad } = await getKitPad(transport, KICK);
    expect(pad).toBeDefined();

    // A remote pad edit rings its row in the peer's color and tags it.
    // The ring+fill start past the label gutter so the pad name's
    // first letter is never covered.
    reply.recent_edits = [
      {
        seq: 1,
        peer: "peer-cc",
        doc_peer: "5",
        agent: false,
        entities: [pad!.id],
      },
    ];
    pollPeers();
    await waitFor(() => utils.getByTestId(`step-flash-row-${KICK}`));
    const rowFlash = utils.getByTestId(`step-flash-row-${KICK}`);
    expect(rowFlash.getAttribute("style") ?? "").toContain(
      `inset 0 0 0 2px ${peerColor("peer-cc")}`,
    );
    expect(rowFlash.getAttribute("style") ?? "").toContain(
      "left: calc(var(--step-label-w",
    );
    expect(utils.getByTestId(`step-flash-tag-row-${KICK}`).textContent).toBe(
      "Sam",
    );

    // A track edit from the SAME peer while the row still flashes does
    // NOT also ring the grid — the row is the more precise answer.
    reply.recent_edits = [
      {
        seq: 2,
        peer: "peer-cc",
        doc_peer: "5",
        agent: false,
        entities: [track],
      },
    ];
    pollPeers();
    await new Promise((r) => setTimeout(r, 50));
    expect(utils.queryByTestId("step-flash-grid")).toBeNull();
    expect(
      utils.getByTestId("step-grid").getAttribute("style") ?? "",
    ).not.toContain("outline");
    utils.getByTestId(`step-flash-row-${KICK}`);
    expect(utils.getByTestId(`step-flash-tag-row-${KICK}`).textContent).toBe(
      "Sam",
    );

    // A DIFFERENT peer's track edit rings the grid: an outer outline
    // (no fill, nothing covered) — the overlay itself draws nothing.
    reply.recent_edits = [
      {
        seq: 3,
        peer: "peer-dd",
        doc_peer: "7",
        agent: false,
        entities: [track],
      },
    ];
    pollPeers();
    await waitFor(() => utils.getByTestId("step-flash-grid"));
    const gridFlash = utils.getByTestId("step-flash-grid");
    expect(gridFlash.getAttribute("style") ?? "").not.toContain("box-shadow");
    expect(
      utils.getByTestId("step-grid").getAttribute("style") ?? "",
    ).toContain(`outline: 2px solid ${peerColor("peer-dd")}`);
    // …and its tag sits on the beat numbers' label gutter, capped so
    // it never reaches the "1" — one tag per peer, so the row keeps
    // Sam's while the grid gets Kim's.
    const gridTag = utils.getByTestId("step-flash-tag-grid");
    expect(gridTag.textContent).toBe("Kim");
    expect(gridTag.getAttribute("style") ?? "").toContain("--step-label-w");
    expect(utils.getByTestId(`step-flash-tag-row-${KICK}`).textContent).toBe(
      "Sam",
    );

    // …and the rings go away when the flashes end (~1.5 s).
    await waitFor(
      () => expect(utils.queryByTestId("step-flash-grid")).toBeNull(),
      { timeout: 4000 },
    );
    await waitFor(
      () => expect(utils.queryByTestId(`step-flash-row-${KICK}`)).toBeNull(),
      { timeout: 4000 },
    );
  });
});
