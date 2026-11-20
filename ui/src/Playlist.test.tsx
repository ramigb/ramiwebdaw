import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { FakeTransport } from "./transport/fake";

afterEach(cleanup);

const BAR = 3840;
/** Playlist scale: 96 px per bar → 40 ticks per px. */
const TICKS_PER_PX = 40;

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

const seedTrack = async (transport: FakeTransport) => {
  const { track_id } = await dispatch(transport, {
    cmd: "add_track",
    args: { kind: "instrument" },
  });
  const { pattern_id } = await dispatch(transport, {
    cmd: "create_pattern",
    args: { track: track_id },
  });
  return { track: track_id as string, pattern: pattern_id as string };
};

/** Render the app and focus the playlist through the `show` command —
 * the same path F5 takes. */
const renderPlaylist = async (transport: FakeTransport) => {
  const utils = render(() => <App transport={transport} />);
  await dispatch(transport, { cmd: "show", args: { view: "playlist" } });
  await waitFor(() => utils.getByTestId("playlist"));
  return utils;
};

describe("playlist view", () => {
  it("renders one lane per track and pattern clips at their start/len", async () => {
    const transport = new FakeTransport();
    const { track, pattern } = await seedTrack(transport);
    const second = await dispatch(transport, {
      cmd: "create_pattern",
      args: { track, name: "B section" },
    });
    const clip1 = (
      await dispatch(transport, {
        cmd: "add_pattern_clip",
        args: { track, pattern, start: 0 },
      })
    ).clip_id as string;
    const clip2 = (
      await dispatch(transport, {
        cmd: "add_pattern_clip",
        args: { track, pattern, start: 4 * BAR, len: 2 * BAR },
      })
    ).clip_id as string;
    const { getByTestId } = await renderPlaylist(transport);

    expect(getByTestId("playlist-ruler")).toBeTruthy();
    const lane = getByTestId(`playlist-lane-${track}`);
    expect(lane.textContent).toContain("Drums");

    // Two clips on the same pattern share its slot → same name shown.
    const c1 = getByTestId(`playlist-clip-${clip1}`);
    const c2 = getByTestId(`playlist-clip-${clip2}`);
    for (const c of [c1, c2]) {
      expect(c.textContent).toContain("Pattern 1");
    }
    expect(c1.getAttribute("data-start")).toBe("0");
    expect(c1.getAttribute("data-len")).toBe(String(BAR));
    expect(c2.getAttribute("data-start")).toBe(String(4 * BAR));
    expect(c2.getAttribute("data-len")).toBe(String(2 * BAR));
    expect(c1.getAttribute("data-slot")).toBe(c2.getAttribute("data-slot"));
    // The second pattern's name is not used by these clips.
    expect(second.pattern_id).not.toBe(pattern);
  });

  it("a clip longer than its pattern shows a repeat mark at every pattern length", async () => {
    const transport = new FakeTransport();
    const { track, pattern } = await seedTrack(transport);
    const looped = (
      await dispatch(transport, {
        cmd: "add_pattern_clip",
        args: { track, pattern, start: 0, len: 3 * BAR },
      })
    ).clip_id as string;
    const exact = (
      await dispatch(transport, {
        cmd: "add_pattern_clip",
        args: { track, pattern, start: 4 * BAR, len: BAR },
      })
    ).clip_id as string;
    const { getByTestId } = await renderPlaylist(transport);

    // 3-bar clip over a 1-bar pattern → marks at 3840 and 7680.
    expect(
      getByTestId(`playlist-clip-${looped}`).querySelectorAll(".pl-loop-mark"),
    ).toHaveLength(2);
    // A clip exactly one pattern long shows no repeat marks.
    expect(
      getByTestId(`playlist-clip-${exact}`).querySelectorAll(".pl-loop-mark"),
    ).toHaveLength(0);
  });

  it("dragging the ruler previews the loop and dispatches exactly one set_loop on release, snapped", async () => {
    const transport = new FakeTransport();
    await seedTrack(transport);
    const { getByTestId, queryByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");
    const loops = () =>
      spy.mock.calls.filter(
        ([c]) => (c as { cmd?: string }).cmd === "set_loop",
      );

    const ruler = getByTestId("playlist-ruler");
    fireEvent.mouseDown(ruler, { clientX: 0, button: 0 });
    fireEvent.mouseMove(window, { clientX: 100 });
    // Local preview shows the snapped region; nothing committed yet.
    expect(loops()).toHaveLength(0);
    await waitFor(() => getByTestId("playlist-loop"));
    expect(getByTestId("playlist-loop").hasAttribute("data-preview")).toBe(
      true,
    );

    // 200 px = 8000 ticks → snapped to the bar grid → 7680.
    fireEvent.mouseMove(window, { clientX: 200 });
    fireEvent.mouseUp(window, { clientX: 200 });
    expect(loops()).toHaveLength(1);
    expect(loops()[0][0]).toEqual({
      cmd: "set_loop",
      args: { start: 0, end: 7680 },
    });

    // The mirror's loop_region now drives the element (no preview flag).
    await waitFor(() =>
      expect(getByTestId("playlist-loop").hasAttribute("data-preview")).toBe(
        false,
      ),
    );
    expect(queryByTestId("playlist-error")).toBeNull();
  });

  it("F5 focuses the playlist via show {view:'playlist'}", async () => {
    const transport = new FakeTransport();
    await seedTrack(transport);
    const utils = render(() => <App transport={transport} />);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.keyDown(window, { key: "F5" });
    expect(spy).toHaveBeenCalledWith({
      cmd: "show",
      args: { view: "playlist" },
    });
    await waitFor(() => utils.getByTestId("playlist"));
  });

  it("double-click an empty lane spot dispatches add_pattern_clip at the snapped tick", async () => {
    const transport = new FakeTransport();
    const { track, pattern } = await seedTrack(transport);
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    const area = getByTestId(`playlist-lane-${track}`).querySelector(
      ".pl-lane-clips",
    ) as HTMLElement;
    // 150 px = 6000 ticks → floor to the bar grid → 3840.
    fireEvent.dblClick(area, { clientX: 150 });
    await waitFor(() =>
      expect(spy).toHaveBeenCalledWith({
        cmd: "add_pattern_clip",
        args: { track, pattern, start: BAR },
      }),
    );
    // The mirror re-renders the new clip — nothing was set locally.
    await waitFor(() =>
      expect(
        getByTestId(`playlist-lane-${track}`).querySelector(
          "[data-testid^='playlist-clip-']",
        ),
      ).toBeTruthy(),
    );
  });

  it("double-click on a lane with no pattern runs create_pattern first", async () => {
    const transport = new FakeTransport();
    const { track_id } = await dispatch(transport, {
      cmd: "add_track",
      args: { kind: "instrument" },
    });
    const track = track_id as string;
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    const area = getByTestId(`playlist-lane-${track}`).querySelector(
      ".pl-lane-clips",
    ) as HTMLElement;
    fireEvent.dblClick(area, { clientX: 0 });
    await waitFor(() =>
      expect(spy.mock.calls.map(([c]) => (c as { cmd?: string }).cmd)).toEqual([
        "create_pattern",
        "add_pattern_clip",
      ]),
    );
    const add = spy.mock.calls[1][0] as {
      args: Record<string, unknown>;
    };
    expect(add.args.track).toBe(track);
    expect(add.args.start).toBe(0);
    // The clip points at the pattern create_pattern returned.
    const created = spy.mock.calls[0][0] as {
      args: Record<string, unknown>;
    };
    expect(created.args.track).toBe(track);
  });

  it("double-click a clip opens its pattern in Steps via show", async () => {
    const transport = new FakeTransport();
    const { track, pattern } = await seedTrack(transport);
    const clip = (
      await dispatch(transport, {
        cmd: "add_pattern_clip",
        args: { track, pattern, start: 0 },
      })
    ).clip_id as string;
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.dblClick(getByTestId(`playlist-clip-${clip}`));
    await waitFor(() =>
      expect(spy).toHaveBeenCalledWith({
        cmd: "show",
        args: { view: "steps", target: pattern },
      }),
    );
    await waitFor(() => getByTestId("step-sequencer"));
  });

  it("snap selector is a view-local setting defaulting to bar", async () => {
    const transport = new FakeTransport();
    const { track } = await seedTrack(transport);
    const { getByTestId } = await renderPlaylist(transport);
    const snap = getByTestId("playlist-snap") as HTMLSelectElement;
    expect(snap.value).toBe("bar");

    // With snap=off the double-click lands unsnapped.
    fireEvent.change(snap, { target: { value: "off" } });
    const spy = vi.spyOn(transport, "dispatch");
    const area = getByTestId(`playlist-lane-${track}`).querySelector(
      ".pl-lane-clips",
    ) as HTMLElement;
    fireEvent.dblClick(area, { clientX: 150 });
    await waitFor(() =>
      expect(spy).toHaveBeenCalledWith({
        cmd: "add_pattern_clip",
        args: {
          track,
          pattern: expect.any(String) as unknown,
          start: 150 * TICKS_PER_PX,
        },
      }),
    );
  });
});
