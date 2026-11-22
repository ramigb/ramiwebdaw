import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it } from "vitest";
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

const getContext = async (transport: FakeTransport) =>
  (await transport.query({ query: "get_context", args: {} })) as {
    previewing?: string | null;
    project: { tempo_bpm: number };
  };

const listHistory = async (transport: FakeTransport) => {
  const r = await transport.dispatch({
    cmd: "list_history",
    args: { limit: 1000 },
  });
  if (!r.ok) throw new Error(r.error.message);
  return (r.value as { entries: { id: string; message: string }[] }).entries;
};

// jsdom canvases report clientWidth 0, so the strip falls back to 320 px
// with a 32 px "now" gutter: moments fill x ∈ [0, 288) evenly, oldest at
// the left, and x ≥ 288 is "now".
const STRIP_W = 320;
const NOW_GUTTER = 32;

/** Strip x for the moment at entries index `i` (0 = newest). */
const xForIndex = (i: number, n: number) =>
  Math.floor(((n - 1 - i) * (STRIP_W - NOW_GUTTER)) / n) + 1;

const renderApp = (transport: FakeTransport) =>
  render(() => <App transport={transport} />);

const waitForMoments = async (
  getByTestId: (id: string) => HTMLElement,
  n: number,
) =>
  waitFor(() =>
    expect(getByTestId("history-status").textContent).toBe(
      `${n} moment${n === 1 ? "" : "s"} · click one to preview`,
    ),
  );

describe("history scrubber", () => {
  it("idle status line hints to click a moment to preview", async () => {
    const transport = new FakeTransport();
    await dispatch(transport, { cmd: "set_tempo", args: { bpm: 120 } });
    await dispatch(transport, { cmd: "set_tempo", args: { bpm: 140 } });
    const { getByTestId } = renderApp(transport);
    await waitForMoments(getByTestId, 2);

    expect(getByTestId("history-status").textContent).toContain(
      "click one to preview",
    );
  });

  it("hovering a moment shows its label instead of the hint", async () => {
    const transport = new FakeTransport();
    await dispatch(transport, { cmd: "set_tempo", args: { bpm: 120 } });
    await dispatch(transport, { cmd: "set_tempo", args: { bpm: 140 } });
    const { getByTestId } = renderApp(transport);
    await waitForMoments(getByTestId, 2);

    // x inside the newest moment's bucket (entries index 0).
    fireEvent.pointerMove(getByTestId("history-canvas"), {
      clientX: xForIndex(0, 2),
    });
    const status = getByTestId("history-status");
    expect(status.textContent).toContain("Set tempo: 140");
    expect(status.textContent).not.toContain("click one to preview");
  });

  it("click a moment previews it and shows the banner", async () => {
    const transport = new FakeTransport();
    await dispatch(transport, { cmd: "set_tempo", args: { bpm: 120 } });
    await dispatch(transport, { cmd: "set_tempo", args: { bpm: 140 } });
    const { getByTestId } = renderApp(transport);
    await waitForMoments(getByTestId, 2);

    // The oldest moment (leftmost bucket) is "Set tempo: 120".
    fireEvent.click(getByTestId("history-canvas"), {
      clientX: xForIndex(1, 2),
    });

    await waitFor(() => getByTestId("preview-banner"));
    expect(getByTestId("preview-label").textContent).toContain(
      "Previewing: Set tempo: 120",
    );
    expect(getByTestId("main-view").hasAttribute("data-readonly")).toBe(true);
    expect((await getContext(transport)).previewing).toBe("0@fake");
  });

  it("restore writes one undo step and exits preview", async () => {
    const transport = new FakeTransport();
    await dispatch(transport, { cmd: "set_tempo", args: { bpm: 120 } });
    await dispatch(transport, { cmd: "set_tempo", args: { bpm: 140 } });
    const { getByTestId, queryByTestId } = renderApp(transport);
    await waitForMoments(getByTestId, 2);

    fireEvent.click(getByTestId("history-canvas"), {
      clientX: xForIndex(1, 2),
    });
    await waitFor(() => getByTestId("preview-banner"));
    fireEvent.click(getByTestId("history-restore"));

    await waitFor(() => expect(queryByTestId("preview-banner")).toBeNull());
    // The project is what it was right after "Set tempo: 120".
    const ctx = await getContext(transport);
    expect(ctx.project.tempo_bpm).toBe(120);
    expect(ctx.previewing ?? null).toBeNull();
    // History only grew: the newest moment is the restore commit.
    const entries = await listHistory(transport);
    expect(entries[0]?.message).toBe("Restore: Set tempo: 120");
    // One undo step brings the pre-restore project back.
    await dispatch(transport, { cmd: "undo", args: {} });
    expect((await getContext(transport)).project.tempo_bpm).toBe(140);
  });

  it("back to now / Escape exits preview", async () => {
    const transport = new FakeTransport();
    await dispatch(transport, { cmd: "set_tempo", args: { bpm: 120 } });
    await dispatch(transport, { cmd: "set_tempo", args: { bpm: 140 } });
    const { getByTestId, queryByTestId } = renderApp(transport);
    await waitForMoments(getByTestId, 2);
    const canvas = getByTestId("history-canvas");

    // "Back to now" button.
    fireEvent.click(canvas, { clientX: xForIndex(0, 2) });
    await waitFor(() => getByTestId("preview-banner"));
    fireEvent.click(getByTestId("history-back"));
    await waitFor(() => expect(queryByTestId("preview-banner")).toBeNull());
    expect((await getContext(transport)).previewing ?? null).toBeNull();

    // The "now" gutter at the strip's right edge.
    fireEvent.click(canvas, { clientX: xForIndex(0, 2) });
    await waitFor(() => getByTestId("preview-banner"));
    fireEvent.click(canvas, { clientX: STRIP_W - 2 });
    await waitFor(() => expect(queryByTestId("preview-banner")).toBeNull());

    // Escape with the strip focused.
    fireEvent.click(canvas, { clientX: xForIndex(0, 2) });
    await waitFor(() => getByTestId("preview-banner"));
    fireEvent.keyDown(canvas, { key: "Escape" });
    await waitFor(() => expect(queryByTestId("preview-banner")).toBeNull());
    expect((await getContext(transport)).previewing ?? null).toBeNull();
  });

  it("edit gestures are ignored while previewing", async () => {
    const transport = new FakeTransport();
    const { track_id } = await dispatch(transport, {
      cmd: "add_track",
      args: { kind: "instrument" },
    });
    const { pattern_id } = await dispatch(transport, {
      cmd: "create_pattern",
      args: { track: track_id },
    });
    // A third commit after the pattern so the previewed moment —
    // index 1 of 3, "Create pattern" — is one whose snapshot already
    // holds it: get_context serves the moment's snapshot while
    // previewing, so the step grid renders (read-only) from it.
    await dispatch(transport, { cmd: "set_tempo", args: { bpm: 140 } });
    const { getByTestId, findByTestId } = renderApp(transport);
    await waitForMoments(getByTestId, 3);
    await findByTestId("step-grid");

    fireEvent.click(getByTestId("history-canvas"), {
      clientX: xForIndex(1, 3),
    });
    await waitFor(() => getByTestId("preview-banner"));

    // A cell click while previewing is ignored — no toggle_step lands.
    const track = (await transport.query({
      query: "get_track",
      args: { track: track_id },
    })) as {
      track: { kind: { instrument: { mode: { pads: { key: number }[] } } } };
    };
    const key = track.track.kind.instrument.mode.pads[0]?.key ?? 36;
    fireEvent.click(getByTestId(`step-${key}-0`));
    const pattern = (await transport.query({
      query: "get_pattern",
      args: { pattern: pattern_id },
    })) as { pattern: { notes: unknown[] } };
    expect(pattern.pattern.notes).toHaveLength(0);
    // The preview is still active: the ignored gesture never committed.
    expect((await getContext(transport)).previewing).not.toBeNull();

    // Back to now: the same click toggles the step on.
    fireEvent.click(getByTestId("history-back"));
    await waitFor(() =>
      expect(getByTestId("main-view").hasAttribute("data-readonly")).toBe(
        false,
      ),
    );
    fireEvent.click(getByTestId(`step-${key}-0`));
    await waitFor(async () => {
      const p = (await transport.query({
        query: "get_pattern",
        args: { pattern: pattern_id },
      })) as { pattern: { notes: unknown[] } };
      expect(p.pattern.notes).toHaveLength(1);
    });
  });

  it("fake list_history newest first + limit errors", async () => {
    const transport = new FakeTransport();
    await dispatch(transport, { cmd: "set_tempo", args: { bpm: 120 } });
    await dispatch(transport, {
      cmd: "add_track",
      args: { kind: "instrument" },
    });
    await dispatch(transport, { cmd: "set_tempo", args: { bpm: 150 } });

    const r = await transport.dispatch({
      cmd: "list_history",
      args: { limit: 10 },
    });
    expect(r.ok).toBe(true);
    const entries = (
      r as { ok: true; value: { entries: Record<string, unknown>[] } }
    ).value.entries;
    expect(entries).toHaveLength(3);
    expect(entries.map((e) => e.message)).toEqual([
      "Set tempo: 150",
      "Add instrument track",
      "Set tempo: 120",
    ]);
    for (const e of entries) {
      expect(typeof e.id).toBe("string");
      expect(e.origin).toBe("user:fake");
      expect(typeof e.timestamp).toBe("number");
      expect(e.peer).toBe("fake");
    }

    const two = await transport.dispatch({
      cmd: "list_history",
      args: { limit: 2 },
    });
    expect(two.ok).toBe(true);
    expect(
      (two as { ok: true; value: { entries: unknown[] } }).value.entries,
    ).toHaveLength(2);

    for (const limit of [0, 1001, 2.5, "20"]) {
      const bad = await transport.dispatch({
        cmd: "list_history",
        args: { limit },
      });
      expect(bad.ok).toBe(false);
      if (!bad.ok) expect(bad.error.message).toContain("between 1 and 1000");
    }

    // An unknown moment errors and names the newest valid ids.
    const miss = await transport.dispatch({
      cmd: "preview_moment",
      args: { moment: "99@fake" },
    });
    expect(miss.ok).toBe(false);
    if (!miss.ok) {
      expect(miss.error.message).toContain("list_history");
      expect(miss.error.message).toContain("2@fake");
    }
  });
});
