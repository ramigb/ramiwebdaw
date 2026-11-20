import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import PianoRoll from "./PianoRoll";
import { createMirror } from "./store";
import { FakeTransport } from "./transport/fake";

afterEach(cleanup);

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
});
