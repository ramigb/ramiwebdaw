import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import PianoRoll from "./PianoRoll";
import { bindPeers, peerColor, pollPeers } from "./peers";
import { createMirror } from "./store";
import { FakeTransport } from "./transport/fake";

afterEach(() => {
  cleanup();
  // The peers store is module-level — drop any session a test bound.
  bindPeers(null);
});

// Canvas geometry from PianoRoll.tsx: 1 step (240 ticks) = 40 px, so
// 1 tick = 1/6 px; one key row = 16 px with key 127 at the top.
const xForTick = (t: number) => t / 6;
const yForKey = (key: number) => (127 - key) * 16 + 8; // row middle

const pointer = (
  el: Element,
  type: string,
  init: MouseEventInit & { clientX: number; clientY: number },
) => fireEvent(el, new MouseEvent(type, { bubbles: true, ...init }));

const noteLis = (root: HTMLElement) =>
  [...root.querySelectorAll('[data-testid="piano-notes"] li')].map((li) => ({
    id: li.getAttribute("data-id"),
    key: Number(li.getAttribute("data-key")),
    start: Number(li.getAttribute("data-start")),
    len: Number(li.getAttribute("data-len")),
    vel: Number(li.getAttribute("data-vel")),
  }));

const ghostLis = (root: HTMLElement) =>
  [...root.querySelectorAll('[data-testid="piano-ghosts"] li')].map((li) => ({
    key: Number(li.getAttribute("data-key")),
    start: Number(li.getAttribute("data-start")),
    len: Number(li.getAttribute("data-len")),
  }));

const perfLis = (root: HTMLElement) =>
  [...root.querySelectorAll('[data-testid="piano-perf-points"] li')].map((li) => ({
    noteId: li.getAttribute("data-note-id"),
    curve: li.getAttribute("data-curve"),
    index: Number(li.getAttribute("data-index")),
    ms: Number(li.getAttribute("data-ms")),
    value: Number(li.getAttribute("data-value")),
    x: Number(li.getAttribute("data-x")),
    y: Number(li.getAttribute("data-y")),
  }));

const calls = (
  spy: { mock: { calls: unknown[][] } },
  cmd: string,
): { cmd: string; args: Record<string, unknown> }[] =>
  spy.mock.calls
    .map(([c]) => c as { cmd: string; args: Record<string, unknown> })
    .filter((c) => c.cmd === cmd);

/** Track + one-bar pattern, like the rdaw-headless starter project. */
const seedProject = async (transport: FakeTransport) => {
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
  return { trackId, patternId };
};

const renderRoll = async () => {
  const transport = new FakeTransport();
  const { trackId, patternId } = await seedProject(transport);
  const Harness = () => {
    const context = createMirror(transport);
    return <PianoRoll transport={transport} context={context} />;
  };
  const utils = render(() => <Harness />);
  await waitFor(() => utils.getByTestId("piano-canvas"));
  return { transport, trackId, patternId, ...utils };
};

const renderApp = async () => {
  const transport = new FakeTransport();
  const { trackId, patternId } = await seedProject(transport);
  const utils = render(() => <App transport={transport} />);
  await waitFor(() => utils.getByTestId("step-grid"));
  return { transport, trackId, patternId, ...utils };
};

describe("Piano view", () => {
  it("F7 shows the piano roll and F6 returns to the steps view (via show)", async () => {
    const { transport, getByTestId, queryByTestId } = await renderApp();
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.keyDown(window, { key: "F7" });
    expect(spy).toHaveBeenCalledWith({
      cmd: "show",
      args: { view: "piano" },
    });
    await waitFor(() => getByTestId("piano-canvas"));
    expect(queryByTestId("step-sequencer")).toBeNull();

    fireEvent.keyDown(window, { key: "F6" });
    expect(spy).toHaveBeenCalledWith({
      cmd: "show",
      args: { view: "steps" },
    });
    await waitFor(() => getByTestId("step-sequencer"));
    expect(queryByTestId("piano-roll")).toBeNull();
  });

  it("click on empty space adds one snapped note via add_notes", async () => {
    const { transport, getByTestId } = await renderRoll();
    const spy = vi.spyOn(transport, "dispatch");
    const canvas = getByTestId("piano-canvas");

    pointer(canvas, "pointerdown", { clientX: 80, clientY: yForKey(36) });
    pointer(canvas, "pointerup", { clientX: 80, clientY: yForKey(36) });

    await waitFor(() => expect(calls(spy, "add_notes")).toHaveLength(1));
    expect(calls(spy, "add_notes")[0].args).toMatchObject({
      notes: [{ key: 36, start: 480, len: 240, vel: 0.8 }],
    });
    await waitFor(() =>
      expect(
        noteLis(getByTestId("piano-roll")).some(
          (n) => n.key === 36 && n.start === 480,
        ),
      ).toBe(true),
    );
  });

  it("drawing past halfway in a step snaps to the start of that hovered step", async () => {
    const { transport, getByTestId } = await renderRoll();
    const spy = vi.spyOn(transport, "dispatch");
    const canvas = getByTestId("piano-canvas");

    // Step 0 is x ∈ [0, 40); clicking at x=32 (80% across step 0) must
    // snap to tick 0, not tick 240.
    pointer(canvas, "pointerdown", { clientX: 32, clientY: yForKey(60) });
    pointer(canvas, "pointerup", { clientX: 32, clientY: yForKey(60) });

    await waitFor(() => expect(calls(spy, "add_notes")).toHaveLength(1));
    expect(calls(spy, "add_notes")[0].args).toMatchObject({
      notes: [{ key: 60, start: 0, len: 240, vel: 0.8 }],
    });
  });

  it("the toolbar exposes Select, Pencil and Eraser; Select never draws and marquee-selects", async () => {
    const { transport, patternId, getByTestId } = await renderRoll();
    await transport.dispatch({
      cmd: "add_notes",
      args: {
        pattern: patternId,
        notes: [{ key: 60, start: 0, len: 240 }],
      },
    });
    await waitFor(() =>
      expect(noteLis(getByTestId("piano-roll"))).toHaveLength(1),
    );
    const canvas = getByTestId("piano-canvas");
    const selectBtn = getByTestId("piano-tool-select") as HTMLButtonElement;
    const pencilBtn = getByTestId("piano-tool-pencil") as HTMLButtonElement;
    const eraseBtn = getByTestId("piano-tool-erase") as HTMLButtonElement;
    expect(pencilBtn.getAttribute("aria-pressed")).toBe("true");
    expect(selectBtn.getAttribute("aria-pressed")).toBe("false");
    expect(eraseBtn.getAttribute("aria-pressed")).toBe("false");
    expect(canvas.getAttribute("data-tool")).toBe("pencil");

    fireEvent.click(selectBtn);
    expect(selectBtn.getAttribute("aria-pressed")).toBe("true");
    expect(canvas.getAttribute("data-tool")).toBe("select");
    const spy = vi.spyOn(transport, "dispatch");

    // A plain empty-space click in Select is only a selection gesture:
    // crucially, it must not draw a note.
    pointer(canvas, "pointerdown", { clientX: 120, clientY: 1200 });
    pointer(canvas, "pointerup", { clientX: 120, clientY: 1200 });
    await new Promise((r) => setTimeout(r, 20));
    expect(calls(spy, "add_notes")).toHaveLength(0);

    // Dragging empty space still marquee-selects: the note under the
    // rectangle arms the selection-aware Delete button.
    const deleteBtn = getByTestId("piano-delete") as HTMLButtonElement;
    expect(deleteBtn.disabled).toBe(true);
    pointer(canvas, "pointerdown", { clientX: 120, clientY: 1200 });
    pointer(canvas, "pointermove", { clientX: 10, clientY: yForKey(60) });
    pointer(canvas, "pointerup", { clientX: 10, clientY: yForKey(60) });
    await waitFor(() => expect(deleteBtn.disabled).toBe(false));
    expect(calls(spy, "add_notes")).toHaveLength(0);
  });

  it("V, P and E switch the piano tools without touching project state", async () => {
    const { transport, getByTestId } = await renderRoll();
    const spy = vi.spyOn(transport, "dispatch");
    const root = getByTestId("piano-roll");

    fireEvent.keyDown(root, { key: "v" });
    expect(getByTestId("piano-tool-select").getAttribute("aria-pressed")).toBe(
      "true",
    );
    fireEvent.keyDown(root, { key: "e" });
    expect(getByTestId("piano-tool-erase").getAttribute("aria-pressed")).toBe(
      "true",
    );
    fireEvent.keyDown(root, { key: "p" });
    expect(getByTestId("piano-tool-pencil").getAttribute("aria-pressed")).toBe(
      "true",
    );
    await new Promise((r) => setTimeout(r, 20));
    for (const cmd of ["add_notes", "update_notes", "remove_notes"]) {
      expect(calls(spy, cmd)).toHaveLength(0);
    }
  });

  it("the eraser tool removes a note with a left click in one remove_notes", async () => {
    const { transport, patternId, getByTestId } = await renderRoll();
    const ar = await transport.dispatch({
      cmd: "add_notes",
      args: {
        pattern: patternId,
        notes: [{ key: 60, start: 0, len: 240 }],
      },
    });
    const noteId = (ar.ok ? ar.value : {}) as { note_ids: string[] };
    await waitFor(() =>
      expect(noteLis(getByTestId("piano-roll"))).toHaveLength(1),
    );
    fireEvent.click(getByTestId("piano-tool-erase"));
    const spy = vi.spyOn(transport, "dispatch");
    const canvas = getByTestId("piano-canvas");
    expect(canvas.getAttribute("data-tool")).toBe("erase");

    pointer(canvas, "pointerdown", { clientX: 10, clientY: yForKey(60) });
    pointer(canvas, "pointerup", { clientX: 10, clientY: yForKey(60) });

    await waitFor(() => expect(calls(spy, "remove_notes")).toHaveLength(1));
    expect(calls(spy, "remove_notes")[0].args).toEqual({
      pattern: patternId,
      note_ids: [noteId.note_ids[0]],
    });
    await waitFor(() =>
      expect(noteLis(getByTestId("piano-roll"))).toHaveLength(0),
    );
  });

  it("right-clicking a note removes it via remove_notes", async () => {
    const { transport, patternId, getByTestId } = await renderRoll();
    const ar = await transport.dispatch({
      cmd: "add_notes",
      args: {
        pattern: patternId,
        notes: [{ key: 60, start: 0, len: 240 }],
      },
    });
    const noteId = (ar.ok ? ar.value : {}) as { note_ids: string[] };
    await waitFor(() =>
      expect(noteLis(getByTestId("piano-roll"))).toHaveLength(1),
    );
    const spy = vi.spyOn(transport, "dispatch");
    const canvas = getByTestId("piano-canvas");

    pointer(canvas, "pointerdown", {
      button: 2,
      clientX: 10,
      clientY: yForKey(60),
    });
    fireEvent.contextMenu(canvas, { clientX: 10, clientY: yForKey(60) });
    pointer(canvas, "pointerup", {
      button: 2,
      clientX: 10,
      clientY: yForKey(60),
    });
    await waitFor(() => expect(calls(spy, "remove_notes")).toHaveLength(1));
    expect(calls(spy, "remove_notes")[0].args).toEqual({
      pattern: patternId,
      note_ids: [noteId.note_ids[0]],
    });
  });

  it("holding right-click and dragging down over notes erases them in one remove_notes commit", async () => {
    const { transport, patternId, getByTestId } = await renderRoll();
    const ar = await transport.dispatch({
      cmd: "add_notes",
      args: {
        pattern: patternId,
        notes: [
          { key: 60, start: 0, len: 240 },
          { key: 58, start: 0, len: 240 },
        ],
      },
    });
    const noteIds = (ar.ok ? ar.value : {}) as { note_ids: string[] };
    await waitFor(() =>
      expect(noteLis(getByTestId("piano-roll"))).toHaveLength(2),
    );
    const spy = vi.spyOn(transport, "dispatch");
    const canvas = getByTestId("piano-canvas");

    pointer(canvas, "pointerdown", {
      button: 2,
      clientX: 10,
      clientY: yForKey(60),
    });
    pointer(canvas, "pointermove", {
      button: 2,
      buttons: 2,
      clientX: 10,
      clientY: yForKey(58),
    });
    expect(calls(spy, "remove_notes")).toHaveLength(0);
    pointer(canvas, "pointerup", {
      button: 2,
      clientX: 10,
      clientY: yForKey(58),
    });

    await waitFor(() => expect(calls(spy, "remove_notes")).toHaveLength(1));
    expect(calls(spy, "remove_notes")[0].args.pattern).toBe(patternId);
    expect(calls(spy, "remove_notes")[0].args.note_ids).toEqual(
      expect.arrayContaining(noteIds.note_ids),
    );
    expect(calls(spy, "remove_notes")[0].args.note_ids).toHaveLength(2);
    await waitFor(() =>
      expect(noteLis(getByTestId("piano-roll"))).toHaveLength(0),
    );
  });

  it("canvas cursor switches between draw, move, and resize on hover", async () => {
    const { transport, patternId, getByTestId } = await renderRoll();
    await transport.dispatch({
      cmd: "add_notes",
      args: {
        pattern: patternId,
        notes: [{ key: 60, start: 0, len: 240 }],
      },
    });
    await waitFor(() =>
      expect(noteLis(getByTestId("piano-roll"))).toHaveLength(1),
    );
    const canvas = getByTestId("piano-canvas");
    const y = yForKey(60);

    // Empty space → draw (pen)
    pointer(canvas, "pointermove", { clientX: 100, clientY: y });
    expect(canvas.getAttribute("data-cursor")).toBe("draw");

    // Note body → move
    pointer(canvas, "pointermove", { clientX: 10, clientY: y });
    expect(canvas.getAttribute("data-cursor")).toBe("move");

    // Note right edge (x=38 of 0..40) → resize
    pointer(canvas, "pointermove", { clientX: 38, clientY: y });
    expect(canvas.getAttribute("data-cursor")).toBe("resize");
  });

  it("Alt-click adds a note at the unsnapped tick", async () => {
    const { transport, getByTestId } = await renderRoll();
    const spy = vi.spyOn(transport, "dispatch");
    const canvas = getByTestId("piano-canvas");

    pointer(canvas, "pointerdown", {
      clientX: 41,
      clientY: yForKey(38),
      altKey: true,
    });
    pointer(canvas, "pointerup", {
      clientX: 41,
      clientY: yForKey(38),
      altKey: true,
    });

    await waitFor(() => expect(calls(spy, "add_notes")).toHaveLength(1));
    expect(calls(spy, "add_notes")[0].args).toMatchObject({
      notes: [{ key: 38, start: 246, len: 240, vel: 0.8 }],
    });
  });

  it("dragging a note body commits exactly one update_notes on release", async () => {
    const { transport, patternId, getByTestId } = await renderRoll();
    const ar = await transport.dispatch({
      cmd: "add_notes",
      args: {
        pattern: patternId,
        notes: [{ key: 36, start: 0, len: 240 }],
      },
    });
    const noteId = (ar.ok ? ar.value : {}) as { note_ids: string[] };
    await waitFor(() =>
      expect(noteLis(getByTestId("piano-roll"))).toHaveLength(1),
    );
    const spy = vi.spyOn(transport, "dispatch");
    const canvas = getByTestId("piano-canvas");
    const y = yForKey(36);

    pointer(canvas, "pointerdown", { clientX: 5, clientY: y });
    pointer(canvas, "pointermove", { clientX: 20, clientY: y });
    pointer(canvas, "pointermove", { clientX: 45, clientY: y });
    pointer(canvas, "pointerup", { clientX: 45, clientY: y });

    // No rubbery bounce-back: the released position stays on screen while
    // the commit round-trip catches up (previously the stale mirror flashed
    // the note back at tick 0 for a fraction of a second).
    expect(
      noteLis(getByTestId("piano-roll")).find(
        (n) => n.id === noteId.note_ids[0],
      )?.start,
    ).toBe(240);

    await waitFor(() => expect(calls(spy, "update_notes")).toHaveLength(1));
    expect(calls(spy, "update_notes")[0].args).toEqual({
      pattern: patternId,
      updates: [{ id: noteId.note_ids[0], start: 240 }],
    });
  });

  it("dragging with Alt moves by the unsnapped delta", async () => {
    const { transport, patternId, getByTestId } = await renderRoll();
    const ar = await transport.dispatch({
      cmd: "add_notes",
      args: {
        pattern: patternId,
        notes: [{ key: 36, start: 0, len: 240 }],
      },
    });
    const noteId = (ar.ok ? ar.value : {}) as { note_ids: string[] };
    await waitFor(() =>
      expect(noteLis(getByTestId("piano-roll"))).toHaveLength(1),
    );
    const spy = vi.spyOn(transport, "dispatch");
    const canvas = getByTestId("piano-canvas");
    const y = yForKey(36);

    // 7 px right = 42 ticks — that snaps to 0 at the 1/16 grid, so only
    // Alt makes this a real move.
    pointer(canvas, "pointerdown", { clientX: 5, clientY: y });
    pointer(canvas, "pointermove", {
      clientX: 12,
      clientY: y,
      altKey: true,
    });
    pointer(canvas, "pointerup", { clientX: 12, clientY: y, altKey: true });

    await waitFor(() => expect(calls(spy, "update_notes")).toHaveLength(1));
    expect(calls(spy, "update_notes")[0].args).toEqual({
      pattern: patternId,
      updates: [{ id: noteId.note_ids[0], start: 42 }],
    });
  });

  it("dragging the right edge resizes, committed as one update_notes", async () => {
    const { transport, patternId, getByTestId } = await renderRoll();
    const ar = await transport.dispatch({
      cmd: "add_notes",
      args: {
        pattern: patternId,
        notes: [{ key: 36, start: 0, len: 240 }],
      },
    });
    const noteId = (ar.ok ? ar.value : {}) as { note_ids: string[] };
    await waitFor(() =>
      expect(noteLis(getByTestId("piano-roll"))).toHaveLength(1),
    );
    const spy = vi.spyOn(transport, "dispatch");
    const canvas = getByTestId("piano-canvas");
    const y = yForKey(36);

    // The note spans x 0–40; its right edge is the 6 px before x=40.
    pointer(canvas, "pointerdown", { clientX: 38, clientY: y });
    pointer(canvas, "pointermove", { clientX: 78, clientY: y });
    pointer(canvas, "pointerup", { clientX: 78, clientY: y });

    await waitFor(() => expect(calls(spy, "update_notes")).toHaveLength(1));
    expect(calls(spy, "update_notes")[0].args).toEqual({
      pattern: patternId,
      updates: [{ id: noteId.note_ids[0], len: 480 }],
    });
  });

  it("marquee-drag selects notes and Delete removes them in one remove_notes", async () => {
    const { transport, patternId, getByTestId } = await renderRoll();
    const ar = await transport.dispatch({
      cmd: "add_notes",
      args: {
        pattern: patternId,
        notes: [
          { key: 36, start: 0, len: 240 },
          { key: 38, start: 480, len: 240 },
        ],
      },
    });
    const ids = (ar.ok ? ar.value : {}) as { note_ids: string[] };
    await waitFor(() =>
      expect(noteLis(getByTestId("piano-roll"))).toHaveLength(2),
    );
    const spy = vi.spyOn(transport, "dispatch");
    const canvas = getByTestId("piano-canvas");

    // Drag a marquee from empty space over both notes.
    pointer(canvas, "pointerdown", { clientX: 200, clientY: 1200 });
    pointer(canvas, "pointermove", { clientX: 10, clientY: 1500 });
    pointer(canvas, "pointerup", { clientX: 10, clientY: 1500 });
    expect(calls(spy, "add_notes")).toHaveLength(0);

    fireEvent.keyDown(getByTestId("piano-roll"), { key: "Delete" });
    await waitFor(() => expect(calls(spy, "remove_notes")).toHaveLength(1));
    expect(calls(spy, "remove_notes")[0].args).toEqual({
      pattern: patternId,
      note_ids: expect.arrayContaining(ids.note_ids),
    });
    await waitFor(() =>
      expect(noteLis(getByTestId("piano-roll"))).toHaveLength(0),
    );
  });

  it("click selects a note; Delete removes it via remove_notes", async () => {
    const { transport, patternId, getByTestId } = await renderRoll();
    const ar = await transport.dispatch({
      cmd: "add_notes",
      args: {
        pattern: patternId,
        notes: [{ key: 36, start: 0, len: 240 }],
      },
    });
    const noteId = (ar.ok ? ar.value : {}) as { note_ids: string[] };
    await waitFor(() =>
      expect(noteLis(getByTestId("piano-roll"))).toHaveLength(1),
    );
    const spy = vi.spyOn(transport, "dispatch");
    const canvas = getByTestId("piano-canvas");

    const y = yForKey(36);
    pointer(canvas, "pointerdown", { clientX: 5, clientY: y });
    pointer(canvas, "pointerup", { clientX: 5, clientY: y });
    // A plain click on a note selects only — no writes.
    expect(calls(spy, "update_notes")).toHaveLength(0);
    expect(calls(spy, "remove_notes")).toHaveLength(0);

    fireEvent.keyDown(getByTestId("piano-roll"), { key: "Delete" });
    await waitFor(() => expect(calls(spy, "remove_notes")).toHaveLength(1));
    expect(calls(spy, "remove_notes")[0].args).toEqual({
      pattern: patternId,
      note_ids: [noteId.note_ids[0]],
    });
  });

  it("Ctrl+D duplicates the selection right after itself via add_notes", async () => {
    const { transport, patternId, getByTestId } = await renderRoll();
    await transport.dispatch({
      cmd: "add_notes",
      args: {
        pattern: patternId,
        notes: [{ key: 36, start: 0, len: 240 }],
      },
    });
    await waitFor(() =>
      expect(noteLis(getByTestId("piano-roll"))).toHaveLength(1),
    );
    const spy = vi.spyOn(transport, "dispatch");
    const canvas = getByTestId("piano-canvas");
    const y = yForKey(36);

    pointer(canvas, "pointerdown", { clientX: 5, clientY: y });
    pointer(canvas, "pointerup", { clientX: 5, clientY: y });
    fireEvent.keyDown(getByTestId("piano-roll"), {
      key: "d",
      ctrlKey: true,
    });

    await waitFor(() => expect(calls(spy, "add_notes")).toHaveLength(1));
    expect(calls(spy, "add_notes")[0].args).toMatchObject({
      pattern: patternId,
      notes: [{ key: 36, start: 240, len: 240 }],
    });
    await waitFor(() =>
      expect(noteLis(getByTestId("piano-roll"))).toHaveLength(2),
    );
  });

  it("Ctrl+A selects every note, so Delete then removes them all", async () => {
    const { transport, patternId, getByTestId } = await renderRoll();
    await transport.dispatch({
      cmd: "add_notes",
      args: {
        pattern: patternId,
        notes: [
          { key: 36, start: 0, len: 240 },
          { key: 60, start: 960, len: 240 },
        ],
      },
    });
    await waitFor(() =>
      expect(noteLis(getByTestId("piano-roll"))).toHaveLength(2),
    );
    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.keyDown(getByTestId("piano-roll"), { key: "a", ctrlKey: true });
    fireEvent.keyDown(getByTestId("piano-roll"), { key: "Delete" });
    await waitFor(() => expect(calls(spy, "remove_notes")).toHaveLength(1));
    expect(
      (calls(spy, "remove_notes")[0].args.note_ids as string[]).length,
    ).toBe(2);
  });

  it("dragging a velocity bar commits exactly one update_notes with the new vel", async () => {
    const { transport, patternId, getByTestId } = await renderRoll();
    const ar = await transport.dispatch({
      cmd: "add_notes",
      args: {
        pattern: patternId,
        notes: [{ key: 36, start: 0, len: 240, vel: 0.8 }],
      },
    });
    const noteId = (ar.ok ? ar.value : {}) as { note_ids: string[] };
    await waitFor(() =>
      expect(noteLis(getByTestId("piano-roll"))).toHaveLength(1),
    );
    const spy = vi.spyOn(transport, "dispatch");
    const velCanvas = getByTestId("piano-vel-canvas");

    // The lane is 72 px tall so dy=+18 lowers vel by 0.25 → 0.55.
    pointer(velCanvas, "pointerdown", { clientX: 5, clientY: 40 });
    pointer(velCanvas, "pointermove", { clientX: 5, clientY: 58 });
    // Local preview already shows the new vel before the commit.
    await waitFor(() =>
      expect(noteLis(getByTestId("piano-roll"))[0].vel).toBe(0.55),
    );
    pointer(velCanvas, "pointerup", { clientX: 5, clientY: 58 });

    await waitFor(() => expect(calls(spy, "update_notes")).toHaveLength(1));
    expect(calls(spy, "update_notes")[0].args).toEqual({
      pattern: patternId,
      updates: [{ id: noteId.note_ids[0], vel: 0.55 }],
    });
    await waitFor(() =>
      expect(noteLis(getByTestId("piano-roll"))[0].vel).toBe(0.55),
    );
  });

  it("dragging one selected velocity bar shifts all selected notes by the same clamped delta in one update_notes", async () => {
    const { transport, patternId, getByTestId } = await renderRoll();
    const ar = await transport.dispatch({
      cmd: "add_notes",
      args: {
        pattern: patternId,
        notes: [
          { key: 36, start: 0, len: 240, vel: 0.9 },
          { key: 38, start: 480, len: 240, vel: 0.2 },
        ],
      },
    });
    const ids = (ar.ok ? ar.value : {}) as { note_ids: string[] };
    await waitFor(() =>
      expect(noteLis(getByTestId("piano-roll"))).toHaveLength(2),
    );
    const canvas = getByTestId("piano-canvas");
    // Click note 1, then shift-click note 2 → both selected.
    pointer(canvas, "pointerdown", { clientX: 5, clientY: yForKey(36) });
    pointer(canvas, "pointerup", { clientX: 5, clientY: yForKey(36) });
    pointer(canvas, "pointerdown", {
      clientX: 85,
      clientY: yForKey(38),
      shiftKey: true,
    });
    pointer(canvas, "pointerup", {
      clientX: 85,
      clientY: yForKey(38),
      shiftKey: true,
    });

    const spy = vi.spyOn(transport, "dispatch");
    const velCanvas = getByTestId("piano-vel-canvas");
    // Drag note 2's bar up 36 px → +0.5 for every selected note:
    // 0.9 clamps to 1, 0.2 becomes 0.7.
    pointer(velCanvas, "pointerdown", { clientX: 85, clientY: 50 });
    pointer(velCanvas, "pointermove", { clientX: 85, clientY: 14 });
    pointer(velCanvas, "pointerup", { clientX: 85, clientY: 14 });

    await waitFor(() => expect(calls(spy, "update_notes")).toHaveLength(1));
    expect(calls(spy, "update_notes")[0].args).toEqual({
      pattern: patternId,
      updates: [
        { id: ids.note_ids[0], vel: 1 },
        { id: ids.note_ids[1], vel: 0.7 },
      ],
    });
  });

  it("dragging a bend point previews it and commits one set_performance on release", async () => {
    const { transport, patternId, getByTestId } = await renderRoll();
    const ar = await transport.dispatch({
      cmd: "add_notes",
      args: {
        pattern: patternId,
        notes: [{ key: 60, start: 0, len: 240 }],
      },
    });
    const noteId = ((ar.ok ? ar.value : {}) as { note_ids: string[] }).note_ids[0];
    await transport.dispatch({
      cmd: "set_performance",
      args: {
        pattern: patternId,
        notes: [
          {
            id: noteId,
            gestures: {
              bend: [
                [0, -80],
                [90, 0],
              ],
            },
          },
        ],
      },
    });
    const root = getByTestId("piano-roll");
    await waitFor(() => expect(noteLis(root)).toHaveLength(1));
    const grid = getByTestId("piano-canvas");
    pointer(grid, "pointerdown", { clientX: 10, clientY: yForKey(60) });
    pointer(grid, "pointerup", { clientX: 10, clientY: yForKey(60) });
    await waitFor(() => expect(perfLis(root)).toHaveLength(2));

    const first = perfLis(root).find((p) => p.curve === "bend" && p.index === 0);
    expect(first).toBeDefined();
    fireEvent.click(getByTestId("piano-lane-switch"));
    const lane = getByTestId("piano-performance-canvas");
    const spy = vi.spyOn(transport, "dispatch");
    pointer(lane, "pointerdown", { clientX: first!.x, clientY: first!.y });
    pointer(lane, "pointermove", { clientX: first!.x + 12, clientY: first!.y - 8 });
    await waitFor(() => {
      const moving = perfLis(root).find((p) => p.curve === "bend" && p.index === 0);
      expect(moving?.ms).toBeGreaterThan(0);
    });
    expect(calls(spy, "set_performance")).toHaveLength(0);
    pointer(lane, "pointerup", { clientX: first!.x + 12, clientY: first!.y - 8 });

    await waitFor(() => expect(calls(spy, "set_performance")).toHaveLength(1));
    const sent = calls(spy, "set_performance")[0].args.notes as {
      id: string;
      gestures: { bend: [number, number][] };
    }[];
    expect(sent).toHaveLength(1);
    expect(sent[0].id).toBe(noteId);
    expect(sent[0].gestures.bend).toHaveLength(2);
    expect(sent[0].gestures.bend[0][0]).toBeGreaterThan(0);
    expect(sent[0].gestures.bend[0][1]).toBeGreaterThan(-80);
  });

  it("double-click adds a performance point and right-click removes one", async () => {
    const { transport, patternId, getByTestId } = await renderRoll();
    const ar = await transport.dispatch({
      cmd: "add_notes",
      args: {
        pattern: patternId,
        notes: [{ key: 60, start: 0, len: 240 }],
      },
    });
    const noteId = ((ar.ok ? ar.value : {}) as { note_ids: string[] }).note_ids[0];
    await transport.dispatch({
      cmd: "set_performance",
      args: {
        pattern: patternId,
        notes: [{ id: noteId, gestures: { bend: [[0, -80]] } }],
      },
    });
    const root = getByTestId("piano-roll");
    await waitFor(() => expect(noteLis(root)).toHaveLength(1));
    const grid = getByTestId("piano-canvas");
    pointer(grid, "pointerdown", { clientX: 10, clientY: yForKey(60) });
    pointer(grid, "pointerup", { clientX: 10, clientY: yForKey(60) });
    await waitFor(() => expect(perfLis(root)).toHaveLength(1));

    fireEvent.click(getByTestId("piano-lane-switch"));
    const lane = getByTestId("piano-performance-canvas");
    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.dblClick(lane, { clientX: 70, clientY: 20 });
    await waitFor(() => expect(calls(spy, "set_performance")).toHaveLength(1));
    let sent = calls(spy, "set_performance")[0].args.notes as {
      gestures: { bend: [number, number][] };
    }[];
    expect(sent[0].gestures.bend).toHaveLength(2);
    await waitFor(() => expect(perfLis(root)).toHaveLength(2));

    const first = perfLis(root).find((p) => p.curve === "bend" && p.index === 0);
    expect(first).toBeDefined();
    pointer(lane, "pointerdown", {
      button: 2,
      clientX: first!.x,
      clientY: first!.y,
    });
    await waitFor(() => expect(calls(spy, "set_performance")).toHaveLength(2));
    sent = calls(spy, "set_performance")[1].args.notes as {
      gestures: { bend: [number, number][] };
    }[];
    expect(sent[0].gestures.bend).toHaveLength(1);
  });

  it("the vibrato depth field commits one set_performance for the selected note", async () => {
    const { transport, patternId, getByTestId } = await renderRoll();
    const ar = await transport.dispatch({
      cmd: "add_notes",
      args: {
        pattern: patternId,
        notes: [{ key: 60, start: 0, len: 240 }],
      },
    });
    const noteId = ((ar.ok ? ar.value : {}) as { note_ids: string[] }).note_ids[0];
    const root = getByTestId("piano-roll");
    await waitFor(() => expect(noteLis(root)).toHaveLength(1));
    const grid = getByTestId("piano-canvas");
    pointer(grid, "pointerdown", { clientX: 10, clientY: yForKey(60) });
    pointer(grid, "pointerup", { clientX: 10, clientY: yForKey(60) });
    fireEvent.click(getByTestId("piano-lane-switch"));
    await waitFor(() => getByTestId("piano-vibrato-fields"));

    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.change(getByTestId("piano-vibrato-depth"), {
      target: { value: "30" },
    });
    await waitFor(() => expect(calls(spy, "set_performance")).toHaveLength(1));
    const sent = calls(spy, "set_performance")[0].args.notes as {
      id: string;
      gestures: { vibrato?: { rate_hz: number; depth_cents: number; delay_ms: number } };
    }[];
    expect(sent[0].id).toBe(noteId);
    expect(sent[0].gestures.vibrato).toMatchObject({
      rate_hz: 5.5,
      depth_cents: 30,
      delay_ms: 0,
    });
  });

  it("Clear removes the selected note's performance entry with gestures null", async () => {
    const { transport, patternId, getByTestId } = await renderRoll();
    const ar = await transport.dispatch({
      cmd: "add_notes",
      args: {
        pattern: patternId,
        notes: [{ key: 60, start: 0, len: 240 }],
      },
    });
    const noteId = ((ar.ok ? ar.value : {}) as { note_ids: string[] }).note_ids[0];
    await transport.dispatch({
      cmd: "set_performance",
      args: {
        pattern: patternId,
        notes: [{ id: noteId, gestures: { bend: [[0, -80]] } }],
      },
    });
    const root = getByTestId("piano-roll");
    await waitFor(() => expect(noteLis(root)).toHaveLength(1));
    const grid = getByTestId("piano-canvas");
    pointer(grid, "pointerdown", { clientX: 10, clientY: yForKey(60) });
    pointer(grid, "pointerup", { clientX: 10, clientY: yForKey(60) });
    await waitFor(() => expect(perfLis(root)).toHaveLength(1));

    fireEvent.click(getByTestId("piano-lane-switch"));
    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.click(getByTestId("piano-performance-clear"));
    await waitFor(() => expect(calls(spy, "set_performance")).toHaveLength(1));
    const sent = calls(spy, "set_performance")[0].args.notes as {
      id: string;
      gestures: unknown;
    }[];
    expect(sent).toEqual([{ id: noteId, gestures: null }]);
  });

  it("shows ghost notes from another pattern on the same track and ignores clicks on them", async () => {
    const { transport, trackId, patternId, getByTestId } = await renderRoll();
    const pr = await transport.dispatch({
      cmd: "create_pattern",
      args: { track: trackId },
    });
    const ghostId = pr.ok
      ? (pr.value as { pattern_id?: string }).pattern_id
      : undefined;
    if (ghostId === undefined) throw new Error("create_pattern failed");
    await transport.dispatch({
      cmd: "add_notes",
      args: {
        pattern: ghostId,
        notes: [{ key: 50, start: 960, len: 480, vel: 0.5 }],
      },
    });

    const root = getByTestId("piano-roll");
    await waitFor(() =>
      expect(ghostLis(root)).toEqual([{ key: 50, start: 960, len: 480 }]),
    );
    // The ghost is not part of the editable note list.
    expect(noteLis(root)).toHaveLength(0);

    const spy = vi.spyOn(transport, "dispatch");
    const canvas = getByTestId("piano-canvas");
    // A click on the ghost's grid position dispatches nothing — no
    // add, no update, no remove.
    const pos = { clientX: xForTick(960) + 10, clientY: yForKey(50) };
    pointer(canvas, "pointerdown", pos);
    pointer(canvas, "pointerup", pos);
    await waitFor(() => expect(ghostLis(root)).toHaveLength(1));
    expect(calls(spy, "add_notes")).toHaveLength(0);
    expect(calls(spy, "update_notes")).toHaveLength(0);
    expect(calls(spy, "remove_notes")).toHaveLength(0);
    // The Ghosts toggle hides them (UI-local, no dispatch).
    fireEvent.click(getByTestId("piano-ghosts-toggle"));
    await waitFor(() =>
      expect(root.querySelector('[data-testid="piano-ghosts"]')).toBeNull(),
    );
    expect(calls(spy, "add_notes")).toHaveLength(0);
    // The open pattern is still the first slot's, untouched.
    expect(patternId).not.toBe(ghostId);
  });

  it("exposes the project key's pitch classes and follows set_key", async () => {
    const { transport, getByTestId } = await renderRoll();
    const root = getByTestId("piano-roll");

    // Default key C minor → pitch classes 0,2,3,5,7,8,10, root C (0).
    await waitFor(() =>
      expect(root.getAttribute("data-scale-pcs")).toBe("0,2,3,5,7,8,10"),
    );
    expect(root.getAttribute("data-scale-root")).toBe("0");

    await transport.dispatch({
      cmd: "set_key",
      args: { root: "A", scale: "minor" },
    });
    await waitFor(() =>
      expect(root.getAttribute("data-scale-pcs")).toBe("0,2,4,5,7,9,11"),
    );
    expect(root.getAttribute("data-scale-root")).toBe("9");
  });

  it("piano and steps show the same pattern's notes", async () => {
    const { transport, patternId, getByTestId } = await renderApp();
    await transport.dispatch({
      cmd: "add_notes",
      args: {
        pattern: patternId,
        notes: [{ key: 36, start: 480, len: 240 }],
      },
    });
    fireEvent.keyDown(window, { key: "F7" });
    await waitFor(() => getByTestId("piano-canvas"));
    await waitFor(() =>
      expect(
        noteLis(getByTestId("piano-roll")).some(
          (n) => n.key === 36 && n.start === 480,
        ),
      ).toBe(true),
    );
    fireEvent.keyDown(window, { key: "F6" });
    await waitFor(() => getByTestId("step-36-2"));
  });

  it("a note drag while previewing a moment dispatches nothing", async () => {
    const transport = new FakeTransport();
    const { patternId } = await seedProject(transport);
    await transport.dispatch({
      cmd: "add_notes",
      args: {
        pattern: patternId,
        notes: [{ key: 36, start: 0, len: 240 }],
      },
    });
    let mirror!: ReturnType<typeof createMirror>;
    const Harness = () => {
      const context = createMirror(transport);
      mirror = context;
      return <PianoRoll transport={transport} context={context} />;
    };
    const { getByTestId } = render(() => <Harness />);
    await waitFor(() => getByTestId("piano-canvas"));
    await waitFor(() =>
      expect(noteLis(getByTestId("piano-roll"))).toHaveLength(1),
    );

    // Preview the add_notes moment — its snapshot still holds the
    // pattern, so the roll renders read-only instead of going empty.
    // preview_moment replies changed:false → manual mirror refresh.
    await transport.dispatch({
      cmd: "preview_moment",
      args: { moment: "2@fake" },
    });
    mirror.refresh();
    await waitFor(() => expect(mirror()?.previewing).toBe("2@fake"));

    const spy = vi.spyOn(transport, "dispatch");
    const canvas = getByTestId("piano-canvas");
    const y = yForKey(36);
    pointer(canvas, "pointerdown", { clientX: 5, clientY: y });
    pointer(canvas, "pointermove", { clientX: 45, clientY: y });
    pointer(canvas, "pointerup", { clientX: 45, clientY: y });

    await new Promise((r) => setTimeout(r, 20));
    for (const cmd of ["add_notes", "update_notes", "remove_notes"]) {
      expect(calls(spy, cmd)).toHaveLength(0);
    }
    // The preview is still active: the ignored gesture never committed.
    expect(mirror()?.previewing).toBe("2@fake");
  });

  it("piano_toolbar_delete_button_removes_selection", async () => {
    const { transport, patternId, getByTestId } = await renderRoll();
    const ar = await transport.dispatch({
      cmd: "add_notes",
      args: {
        pattern: patternId,
        notes: [{ key: 36, start: 0, len: 240 }],
      },
    });
    const noteId = (ar.ok ? ar.value : {}) as { note_ids: string[] };
    await waitFor(() =>
      expect(noteLis(getByTestId("piano-roll"))).toHaveLength(1),
    );
    const spy = vi.spyOn(transport, "dispatch");
    const canvas = getByTestId("piano-canvas");

    const y = yForKey(36);
    pointer(canvas, "pointerdown", { clientX: 5, clientY: y });
    pointer(canvas, "pointerup", { clientX: 5, clientY: y });

    fireEvent.click(getByTestId("piano-delete"));
    await waitFor(() => expect(calls(spy, "remove_notes")).toHaveLength(1));
    expect(calls(spy, "remove_notes")[0].args).toEqual({
      pattern: patternId,
      note_ids: [noteId.note_ids[0]],
    });
    await waitFor(() =>
      expect(noteLis(getByTestId("piano-roll"))).toHaveLength(0),
    );
  });

  it("piano_toolbar_duplicate_button_duplicates_selection", async () => {
    const { transport, patternId, getByTestId } = await renderRoll();
    await transport.dispatch({
      cmd: "add_notes",
      args: {
        pattern: patternId,
        notes: [{ key: 36, start: 0, len: 240 }],
      },
    });
    await waitFor(() =>
      expect(noteLis(getByTestId("piano-roll"))).toHaveLength(1),
    );
    const spy = vi.spyOn(transport, "dispatch");
    const canvas = getByTestId("piano-canvas");
    const y = yForKey(36);

    pointer(canvas, "pointerdown", { clientX: 5, clientY: y });
    pointer(canvas, "pointerup", { clientX: 5, clientY: y });
    fireEvent.click(getByTestId("piano-duplicate"));

    await waitFor(() => expect(calls(spy, "add_notes")).toHaveLength(1));
    expect(calls(spy, "add_notes")[0].args).toMatchObject({
      pattern: patternId,
      notes: [{ key: 36, start: 240, len: 240 }],
    });
    await waitFor(() =>
      expect(noteLis(getByTestId("piano-roll"))).toHaveLength(2),
    );
  });

  it("piano_toolbar_buttons_disabled_without_selection", async () => {
    const { transport, patternId, getByTestId } = await renderRoll();
    await transport.dispatch({
      cmd: "add_notes",
      args: {
        pattern: patternId,
        notes: [{ key: 36, start: 0, len: 240 }],
      },
    });
    await waitFor(() =>
      expect(noteLis(getByTestId("piano-roll"))).toHaveLength(1),
    );
    const spy = vi.spyOn(transport, "dispatch");
    const deleteBtn = getByTestId("piano-delete") as HTMLButtonElement;
    const duplicateBtn = getByTestId("piano-duplicate") as HTMLButtonElement;

    // Nothing selected: both disabled, and clicks dispatch nothing.
    expect(deleteBtn.disabled).toBe(true);
    expect(duplicateBtn.disabled).toBe(true);
    fireEvent.click(deleteBtn);
    fireEvent.click(duplicateBtn);
    await new Promise((r) => setTimeout(r, 20));
    expect(calls(spy, "remove_notes")).toHaveLength(0);
    expect(calls(spy, "add_notes")).toHaveLength(0);

    // Select the note: both buttons enable.
    const canvas = getByTestId("piano-canvas");
    const y = yForKey(36);
    pointer(canvas, "pointerdown", { clientX: 5, clientY: y });
    pointer(canvas, "pointerup", { clientX: 5, clientY: y });
    await waitFor(() => {
      expect(deleteBtn.disabled).toBe(false);
      expect(duplicateBtn.disabled).toBe(false);
    });
  });

  it("piano key column labels C4 at key 60", async () => {
    const { getByTestId } = await renderRoll();
    const labels = getByTestId("piano-key-labels");
    expect(labels.querySelector('li[data-key="60"]')?.textContent).toBe("C4");
    // C-1 = 0, per the M14.5 naming rule.
    expect(labels.querySelector('li[data-key="0"]')?.textContent).toBe("C-1");
    expect(labels.querySelector('li[data-key="72"]')?.textContent).toBe("C5");
    // The column announces what it does for a first-time user.
    expect(getByTestId("piano-keys").getAttribute("aria-label")).toBe(
      "Piano keys: click to hear a note",
    );
  });

  it("mouse wheel over the key column scrolls the keys", async () => {
    const { getByTestId } = await renderRoll();
    const grid = getByTestId("piano-scroll");
    const before = grid.scrollTop;
    const ev = new WheelEvent("wheel", { deltaY: 120, bubbles: true, cancelable: true });
    getByTestId("piano-keys").dispatchEvent(ev);
    expect(ev.defaultPrevented).toBe(true);
    expect(grid.scrollTop).toBe(before + 120);
  });

  it("clicking a piano key dispatches audition_note on a synth track", async () => {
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

    // C-100: the engine accepts audition_note on a synth track.
    const direct = await transport.dispatch({
      cmd: "audition_note",
      args: { track: trackId, key: 60 },
    });
    expect(direct.ok).toBe(true);

    fireEvent.keyDown(window, { key: "F7" });
    await waitFor(() => utils.getByTestId("piano-canvas"));
    const spy = vi.spyOn(transport, "dispatch");
    const keys = utils.getByTestId("piano-keys-canvas");

    // Pointer-down on the C4 key row: one audition_note, no doc write.
    pointer(keys, "pointerdown", { clientX: 10, clientY: yForKey(60) });
    await waitFor(() =>
      expect(calls(spy, "audition_note")).toEqual([
        { cmd: "audition_note", args: { track: trackId, key: 60 } },
      ]),
    );
    await new Promise((r) => setTimeout(r, 20));
    expect(calls(spy, "add_notes")).toHaveLength(0);
    expect(calls(spy, "update_notes")).toHaveLength(0);
  });

  it("piano canvas exposes geometry data attributes", async () => {
    const { getByTestId } = await renderRoll();
    const canvas = getByTestId("piano-canvas");
    expect(canvas.getAttribute("data-row-h")).toBe("16");
    expect(canvas.getAttribute("data-px-per-step")).toBe("40");
    expect(canvas.getAttribute("data-step-ticks")).toBe("240");
    expect(canvas.getAttribute("data-key-col-w")).toBe("48");
    expect(canvas.getAttribute("data-ruler-h")).toBe("20");
  });

  it("ruler shows bar numbers", async () => {
    const { transport, patternId, getByTestId } = await renderRoll();
    const bars = getByTestId("piano-ruler-bars");
    await waitFor(() =>
      expect(bars.querySelector('li[data-bar="1"]')).not.toBeNull(),
    );
    // Stretch the pattern to two bars and the ruler follows.
    const r = await transport.dispatch({
      cmd: "set_pattern_length",
      args: { pattern: patternId, length_ticks: 7680 },
    });
    expect(r.ok).toBe(true);
    await waitFor(() =>
      expect(bars.querySelector('li[data-bar="2"]')).not.toBeNull(),
    );
  });

  it("sets the pattern length in steps via set_pattern_length and shows bar count", async () => {
    const { transport, patternId, getByTestId } = await renderRoll();
    const input = getByTestId(
      "piano-pattern-length-input",
    ) as HTMLInputElement;
    expect(input.value).toBe("16");
    expect(getByTestId("piano-pattern-bars").textContent).toBe("1 bar");

    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.change(input, { target: { value: "32" } });
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_pattern_length",
      args: { pattern: patternId, length_ticks: 7680, resize_clips: true },
    });
    await waitFor(() =>
      expect(getByTestId("piano-pattern-bars").textContent).toBe("2 bars"),
    );
    await waitFor(() =>
      expect(
        getByTestId("piano-ruler-bars").querySelector('li[data-bar="2"]'),
      ).not.toBeNull(),
    );

    // Invalid step count reverts the field to the mirror value and surfaces an error.
    fireEvent.change(input, { target: { value: "0" } });
    await waitFor(() => expect(input.value).toBe("32"));
    expect(getByTestId("piano-error").textContent).toBeTruthy();
  });

  it("typing Backspace inside the pattern length input does not delete selected notes", async () => {
    const { transport, patternId, getByTestId } = await renderRoll();
    const added = await transport.dispatch({
      cmd: "add_notes",
      args: {
        pattern: patternId,
        notes: [{ key: 60, start: 0, len: 240, vel: 0.8 }],
      },
    });
    expect(added.ok).toBe(true);
    await waitFor(() =>
      expect(getByTestId("piano-count").textContent).toBe("1 note"),
    );
    // Select all notes via Ctrl+A on the root, then press Backspace inside the length input.
    fireEvent.keyDown(getByTestId("piano-roll"), { key: "a", ctrlKey: true });
    expect(
      (getByTestId("piano-delete") as HTMLButtonElement).disabled,
    ).toBe(false);
    const input = getByTestId("piano-pattern-length-input");
    fireEvent.keyDown(input, { key: "Backspace" });
    expect(getByTestId("piano-count").textContent).toBe("1 note");
  });
});

describe("piano multiplayer presence", () => {
  it("piano_outlines_peer_selected_note", async () => {
    const transport = new FakeTransport();
    const { patternId } = await seedProject(transport);
    const added = await transport.dispatch({
      cmd: "add_notes",
      args: {
        pattern: patternId,
        notes: [{ key: 60, start: 0, len: 240, vel: 0.8 }],
      },
    });
    if (!added.ok) throw new Error("add_notes failed");
    const noteId = (added.value as { note_ids?: string[] }).note_ids?.[0];
    expect(typeof noteId).toBe("string");

    // A connected peer holds the note in its presence.selection.
    const reply = {
      peers: [
        {
          peer: "peer-bb",
          name: "Sam",
          connected: true,
          presence: {
            view: "piano",
            target: null,
            selection: [noteId!],
            playing: false,
            agent_busy: false,
          },
        },
      ],
      hosting: true,
      joined: false,
      following: null,
    };
    const real = transport.query.bind(transport);
    vi.spyOn(transport, "query").mockImplementation((q) =>
      (q as { query?: string }).query === "list_peers"
        ? Promise.resolve(reply)
        : real(q),
    );

    const Harness = () => {
      const context = createMirror(transport);
      return <PianoRoll transport={transport} context={context} />;
    };
    const utils = render(() => <Harness />);
    // The harness has no SharePanel, so the test binds the store.
    bindPeers(transport);

    // The overlay draws a 2 px ring in the peer's color over the note
    // and pins the peer's initials tag — its "cursor" — on it.
    await waitFor(() => utils.getByTestId(`piano-peer-note-${noteId}`));
    const mark = utils.getByTestId(`piano-peer-note-${noteId}`);
    expect(mark.getAttribute("data-peers")).toBe("peer-bb");
    expect(mark.getAttribute("style") ?? "").toContain(
      `0 0 0 2px ${peerColor("peer-bb")}`,
    );
    const tag = utils.getByTestId(`piano-peer-tag-${noteId}`);
    expect(tag.getAttribute("data-peer")).toBe("peer-bb");
    // The label is the peer's display name ("Sam" → "SA"), the id
    // only on the data-peer attribute.
    expect(tag.textContent).toBe("SA");
    expect(tag.getAttribute("title")).toContain("Sam");
    expect(tag.getAttribute("title")).not.toContain("peer-bb");
  });

  it("a remote edit flashes the edited notes with one name tag", async () => {
    const transport = new FakeTransport();
    const { patternId } = await seedProject(transport);
    const added = await transport.dispatch({
      cmd: "add_notes",
      args: {
        pattern: patternId,
        notes: [
          { key: 60, start: 0, len: 240, vel: 0.8 },
          { key: 64, start: 480, len: 240, vel: 0.8 },
        ],
      },
    });
    if (!added.ok) throw new Error("add_notes failed");
    const ids = (added.value as { note_ids?: string[] }).note_ids ?? [];
    expect(ids).toHaveLength(2);

    const reply = {
      peers: [
        {
          peer: "peer-bb",
          name: "Sam",
          connected: true,
          presence: null,
        },
      ],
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
    };
    const real = transport.query.bind(transport);
    vi.spyOn(transport, "query").mockImplementation((q) =>
      (q as { query?: string }).query === "list_peers"
        ? Promise.resolve(reply)
        : real(q),
    );

    const Harness = () => {
      const context = createMirror(transport);
      return <PianoRoll transport={transport} context={context} />;
    };
    const utils = render(() => <Harness />);
    bindPeers(transport);
    await waitFor(() => utils.getByTestId("piano-canvas"));

    // The peer edits both notes in one burst: each rings in their
    // color, the first in start order carries the "Sam" tag.
    reply.recent_edits = [
      {
        seq: 1,
        peer: "peer-bb",
        doc_peer: "9",
        agent: false,
        entities: [ids[0], ids[1]],
      },
    ];
    pollPeers();
    await waitFor(() => utils.getByTestId(`piano-flash-note-${ids[0]}`));
    const first = utils.getByTestId(`piano-flash-note-${ids[0]}`);
    expect(first.getAttribute("style") ?? "").toContain(
      `inset 0 0 0 2px ${peerColor("peer-bb")}`,
    );
    utils.getByTestId(`piano-flash-note-${ids[1]}`);
    const tag = utils.getByTestId(`piano-flash-tag-${ids[0]}`);
    expect(tag.textContent).toBe("Sam");
    // One tag per peer — the second note rings untagged.
    expect(utils.queryByTestId(`piano-flash-tag-${ids[1]}`)).toBeNull();

    // …and the rings go away when the flash ends (~1.5 s).
    await waitFor(
      () =>
        expect(utils.queryByTestId(`piano-flash-note-${ids[0]}`)).toBeNull(),
      { timeout: 4000 },
    );
  });
});

describe("piano ruler", () => {
  it("a ruler click seeks into the pattern's first clip, or says to place it", async () => {
    const transport = new FakeTransport();
    const { trackId } = await seedProject(transport);
    const seek = vi.fn();
    const Harness = () => {
      const context = createMirror(transport);
      return <PianoRoll transport={transport} context={context} seek={seek} />;
    };
    const utils = render(() => <Harness />);
    await waitFor(() => utils.getByTestId("piano-ruler"));

    // jsdom's canvas rect is all zeros: clientX is the canvas x.
    fireEvent.pointerDown(utils.getByTestId("piano-ruler"), { clientX: xForTick(960) });
    await waitFor(() =>
      expect(utils.getByTestId("piano-error").textContent).toContain(
        "isn't playing anywhere in the Playlist yet",
      ),
    );
    expect(seek).not.toHaveBeenCalled();

    const ctx = (await transport.query({ query: "get_context", args: {} })) as {
      project: { slots: Record<string, unknown> };
    };
    await transport.dispatch({
      cmd: "add_pattern_clip",
      args: { track: trackId, slot: Object.keys(ctx.project.slots)[0], start: 3840 },
    });
    await waitFor(() => {
      fireEvent.pointerDown(utils.getByTestId("piano-ruler"), {
        clientX: xForTick(960),
      });
      expect(seek).toHaveBeenCalledWith(3840 + 960);
    });

    // Dragging along the ruler scrubs: one seek per new step, none for the same step.
    seek.mockClear();
    const ruler = utils.getByTestId("piano-ruler");
    fireEvent.pointerMove(ruler, { clientX: xForTick(1920), buttons: 1 });
    fireEvent.pointerMove(ruler, { clientX: xForTick(1920) + 1, buttons: 1 });
    fireEvent.pointerMove(ruler, { clientX: xForTick(2880), buttons: 0 });
    expect(seek.mock.calls).toEqual([[3840 + 1920]]);
  });

  it("middle-button drag pans the grid both ways without dispatching", async () => {
    const { transport, getByTestId } = await renderRoll();
    const spy = vi.spyOn(transport, "dispatch");
    const scroll = getByTestId("piano-scroll");
    scroll.scrollLeft = 300;
    scroll.scrollTop = 500;
    fireEvent.pointerDown(getByTestId("piano-canvas"), { button: 1, clientX: 100, clientY: 100 });
    fireEvent.pointerMove(scroll, { clientX: 60, clientY: 130 });
    expect(scroll.scrollLeft).toBe(340);
    expect(scroll.scrollTop).toBe(470);
    fireEvent.pointerUp(scroll, { button: 1 });
    fireEvent.pointerMove(scroll, { clientX: 0, clientY: 0 });
    expect(scroll.scrollLeft).toBe(340);
    expect(spy).not.toHaveBeenCalled();
  });
});
