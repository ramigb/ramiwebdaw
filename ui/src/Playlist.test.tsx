import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import Playlist from "./Playlist";
import { bindPeers, inSession, peerColor, pollPeers } from "./peers";
import type { ProjectContext } from "./store";
import { FakeTransport } from "./transport/fake";
import type { Command } from "./transport";

afterEach(() => {
  cleanup();
  // The peers store is module-level — drop any session a test bound.
  bindPeers(null);
});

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

/** Just a track — no pattern — for header tests. */
const addTrack = async (transport: FakeTransport, preset = "starter_kit") => {
  const { track_id } = await dispatch(transport, {
    cmd: "add_track",
    args: { kind: "instrument", instrument_preset: preset },
  });
  return track_id as string;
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
    // The history scrubber refetches list_history after each change —
    // assert the edit commands only.
    const calls = () =>
      spy.mock.calls.filter(
        ([c]) => (c as { cmd?: string }).cmd !== "list_history",
      );
    await waitFor(() =>
      expect(calls().map(([c]) => (c as { cmd?: string }).cmd)).toEqual([
        "create_pattern",
        "add_pattern_clip",
      ]),
    );
    const add = calls()[1][0] as {
      args: Record<string, unknown>;
    };
    expect(add.args.track).toBe(track);
    expect(add.args.start).toBe(0);
    // The clip points at the pattern create_pattern returned.
    const created = calls()[0][0] as {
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

  it("double-click a synth clip opens Piano instead of padless Steps", async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport, "synth_basic");
    const { pattern_id } = await dispatch(transport, {
      cmd: "create_pattern",
      args: { track },
    });
    const pattern = pattern_id as string;
    const clip = (
      await dispatch(transport, {
        cmd: "add_pattern_clip",
        args: { track, pattern, start: 0 },
      })
    ).clip_id as string;
    const { getByTestId, queryByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.dblClick(getByTestId(`playlist-clip-${clip}`));
    await waitFor(() =>
      expect(spy).toHaveBeenCalledWith({
        cmd: "show",
        args: { view: "piano", target: pattern },
      }),
    );
    await waitFor(() => getByTestId("piano-roll"));
    expect(queryByTestId("step-grid-empty")).toBeNull();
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

describe("playlist track headers", () => {
  it("double-clicking a kit track header opens Steps", async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport, "starter_kit");
    const { pattern_id } = await dispatch(transport, {
      cmd: "create_pattern",
      args: { track },
    });
    const pattern = pattern_id as string;
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.dblClick(getByTestId(`track-header-${track}`));
    await waitFor(() =>
      expect(spy).toHaveBeenCalledWith({
        cmd: "show",
        args: { view: "steps", target: pattern },
      }),
    );
    await waitFor(() => getByTestId("step-sequencer"));
  });

  it("double-clicking a synth track header opens Piano instead of padless Steps", async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport, "synth_basic");
    const { pattern_id } = await dispatch(transport, {
      cmd: "create_pattern",
      args: { track },
    });
    const pattern = pattern_id as string;
    const { getByTestId, queryByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.dblClick(getByTestId(`track-header-${track}`));
    await waitFor(() =>
      expect(spy).toHaveBeenCalledWith({
        cmd: "show",
        args: { view: "piano", target: pattern },
      }),
    );
    await waitFor(() => getByTestId("piano-roll"));
    expect(queryByTestId("step-grid-empty")).toBeNull();
  });

  it("double-clicking the track name opens the editor too", async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport, "synth_basic");
    const { pattern_id } = await dispatch(transport, {
      cmd: "create_pattern",
      args: { track },
    });
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.dblClick(getByTestId(`track-name-${track}`));
    await waitFor(() =>
      expect(spy).toHaveBeenCalledWith({
        cmd: "show",
        args: { view: "piano", target: pattern_id },
      }),
    );
    await waitFor(() => getByTestId("piano-roll"));
  });

  it("the M button dispatches set_track_mute and aria-pressed follows the mirror", async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport);
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    const mute = getByTestId(`track-mute-${track}`);
    expect(mute.getAttribute("aria-pressed")).toBe("false");
    fireEvent.click(mute);
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_track_mute",
      args: { track, mute: true },
    });
    // The mirror drives the pressed state and dims the lane.
    await waitFor(() => {
      expect(
        getByTestId(`track-mute-${track}`).getAttribute("aria-pressed"),
      ).toBe("true");
      expect(
        getByTestId(`playlist-lane-${track}`).classList.contains("dimmed"),
      ).toBe(true);
    });

    fireEvent.click(getByTestId(`track-mute-${track}`));
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_track_mute",
      args: { track, mute: false },
    });
    await waitFor(() =>
      expect(
        getByTestId(`playlist-lane-${track}`).classList.contains("dimmed"),
      ).toBe(false),
    );
  });

  it("soloing a track dims every non-solo lane", async () => {
    const transport = new FakeTransport();
    const a = await addTrack(transport, "starter_kit");
    const b = await addTrack(transport, "synth_basic");
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.click(getByTestId(`track-solo-${a}`));
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_track_solo",
      args: { track: a, solo: true },
    });
    await waitFor(() =>
      expect(
        getByTestId(`playlist-lane-${b}`).classList.contains("dimmed"),
      ).toBe(true),
    );
    // The soloed lane itself stays lit.
    expect(getByTestId(`playlist-lane-${a}`).classList.contains("dimmed")).toBe(
      false,
    );
    expect(getByTestId(`track-solo-${a}`).getAttribute("aria-pressed")).toBe(
      "true",
    );

    // Unsolo lifts the dimming everywhere.
    fireEvent.click(getByTestId(`track-solo-${a}`));
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_track_solo",
      args: { track: a, solo: false },
    });
    await waitFor(() =>
      expect(
        getByTestId(`playlist-lane-${b}`).classList.contains("dimmed"),
      ).toBe(false),
    );
  });

  it("audio tracks get Arm/Monitor toggles; instrument tracks do not", async () => {
    const transport = new FakeTransport();
    const audio = (
      await dispatch(transport, {
        cmd: "add_track",
        args: { kind: "audio" },
      })
    ).track_id as string;
    const inst = await addTrack(transport);
    const { getByTestId, queryByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    // Only audio lanes show the record-arm / input-monitor flags.
    expect(queryByTestId(`track-arm-${inst}`)).toBeNull();
    expect(queryByTestId(`track-monitor-${inst}`)).toBeNull();

    const name = getByTestId(`track-name-${audio}`).textContent ?? "";
    const arm = getByTestId(`track-arm-${audio}`);
    expect(arm.getAttribute("aria-label")).toBe(`Arm ${name}`);
    expect(
      getByTestId(`track-monitor-${audio}`).getAttribute("aria-label"),
    ).toBe(`Monitor ${name}`);
    expect(arm.getAttribute("aria-pressed")).toBe("false");
    expect(
      getByTestId(`track-monitor-${audio}`).getAttribute("aria-pressed"),
    ).toBe("false");

    fireEvent.click(arm);
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_track_arm",
      args: { track: audio, arm: true },
    });
    // The mirror drives the pressed state, like mute/solo.
    await waitFor(() =>
      expect(
        getByTestId(`track-arm-${audio}`).getAttribute("aria-pressed"),
      ).toBe("true"),
    );

    // Re-query after the mirror re-render — the row is rebuilt.
    fireEvent.click(getByTestId(`track-monitor-${audio}`));
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_track_monitor",
      args: { track: audio, monitor: true },
    });
    await waitFor(() =>
      expect(
        getByTestId(`track-monitor-${audio}`).getAttribute("aria-pressed"),
      ).toBe("true"),
    );

    fireEvent.click(getByTestId(`track-arm-${audio}`));
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_track_arm",
      args: { track: audio, arm: false },
    });
    await waitFor(() =>
      expect(
        getByTestId(`track-arm-${audio}`).getAttribute("aria-pressed"),
      ).toBe("false"),
    );
  });

  it("rename commits one rename_track on Enter and nothing on Esc", async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport);
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");
    const renames = () =>
      spy.mock.calls.filter(
        ([c]) => (c as { cmd?: string }).cmd === "rename_track",
      );

    // Rename is on the header context menu; double-click now opens the
    // track's pattern editor instead.
    const chooseRename = () => {
      fireEvent.contextMenu(getByTestId(`track-header-${track}`));
      const item = Array.from(
        document.querySelectorAll<HTMLButtonElement>(".context-menu-item"),
      ).find((el) => el.textContent === "Rename");
      if (item === undefined) throw new Error("Rename menu item missing");
      fireEvent.click(item);
    };
    chooseRename();
    const input = getByTestId(`track-name-${track}`) as HTMLInputElement;
    fireEvent.input(input, { target: { value: "Boom bap" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(renames()).toHaveLength(1);
    expect(renames()[0][0]).toEqual({
      cmd: "rename_track",
      args: { track, name: "Boom bap" },
    });
    // The mirror re-renders the new name (nothing set locally).
    await waitFor(() =>
      expect(getByTestId(`track-name-${track}`).textContent).toBe("Boom bap"),
    );

    // Esc cancels: the field closes with no second dispatch.
    chooseRename();
    const again = getByTestId(`track-name-${track}`) as HTMLInputElement;
    fireEvent.input(again, { target: { value: "Nope" } });
    fireEvent.keyDown(again, { key: "Escape" });
    expect(renames()).toHaveLength(1);
    expect(getByTestId(`track-name-${track}`).textContent).toBe("Boom bap");
  });

  it("the role select dispatches set_track_role", async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport); // starter_kit → role "drums"
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    const role = getByTestId(`track-role-${track}`) as HTMLSelectElement;
    expect(role.value).toBe("drums");
    fireEvent.change(role, { target: { value: "bass" } });
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_track_role",
      args: { track, role: "bass" },
    });
    await waitFor(() =>
      expect(
        (getByTestId(`track-role-${track}`) as HTMLSelectElement).value,
      ).toBe("bass"),
    );
  });

  it("the down button dispatches move_track and the lanes reorder", async () => {
    const transport = new FakeTransport();
    const a = await addTrack(transport, "starter_kit");
    const b = await addTrack(transport, "synth_basic");
    const { container, getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    const laneOrder = () =>
      [...container.querySelectorAll("[data-testid^='playlist-lane-']")].map(
        (el) => el.getAttribute("data-testid"),
      );
    expect(laneOrder()).toEqual([`playlist-lane-${a}`, `playlist-lane-${b}`]);
    // Edge buttons disable instead of dispatching a no-op move.
    expect((getByTestId(`track-up-${a}`) as HTMLButtonElement).disabled).toBe(
      true,
    );
    expect((getByTestId(`track-down-${b}`) as HTMLButtonElement).disabled).toBe(
      true,
    );

    fireEvent.click(getByTestId(`track-down-${a}`));
    expect(spy).toHaveBeenCalledWith({
      cmd: "move_track",
      args: { track: a, index: 1 },
    });
    await waitFor(() =>
      expect(laneOrder()).toEqual([`playlist-lane-${b}`, `playlist-lane-${a}`]),
    );
  });

  it("remove needs a second click on the armed button before dispatching remove_track", async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport);
    const { getByTestId, queryByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");
    const removes = () =>
      spy.mock.calls.filter(
        ([c]) => (c as { cmd?: string }).cmd === "remove_track",
      );

    // First click arms the confirm state of the same button — no dispatch.
    fireEvent.click(getByTestId(`track-remove-${track}`));
    expect(removes()).toHaveLength(0);
    const armed = getByTestId(`track-remove-${track}`);
    expect(armed.classList.contains("confirm")).toBe(true);
    expect(armed.textContent).toBe("Sure?");

    // Second click dispatches; the mirror drops the lane.
    fireEvent.click(armed);
    expect(removes()).toHaveLength(1);
    expect(removes()[0][0]).toEqual({
      cmd: "remove_track",
      args: { track },
    });
    await waitFor(() =>
      expect(queryByTestId(`playlist-lane-${track}`)).toBeNull(),
    );
  });

  it("the color swatch opens an inline palette row; a pick dispatches set_track_color", async () => {
    const transport = new FakeTransport();
    const track = await addTrack(transport);
    const { getByTestId, queryByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    expect(queryByTestId(`track-palette-${track}`)).toBeNull();
    fireEvent.click(getByTestId(`track-color-${track}`));
    // TRACK_COLOR_COUNT swatches, docked inside the header — no popup.
    const palette = getByTestId(`track-palette-${track}`);
    expect(palette.querySelectorAll("button")).toHaveLength(12);

    fireEvent.click(getByTestId(`track-palette-${track}-4`));
    expect(spy).toHaveBeenCalledWith({
      cmd: "set_track_color",
      args: { track, color: 4 },
    });
    // The row closes and the mirror updates the header swatch.
    expect(queryByTestId(`track-palette-${track}`)).toBeNull();
    await waitFor(() =>
      expect(
        getByTestId(`track-color-${track}`).getAttribute("data-color"),
      ).toBe("4"),
    );
  });
});

/** A track with one pattern clip of the given start/len. */
const seedClip = async (
  transport: FakeTransport,
  opts: { start?: number; len?: number } = {},
) => {
  const { track, pattern } = await seedTrack(transport);
  const clip = (
    await dispatch(transport, {
      cmd: "add_pattern_clip",
      args: { track, pattern, start: opts.start ?? 0, len: opts.len ?? BAR },
    })
  ).clip_id as string;
  return { track, pattern, clip };
};

/** A track with two clips sharing one slot (linked clips). */
const seedLinkedClips = async (transport: FakeTransport) => {
  const { track, pattern } = await seedTrack(transport);
  const first = (
    await dispatch(transport, {
      cmd: "add_pattern_clip",
      args: { track, pattern, start: 0 },
    })
  ).clip_id as string;
  const second = (
    await dispatch(transport, {
      cmd: "add_pattern_clip",
      args: { track, pattern, start: 4 * BAR },
    })
  ).clip_id as string;
  return { track, pattern, first, second };
};

const callsOf = (spy: { mock: { calls: unknown[][] } }, name: string) =>
  spy.mock.calls.filter(([c]) => (c as { cmd?: string }).cmd === name);

describe("playlist clip gestures", () => {
  it("click selects a clip; shift+click adds to the selection", async () => {
    const transport = new FakeTransport();
    const { first, second } = await seedLinkedClips(transport);
    const { getByTestId } = await renderPlaylist(transport);
    const c1 = getByTestId(`playlist-clip-${first}`);
    const c2 = getByTestId(`playlist-clip-${second}`);

    fireEvent.mouseDown(c1, { clientX: 5, button: 0 });
    fireEvent.mouseUp(window, { clientX: 5 });
    expect(c1.getAttribute("aria-selected")).toBe("true");
    expect(c2.getAttribute("aria-selected")).toBe("false");

    fireEvent.mouseDown(c2, { clientX: 165, button: 0, shiftKey: true });
    fireEvent.mouseUp(window, { clientX: 165 });
    expect(c1.getAttribute("aria-selected")).toBe("true");
    expect(c2.getAttribute("aria-selected")).toBe("true");

    // A plain click on an already-selected clip keeps the group (so a
    // drag can move it); a plain click on an unselected clip replaces it.
    fireEvent.mouseDown(c2, { clientX: 165, button: 0 });
    fireEvent.mouseUp(window, { clientX: 165 });
    expect(c1.getAttribute("aria-selected")).toBe("true");
    expect(c2.getAttribute("aria-selected")).toBe("true");

    // Clicking empty lane space clears the selection.
    const area = getByTestId("playlist").querySelector(
      ".pl-lane-clips",
    ) as HTMLElement;
    fireEvent.mouseDown(area, { clientX: 300, button: 0 });
    expect(c1.getAttribute("aria-selected")).toBe("false");
    expect(c2.getAttribute("aria-selected")).toBe("false");
  });

  it("dragging a clip body dispatches exactly one move_clips with the snapped delta on release", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedClip(transport);
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");
    const moves = () => callsOf(spy, "move_clips");

    const el = getByTestId(`playlist-clip-${clip}`);
    fireEvent.mouseDown(el, { clientX: 10, button: 0 });
    // dx = 130 px → 5200 ticks → bar-snapped to 3840.
    fireEvent.mouseMove(window, { clientX: 140 });
    expect(moves()).toHaveLength(0);
    await waitFor(() =>
      expect(
        getByTestId(`playlist-clip-${clip}`).hasAttribute("data-preview"),
      ).toBe(true),
    );

    fireEvent.mouseUp(window, { clientX: 140 });
    expect(moves()).toHaveLength(1);
    expect(moves()[0][0]).toEqual({
      cmd: "move_clips",
      args: { clips: [clip], delta: BAR },
    });
    // The mirror drives the new position — the preview cleared.
    await waitFor(() => {
      const c = getByTestId(`playlist-clip-${clip}`);
      expect(c.getAttribute("data-start")).toBe(String(BAR));
      expect(c.hasAttribute("data-preview")).toBe(false);
    });
    expect(getByTestId("playlist").querySelector(".field-error")).toBeNull();
  });

  it("a released drag stays where it was dropped until the move lands (no bounce-back)", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedClip(transport);
    const { getByTestId } = await renderPlaylist(transport);
    const real = transport.dispatch.bind(transport);
    let land!: () => void;
    vi.spyOn(transport, "dispatch").mockImplementation((c: unknown) =>
      (c as Command).cmd === "move_clips"
        ? new Promise((res) => (land = () => res(real(c))))
        : real(c),
    );
    const el = getByTestId(`playlist-clip-${clip}`);
    fireEvent.mouseDown(el, { clientX: 10, button: 0 });
    fireEvent.mouseMove(window, { clientX: 140 });
    fireEvent.mouseUp(window, { clientX: 140 });
    // The commit is still in flight: the clip stays at the drop spot.
    await new Promise((r) => setTimeout(r, 0));
    const held = getByTestId(`playlist-clip-${clip}`);
    expect(held.getAttribute("data-start")).toBe("0");
    expect(held.style.left).toBe(`${BAR / TICKS_PER_PX}px`);
    land();
    await waitFor(() => {
      const c = getByTestId(`playlist-clip-${clip}`);
      expect(c.getAttribute("data-start")).toBe(String(BAR));
      expect(c.hasAttribute("data-preview")).toBe(false);
    });
  });

  it("Copy, click another instrument track's lane, Paste: the clip lands there at the playhead", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedClip(transport, { start: BAR });
    const { track: guitar } = await seedTrack(transport);
    const { getByTestId, container } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.mouseDown(getByTestId(`playlist-clip-${clip}`), { clientX: 10, button: 0 });
    fireEvent.mouseUp(window, { clientX: 10 });
    fireEvent.click(getByTestId("clip-copy"));
    const lane = container.querySelector(`.pl-lane-clips[data-track-id="${guitar}"]`)!;
    fireEvent.mouseDown(lane, { clientX: 300, button: 0 });
    fireEvent.mouseUp(window, { clientX: 300 });
    fireEvent.click(getByTestId("clip-paste"));

    await waitFor(() =>
      expect(callsOf(spy, "duplicate_clips")[0]?.[0]).toEqual({
        cmd: "duplicate_clips",
        args: { clips: [clip], delta: -BAR, track: guitar },
      }),
    );
    // Lanes re-render on every mirror update: query afresh.
    await waitFor(() =>
      expect(
        container.querySelectorAll(`.pl-lane-clips[data-track-id="${guitar}"] .pl-clip`),
      ).toHaveLength(1),
    );
    expect(getByTestId("playlist").querySelector(".field-error")).toBeNull();
  });

  it("a copy spread over two tracks pastes onto those same tracks", async () => {
    const transport = new FakeTransport();
    const a = await seedClip(transport, { start: BAR });
    const b = await seedClip(transport, { start: BAR });
    const { getByTestId, container } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.mouseDown(getByTestId(`playlist-clip-${a.clip}`), { clientX: 10, button: 0 });
    fireEvent.mouseUp(window, { clientX: 10 });
    fireEvent.mouseDown(getByTestId(`playlist-clip-${b.clip}`), { clientX: 10, button: 0, shiftKey: true });
    fireEvent.mouseUp(window, { clientX: 10 });
    fireEvent.click(getByTestId("clip-copy"));
    const lane = container.querySelector(`.pl-lane-clips[data-track-id="${a.track}"]`)!;
    fireEvent.mouseDown(lane, { clientX: 300, button: 0 });
    fireEvent.mouseUp(window, { clientX: 300 });
    fireEvent.click(getByTestId("clip-paste"));
    await waitFor(() =>
      expect(callsOf(spy, "duplicate_clips")[0]?.[0]).toEqual({
        cmd: "duplicate_clips",
        args: { clips: [a.clip, b.clip], delta: -BAR },
      }),
    );
  });

  it("Cut then Paste moves the clip; pasting audio onto an instrument track says why not", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedClip(transport);
    const { track: other } = await seedTrack(transport);
    const { getByTestId, container } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.mouseDown(getByTestId(`playlist-clip-${clip}`), { clientX: 10, button: 0 });
    fireEvent.mouseUp(window, { clientX: 10 });
    fireEvent.keyDown(getByTestId("playlist"), { key: "x", ctrlKey: true });
    expect(getByTestId(`playlist-clip-${clip}`).classList.contains("cut")).toBe(true);
    const lane = container.querySelector(`.pl-lane-clips[data-track-id="${other}"]`)!;
    fireEvent.mouseDown(lane, { clientX: 300, button: 0 });
    fireEvent.mouseUp(window, { clientX: 300 });
    fireEvent.click(getByTestId("clip-paste"));
    await waitFor(() =>
      expect(callsOf(spy, "move_clips")[0]?.[0]).toEqual({
        cmd: "move_clips",
        args: { clips: [clip], delta: 0, track: other },
      }),
    );
    await waitFor(() => {
      expect(
        container.querySelector(`.pl-lane-clips[data-track-id="${other}"] [data-clip-id="${clip}"]`),
      ).not.toBeNull();
      expect(getByTestId("clip-paste").hasAttribute("disabled")).toBe(true);
    });
  });

  it("a drag that snaps to a zero delta dispatches nothing", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedClip(transport);
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    const el = getByTestId(`playlist-clip-${clip}`);
    fireEvent.mouseDown(el, { clientX: 10, button: 0 });
    // dx = 30 px → 1200 ticks → rounds to 0 on the bar grid.
    fireEvent.mouseMove(window, { clientX: 40 });
    fireEvent.mouseUp(window, { clientX: 40 });
    expect(callsOf(spy, "move_clips")).toHaveLength(0);
    expect(callsOf(spy, "trim_clip")).toHaveLength(0);
  });

  it("dragging a clip's right edge dispatches exactly one trim_clip on release", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedClip(transport);
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");
    const trims = () => callsOf(spy, "trim_clip");

    const edge = getByTestId(`playlist-clip-${clip}-edge-r`);
    fireEvent.mouseDown(edge, { clientX: 90, button: 0 });
    // dx = 96 px → one bar: the end snaps to tick 7680, len 7680.
    fireEvent.mouseMove(window, { clientX: 186 });
    await waitFor(() =>
      expect(
        getByTestId(`playlist-clip-${clip}`).hasAttribute("data-preview"),
      ).toBe(true),
    );
    expect(trims()).toHaveLength(0);
    fireEvent.mouseUp(window, { clientX: 186 });
    expect(trims()).toHaveLength(1);
    expect(trims()[0][0]).toEqual({
      cmd: "trim_clip",
      args: { clip, len: 2 * BAR },
    });
    await waitFor(() =>
      expect(
        getByTestId(`playlist-clip-${clip}`).getAttribute("data-len"),
      ).toBe(String(2 * BAR)),
    );
  });

  it("dragging a pattern clip's lower-right corner dispatches one set_pattern_length with resize_clips", async () => {
    const transport = new FakeTransport();
    const { clip, pattern } = await seedClip(transport);
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");
    const resizes = () => callsOf(spy, "set_pattern_length");

    const edge = getByTestId(`playlist-clip-${clip}-edge-r-pattern`);
    fireEvent.mouseDown(edge, { clientX: 90, button: 0 });
    // dx = 96 px → one bar: pattern and clip grow from 1 bar to 2 bars.
    fireEvent.mouseMove(window, { clientX: 186 });
    await waitFor(() =>
      expect(
        getByTestId(`playlist-clip-${clip}`).hasAttribute("data-preview"),
      ).toBe(true),
    );
    // Growing the pattern must not show loop marks during preview.
    expect(
      getByTestId(`playlist-clip-${clip}`).querySelectorAll(".pl-loop-mark")
        .length,
    ).toBe(0);
    expect(resizes()).toHaveLength(0);

    fireEvent.mouseUp(window, { clientX: 186 });
    expect(resizes()).toHaveLength(1);
    expect(resizes()[0][0]).toEqual({
      cmd: "set_pattern_length",
      args: { pattern, length_ticks: 2 * BAR, resize_clips: true },
    });
    await waitFor(() =>
      expect(
        getByTestId(`playlist-clip-${clip}`).getAttribute("data-len"),
      ).toBe(String(2 * BAR)),
    );
    expect(
      getByTestId(`playlist-clip-${clip}`).querySelectorAll(".pl-loop-mark")
        .length,
    ).toBe(0);
  });

  it("dragging a trimmed pattern clip's lower-right corner updates both pattern and clip in one tx", async () => {
    const transport = new FakeTransport();
    // Pattern is 1 bar (3840), clip is looped to 2 bars (7680).
    const { clip, pattern } = await seedClip(transport, { len: 2 * BAR });
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    const edge = getByTestId(`playlist-clip-${clip}-edge-r-pattern`);
    fireEvent.mouseDown(edge, { clientX: 186, button: 0 });
    // dx = 96 px → grows to 3 bars (11520).
    fireEvent.mouseMove(window, { clientX: 282 });
    fireEvent.mouseUp(window, { clientX: 282 });

    await waitFor(() =>
      expect(
        getByTestId(`playlist-clip-${clip}`).getAttribute("data-len"),
      ).toBe(String(3 * BAR)),
    );
    expect(callsOf(spy, "begin_tx")).toHaveLength(1);
    expect(callsOf(spy, "set_pattern_length")[0][0]).toEqual({
      cmd: "set_pattern_length",
      args: { pattern, length_ticks: 3 * BAR, resize_clips: true },
    });
    expect(callsOf(spy, "trim_clip")[0][0]).toEqual({
      cmd: "trim_clip",
      args: { clip, len: 3 * BAR },
    });
    expect(callsOf(spy, "end_tx")).toHaveLength(1);
  });

  it("dragging a clip's left edge dispatches trim_clip with the new start", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedClip(transport, { start: 2 * BAR, len: BAR });
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    const edge = getByTestId(`playlist-clip-${clip}-edge-l`);
    fireEvent.mouseDown(edge, { clientX: 200, button: 0 });
    // dx = -86 px → -3440 ticks → start snaps 7680 → 3840.
    fireEvent.mouseMove(window, { clientX: 114 });
    fireEvent.mouseUp(window, { clientX: 114 });
    const trims = callsOf(spy, "trim_clip");
    expect(trims).toHaveLength(1);
    expect(trims[0][0]).toEqual({
      cmd: "trim_clip",
      args: { clip, start: BAR },
    });
    await waitFor(() => {
      const c = getByTestId(`playlist-clip-${clip}`);
      expect(c.getAttribute("data-start")).toBe(String(BAR));
      expect(c.getAttribute("data-len")).toBe(String(2 * BAR));
    });
  });

  it("Alt+click splits the clip at the snapped tick", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedClip(transport, { len: 2 * BAR });
    const { getByTestId, container } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    const el = getByTestId(`playlist-clip-${clip}`);
    // clientX 60 → 2400 ticks → bar-snapped to 3840, inside (0, 7680).
    fireEvent.mouseDown(el, { clientX: 60, button: 0, altKey: true });
    fireEvent.mouseUp(window, { clientX: 60 });
    const splits = callsOf(spy, "split_clip");
    expect(splits).toHaveLength(1);
    expect(splits[0][0]).toEqual({
      cmd: "split_clip",
      args: { clip, at: BAR },
    });
    // The mirror shows the head (same id, shortened) plus the tail.
    await waitFor(() => {
      expect(
        getByTestId(`playlist-clip-${clip}`).getAttribute("data-len"),
      ).toBe(String(BAR));
      expect(
        container.querySelectorAll(
          "[data-testid^='playlist-clip-'][data-start]",
        ),
      ).toHaveLength(2);
    });
  });

  it("the toolbar Split button splits the selected clip at the snapped playhead", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedClip(transport, { len: 2 * BAR });
    await dispatch(transport, {
      cmd: "set_playhead",
      args: { ticks: 2500 },
    });
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.mouseDown(getByTestId(`playlist-clip-${clip}`), {
      clientX: 5,
      button: 0,
    });
    fireEvent.mouseUp(window, { clientX: 5 });
    fireEvent.click(getByTestId("clip-split"));
    await waitFor(() => expect(callsOf(spy, "split_clip")).toHaveLength(1));
    // 2500 ticks bar-snapped to 3840.
    expect(callsOf(spy, "split_clip")[0][0]).toEqual({
      cmd: "split_clip",
      args: { clip, at: BAR },
    });
  });

  it("Ctrl+D duplicates the selection; copies stay linked to the same slot", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedClip(transport);
    const { getByTestId, container } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.mouseDown(getByTestId(`playlist-clip-${clip}`), {
      clientX: 5,
      button: 0,
    });
    fireEvent.mouseUp(window, { clientX: 5 });
    fireEvent.keyDown(getByTestId("playlist"), { key: "d", ctrlKey: true });

    const dups = callsOf(spy, "duplicate_clips");
    expect(dups).toHaveLength(1);
    expect(dups[0][0]).toEqual({
      cmd: "duplicate_clips",
      args: { clips: [clip] },
    });
    // The copy lands right after the original and shares its slot —
    // both clips now show the link mark.
    await waitFor(() => {
      const clips = container.querySelectorAll(
        "[data-testid^='playlist-clip-'][data-start]",
      );
      expect(clips).toHaveLength(2);
      const slots = [...clips].map((c) => c.getAttribute("data-slot"));
      expect(slots[0]).toBe(slots[1]);
      expect(container.querySelectorAll("[data-testid$='-link']")).toHaveLength(
        2,
      );
    });
  });

  it("Ctrl+A selects every clip", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedClip(transport);
    const { getByTestId } = await renderPlaylist(transport);
    expect(getByTestId(`playlist-clip-${clip}`).getAttribute("aria-selected")).toBe(
      "false",
    );
    fireEvent.keyDown(getByTestId("playlist"), { key: "a", ctrlKey: true });
    expect(getByTestId(`playlist-clip-${clip}`).getAttribute("aria-selected")).toBe(
      "true",
    );
  });

  it("Del deletes the selection via one delete_clips", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedClip(transport);
    const { getByTestId, queryByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.mouseDown(getByTestId(`playlist-clip-${clip}`), {
      clientX: 5,
      button: 0,
    });
    fireEvent.mouseUp(window, { clientX: 5 });
    fireEvent.keyDown(getByTestId("playlist"), { key: "Delete" });

    const dels = callsOf(spy, "delete_clips");
    expect(dels).toHaveLength(1);
    expect(dels[0][0]).toEqual({
      cmd: "delete_clips",
      args: { clips: [clip] },
    });
    await waitFor(() =>
      expect(queryByTestId(`playlist-clip-${clip}`)).toBeNull(),
    );
  });

  it("M toggles set_clip_muted on the selection and muted clips render dimmed", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedClip(transport);
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.mouseDown(getByTestId(`playlist-clip-${clip}`), {
      clientX: 5,
      button: 0,
    });
    fireEvent.mouseUp(window, { clientX: 5 });
    fireEvent.keyDown(getByTestId("playlist"), { key: "m" });

    const mutes = () => callsOf(spy, "set_clip_muted");
    expect(mutes()).toHaveLength(1);
    expect(mutes()[0][0]).toEqual({
      cmd: "set_clip_muted",
      args: { clips: [clip], muted: true },
    });
    await waitFor(() =>
      expect(
        getByTestId(`playlist-clip-${clip}`).classList.contains("muted"),
      ).toBe(true),
    );

    // A second M press sees the mirror's muted state and unmutes.
    fireEvent.keyDown(getByTestId("playlist"), { key: "m" });
    expect(mutes()).toHaveLength(2);
    expect(mutes()[1][0]).toEqual({
      cmd: "set_clip_muted",
      args: { clips: [clip], muted: false },
    });
    await waitFor(() =>
      expect(
        getByTestId(`playlist-clip-${clip}`).classList.contains("muted"),
      ).toBe(false),
    );
  });

  it("Make unique dispatches make_slot_unique and the clip loses its link mark", async () => {
    const transport = new FakeTransport();
    const { first, second } = await seedLinkedClips(transport);
    const { getByTestId, queryByTestId } = await renderPlaylist(transport);

    // Linked clips share a slot: both carry the link mark and the
    // Make unique button is armed for a single selected linked clip.
    expect(getByTestId(`playlist-clip-${first}-link`)).toBeTruthy();
    expect(getByTestId(`playlist-clip-${second}-link`)).toBeTruthy();
    const btn = getByTestId("clip-make-unique") as HTMLButtonElement;
    expect(btn.disabled).toBe(true);

    const spy = vi.spyOn(transport, "dispatch");
    fireEvent.mouseDown(getByTestId(`playlist-clip-${first}`), {
      clientX: 5,
      button: 0,
    });
    fireEvent.mouseUp(window, { clientX: 5 });
    await waitFor(() => expect(btn.disabled).toBe(false));

    const oldSlot = getByTestId(`playlist-clip-${first}`).getAttribute(
      "data-slot",
    );
    fireEvent.click(btn);
    const uniques = callsOf(spy, "make_slot_unique");
    expect(uniques).toHaveLength(1);
    expect(uniques[0][0]).toEqual({
      cmd: "make_slot_unique",
      args: { clip: first },
    });

    // The fork repointed this clip to a fresh slot — no clip shares
    // either slot any more, so both link marks are gone.
    await waitFor(() => {
      const c = getByTestId(`playlist-clip-${first}`);
      expect(c.getAttribute("data-slot")).not.toBe(oldSlot);
      expect(queryByTestId(`playlist-clip-${first}-link`)).toBeNull();
      expect(queryByTestId(`playlist-clip-${second}-link`)).toBeNull();
    });
  });
});

/** The single section block currently rendered (its testid carries
 * the fake-assigned id). */
const sectionBlock = (container: HTMLElement) =>
  container.querySelector<HTMLElement>(
    "[data-testid^='playlist-section-'][data-start]",
  );

describe("playlist sections lane", () => {
  it("sections lane: add, rename, remove dispatch section commands", async () => {
    const transport = new FakeTransport();
    const { container, getByTestId, queryByTestId } =
      await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    // No loop region set → the section covers the bar under the
    // playhead (bar 1, per the button's tooltip).
    fireEvent.click(getByTestId("playlist-add-section"));
    await waitFor(() => expect(callsOf(spy, "add_section")).toHaveLength(1));
    expect(callsOf(spy, "add_section")[0][0]).toEqual({
      cmd: "add_section",
      args: { name: "Section 1", start: 0, end: BAR },
    });

    // The mirror renders the labelled block.
    await waitFor(() => expect(sectionBlock(container)).toBeTruthy());
    const block = sectionBlock(container)!;
    const sectionId = block
      .getAttribute("data-testid")!
      .replace("playlist-section-", "");
    expect(block.getAttribute("data-start")).toBe("0");
    expect(block.getAttribute("data-end")).toBe(String(BAR));
    expect(block.textContent).toContain("Section 1");

    // Double-click the name → inline field → Enter commits ONE
    // update_section.
    fireEvent.dblClick(block.querySelector(".pl-section-name") as HTMLElement);
    const input = getByTestId(
      `playlist-section-${sectionId}-rename`,
    ) as HTMLInputElement;
    fireEvent.input(input, { target: { value: "Intro" } });
    fireEvent.keyDown(input, { key: "Enter" });
    const updates = callsOf(spy, "update_section");
    expect(updates).toHaveLength(1);
    expect(updates[0][0]).toEqual({
      cmd: "update_section",
      args: { section: sectionId, name: "Intro" },
    });
    await waitFor(() =>
      expect(
        getByTestId(`playlist-section-${sectionId}`).textContent,
      ).toContain("Intro"),
    );

    // The × on the block removes it.
    fireEvent.click(getByTestId(`playlist-section-${sectionId}-remove`));
    const removes = callsOf(spy, "remove_section");
    expect(removes).toHaveLength(1);
    expect(removes[0][0]).toEqual({
      cmd: "remove_section",
      args: { section: sectionId },
    });
    await waitFor(() =>
      expect(queryByTestId(`playlist-section-${sectionId}`)).toBeNull(),
    );
  });

  it("an open section rename survives an unrelated context refresh", async () => {
    const transport = new FakeTransport();
    const { section_id } = await dispatch(transport, {
      cmd: "add_section",
      args: { name: "Chorus", start: 0, end: BAR },
    });
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.dblClick(
      getByTestId(`playlist-section-${section_id}`).querySelector(
        ".pl-section-name",
      ) as HTMLElement,
    );
    const input = getByTestId(
      `playlist-section-${section_id}-rename`,
    ) as HTMLInputElement;
    fireEvent.input(input, { target: { value: "Verse 2" } });

    // A context refresh with the same sections but new objects (here
    // via an unrelated set_loop) must not remount the open input —
    // the playlist-loop element appearing proves the refresh landed.
    await dispatch(transport, {
      cmd: "set_loop",
      args: { start: 2 * BAR, end: 3 * BAR },
    });
    await waitFor(() => getByTestId("playlist-loop"));

    const same = getByTestId(
      `playlist-section-${section_id}-rename`,
    ) as HTMLInputElement;
    expect(same).toBe(input);
    expect(same.value).toBe("Verse 2");

    fireEvent.keyDown(input, { key: "Enter" });
    const updates = callsOf(spy, "update_section");
    expect(updates).toHaveLength(1);
    expect(updates[0][0]).toEqual({
      cmd: "update_section",
      args: { section: section_id, name: "Verse 2" },
    });
  });

  it("clicking a section sets the loop to it", async () => {
    const transport = new FakeTransport();
    const { section_id } = await dispatch(transport, {
      cmd: "add_section",
      args: { name: "Chorus", start: 2 * BAR, end: 6 * BAR },
    });
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.click(getByTestId(`playlist-section-${section_id}`));
    const loops = callsOf(spy, "set_loop");
    expect(loops).toHaveLength(1);
    expect(loops[0][0]).toEqual({
      cmd: "set_loop",
      args: { start: 2 * BAR, end: 6 * BAR },
    });
    // The mirror's loop_region drives the loop element.
    await waitFor(() => getByTestId("playlist-loop"));
  });

  it("+ Section covers the loop region when one is set", async () => {
    const transport = new FakeTransport();
    await dispatch(transport, {
      cmd: "set_loop",
      args: { start: BAR, end: 3 * BAR },
    });
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.click(getByTestId("playlist-add-section"));
    await waitFor(() => expect(callsOf(spy, "add_section")).toHaveLength(1));
    expect(callsOf(spy, "add_section")[0][0]).toEqual({
      cmd: "add_section",
      args: { name: "Section 1", start: BAR, end: 3 * BAR },
    });
  });
});

/** An audio track with one audio clip on a seeded file. */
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

describe("playlist audio clips", () => {
  it("audio clip renders and moves via move_clips", async () => {
    const transport = new FakeTransport();
    const { track, clip } = await seedAudioClip(transport);
    const { getByTestId, queryByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    // The audio track is a normal lane with a mute control; the clip
    // is a block labelled with the audio file's name, marked
    // data-kind="audio", with no slot or pattern loop marks.
    expect(getByTestId(`playlist-lane-${track}`)).toBeTruthy();
    expect(getByTestId(`track-mute-${track}`)).toBeTruthy();
    const el = getByTestId(`playlist-clip-${clip}`);
    expect(el.getAttribute("data-kind")).toBe("audio");
    expect(el.getAttribute("data-slot")).toBeNull();
    expect(el.getAttribute("data-start")).toBe("0");
    expect(el.getAttribute("data-len")).toBe(String(2 * BAR));
    expect(el.textContent).toContain("amen.wav");
    expect(el.querySelectorAll(".pl-loop-mark")).toHaveLength(0);
    expect(queryByTestId(`playlist-clip-${clip}-link`)).toBeNull();

    // The same body-drag pathway moves it.
    fireEvent.mouseDown(el, { clientX: 10, button: 0 });
    // dx = 130 px → 5200 ticks → bar-snapped to 3840.
    fireEvent.mouseMove(window, { clientX: 140 });
    fireEvent.mouseUp(window, { clientX: 140 });
    const moves = callsOf(spy, "move_clips");
    expect(moves).toHaveLength(1);
    expect(moves[0][0]).toEqual({
      cmd: "move_clips",
      args: { clips: [clip], delta: BAR },
    });
    await waitFor(() =>
      expect(
        getByTestId(`playlist-clip-${clip}`).getAttribute("data-start"),
      ).toBe(String(BAR)),
    );
  });

  it("audio clips take mute and delete through the same selection commands", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedAudioClip(transport);
    const { getByTestId, queryByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.mouseDown(getByTestId(`playlist-clip-${clip}`), {
      clientX: 5,
      button: 0,
    });
    fireEvent.mouseUp(window, { clientX: 5 });
    fireEvent.keyDown(getByTestId("playlist"), { key: "m" });
    expect(callsOf(spy, "set_clip_muted")).toHaveLength(1);
    expect(callsOf(spy, "set_clip_muted")[0][0]).toEqual({
      cmd: "set_clip_muted",
      args: { clips: [clip], muted: true },
    });
    await waitFor(() =>
      expect(
        getByTestId(`playlist-clip-${clip}`).classList.contains("muted"),
      ).toBe(true),
    );

    fireEvent.keyDown(getByTestId("playlist"), { key: "Delete" });
    expect(callsOf(spy, "delete_clips")).toHaveLength(1);
    await waitFor(() =>
      expect(queryByTestId(`playlist-clip-${clip}`)).toBeNull(),
    );
  });
});

describe("playlist clip gain + fades", () => {
  const selectClip = (
    utils: { getByTestId: (id: string) => HTMLElement },
    clip: string,
  ) => {
    fireEvent.mouseDown(utils.getByTestId(`playlist-clip-${clip}`), {
      clientX: 5,
      button: 0,
    });
    fireEvent.mouseUp(window, { clientX: 5 });
  };

  it("the controls hide with no selection or a pattern clip and show for one audio clip", async () => {
    const transport = new FakeTransport();
    const { clip: patternClip } = await seedClip(transport);
    const { clip } = await seedAudioClip(transport);
    const utils = await renderPlaylist(transport);
    const { getByTestId, queryByTestId } = utils;

    // Nothing selected → the fields stay out of the toolbar.
    expect(queryByTestId("clip-gain")).toBeNull();

    // A pattern clip is no gain/fade target either.
    selectClip(utils, patternClip);
    expect(queryByTestId("clip-gain")).toBeNull();

    // Exactly one audio clip → the docked fields mirror its values.
    selectClip(utils, clip);
    await waitFor(() => getByTestId("clip-gain"));
    expect((getByTestId("clip-gain") as HTMLInputElement).value).toBe("0");
    expect((getByTestId("clip-fade-in") as HTMLInputElement).value).toBe("0");
    expect((getByTestId("clip-fade-out") as HTMLInputElement).value).toBe("0");
    expect((getByTestId("clip-fade-curve") as HTMLSelectElement).value).toBe(
      "linear",
    );
  });

  it("changing the gain field dispatches exactly one set_clip_gain", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedAudioClip(transport);
    const utils = await renderPlaylist(transport);
    const { getByTestId } = utils;
    selectClip(utils, clip);
    await waitFor(() => getByTestId("clip-gain"));
    const spy = vi.spyOn(transport, "dispatch");

    // Typing alone commits nothing — the change event does.
    fireEvent.input(getByTestId("clip-gain"), { target: { value: "-6" } });
    expect(callsOf(spy, "set_clip_gain")).toHaveLength(0);

    fireEvent.change(getByTestId("clip-gain"), { target: { value: "-6" } });
    const gains = callsOf(spy, "set_clip_gain");
    expect(gains).toHaveLength(1);
    expect(gains[0][0]).toEqual({
      cmd: "set_clip_gain",
      args: { clip, gain_db: -6 },
    });
    // The mirror drives the field back.
    await waitFor(() =>
      expect((getByTestId("clip-gain") as HTMLInputElement).value).toBe("-6"),
    );
  });

  it("the fade-in field commits one set_clip_fades in ticks at the current tempo", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedAudioClip(transport);
    const utils = await renderPlaylist(transport);
    const { getByTestId } = utils;
    selectClip(utils, clip);
    await waitFor(() => getByTestId("clip-fade-in"));
    const spy = vi.spyOn(transport, "dispatch");

    // 250 ms at the fake's 90 bpm → ceil(250/1000 · 90/60 · 960) = 360 ticks.
    fireEvent.change(getByTestId("clip-fade-in"), { target: { value: "250" } });
    const fades = callsOf(spy, "set_clip_fades");
    expect(fades).toHaveLength(1);
    expect(fades[0][0]).toEqual({
      cmd: "set_clip_fades",
      args: { clip, fade_in: 360 },
    });
    // 360 ticks shows back as exactly 250 ms at 90 bpm.
    await waitFor(() =>
      expect((getByTestId("clip-fade-in") as HTMLInputElement).value).toBe(
        "250",
      ),
    );
  });

  it("the fade-out field and the curve select each commit one set_clip_fades", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedAudioClip(transport);
    const utils = await renderPlaylist(transport);
    const { getByTestId } = utils;
    selectClip(utils, clip);
    await waitFor(() => getByTestId("clip-fade-curve"));
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.change(getByTestId("clip-fade-out"), {
      target: { value: "125" },
    });
    let fades = callsOf(spy, "set_clip_fades");
    expect(fades).toHaveLength(1);
    // 125 ms at 90 bpm → ceil(180) = 180 ticks.
    expect(fades[0][0]).toEqual({
      cmd: "set_clip_fades",
      args: { clip, fade_out: 180 },
    });

    fireEvent.change(getByTestId("clip-fade-curve"), {
      target: { value: "equal_power" },
    });
    fades = callsOf(spy, "set_clip_fades");
    expect(fades).toHaveLength(2);
    expect(fades[1][0]).toEqual({
      cmd: "set_clip_fades",
      args: { clip, curve: "equal_power" },
    });
    await waitFor(() =>
      expect((getByTestId("clip-fade-curve") as HTMLSelectElement).value).toBe(
        "equal_power",
      ),
    );
  });
});

describe("playlist take picker", () => {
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

  it("hides for a one-take clip, shows for two takes, and the clip labels 'take k/n'", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedAudioClip(transport);
    const { clip: patternClip } = await seedClip(transport);
    const utils = await renderPlaylist(transport);
    const { getByTestId, queryByTestId } = utils;

    // A pattern clip is no take target — the whole props group hides.
    selectClip(utils, patternClip);
    expect(queryByTestId("clip-take")).toBeNull();

    // One take is no choice: the clip renders without the picker or
    // the take label.
    selectClip(utils, clip);
    await waitFor(() => getByTestId("clip-gain"));
    expect(queryByTestId("clip-take")).toBeNull();
    expect(queryByTestId(`playlist-clip-${clip}-take`)).toBeNull();

    // A re-record stacks a second take — the picker docks in and the
    // clip marks which one plays.
    transport.seedTake(clip);
    await waitFor(() => getByTestId("clip-take"));
    const picker = getByTestId("clip-take") as HTMLSelectElement;
    expect(picker.getAttribute("aria-label")).toBe("Active take");
    expect([...picker.options].map((o) => o.textContent)).toEqual([
      "Take 1",
      "Take 2",
    ]);
    // The seeded take is active, like a landed re-record.
    expect(picker.value).toBe("1");
    expect(getByTestId(`playlist-clip-${clip}-take`).textContent).toBe(
      "take 2/2",
    );
  });

  it("hides for a take-less clip mirror and a multi-clip selection", async () => {
    const transport = new FakeTransport();
    const ctx: ProjectContext = {
      project: {
        name: "t",
        tempo_bpm: 120,
        schema_version: 1,
        tracks: [
          {
            id: "t1",
            name: "Audio",
            kind: { type: "audio", arm: false, monitor: false },
            clips: [
              {
                type: "audio_clip",
                id: "c1",
                takes: [],
                active: 0,
                start: 0,
                len: BAR,
                gain_db: 0,
                fade_in: 0,
                fade_out: 0,
                fade_curve: "linear",
                muted: false,
              },
              {
                type: "audio_clip",
                id: "c2",
                takes: [
                  { audio: "a1", src_offset_sec: 0 },
                  { audio: "a1", src_offset_sec: 0 },
                ],
                active: 0,
                start: 2 * BAR,
                len: BAR,
                gain_db: 0,
                fade_in: 0,
                fade_out: 0,
                fade_curve: "linear",
                muted: false,
              },
            ],
          },
        ],
        audio: {},
      },
      can_undo: false,
      can_redo: false,
      project_path: null,
      open_tx_label: null,
      warnings: [],
    };
    const utils = render(() => (
      <Playlist transport={transport} context={() => ctx} />
    ));
    const { getByTestId, queryByTestId } = utils;

    // Zero takes renders a clip but no picker or take label.
    selectClip(utils, "c1");
    await waitFor(() => getByTestId("clip-gain"));
    expect(queryByTestId("clip-take")).toBeNull();
    expect(queryByTestId("playlist-clip-c1-take")).toBeNull();

    // A two-take clip shows it; adding a second clip to the selection
    // hides the whole single-clip group.
    selectClip(utils, "c2");
    await waitFor(() => getByTestId("clip-take"));
    expect(getByTestId("playlist-clip-c2-take").textContent).toBe("take 1/2");
    selectClip(utils, "c1", { shiftKey: true });
    expect(queryByTestId("clip-take")).toBeNull();
  });

  it("picking a take dispatches one set_active_take; the mirror updates the picker and the clip label", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedAudioClip(transport);
    const retake = transport.seedAudio({
      name: "retake.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 44100,
    });
    transport.seedTake(clip, retake);
    const utils = await renderPlaylist(transport);
    const { getByTestId } = utils;
    selectClip(utils, clip);
    await waitFor(() => getByTestId("clip-take"));
    const spy = vi.spyOn(transport, "dispatch");

    // Take 2 plays retake.wav — the name follows the active take.
    expect(getByTestId(`playlist-clip-${clip}`).textContent).toContain(
      "retake.wav",
    );
    fireEvent.change(getByTestId("clip-take"), { target: { value: "0" } });
    const picks = callsOf(spy, "set_active_take");
    expect(picks).toHaveLength(1);
    expect(picks[0][0]).toEqual({
      cmd: "set_active_take",
      args: { clip, take: 0 },
    });

    // The mirror drives the picker, the badge and the file name.
    await waitFor(() => {
      expect((getByTestId("clip-take") as HTMLSelectElement).value).toBe("0");
      expect(getByTestId(`playlist-clip-${clip}-take`).textContent).toBe(
        "take 1/2",
      );
      expect(getByTestId(`playlist-clip-${clip}`).textContent).toContain(
        "amen.wav",
      );
    });
  });
});

describe("playlist normalize + strip silence", () => {
  const clickClip = (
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

  it("the controls hide with no selection or a pattern-only selection and show for an audio clip", async () => {
    const transport = new FakeTransport();
    const { clip: patternClip } = await seedClip(transport);
    const { clip } = await seedAudioClip(transport);
    const utils = await renderPlaylist(transport);
    const { getByTestId, queryByTestId } = utils;

    // Nothing selected → the group stays out of the toolbar.
    expect(queryByTestId("clip-normalize")).toBeNull();
    expect(queryByTestId("clip-strip-silence")).toBeNull();

    // A pattern clip is no normalize/strip target either.
    clickClip(utils, patternClip);
    expect(queryByTestId("clip-normalize")).toBeNull();
    expect(queryByTestId("clip-strip-silence")).toBeNull();

    // An audio clip docks the controls with the core's defaults.
    clickClip(utils, clip);
    await waitFor(() => getByTestId("clip-normalize"));
    getByTestId("clip-strip-silence");
    expect(
      (getByTestId("clip-normalize-target") as HTMLInputElement).value,
    ).toBe("-1");
    expect((getByTestId("strip-threshold") as HTMLInputElement).value).toBe(
      "-50",
    );
    expect((getByTestId("strip-min-silence") as HTMLInputElement).value).toBe(
      "200",
    );
    expect((getByTestId("strip-pad") as HTMLInputElement).value).toBe("10");
    expect((getByTestId("strip-fade") as HTMLInputElement).value).toBe("5");
  });

  it("Normalize dispatches exactly one normalize_clips with only the audio clip ids", async () => {
    const transport = new FakeTransport();
    const { clip: patternClip } = await seedClip(transport);
    const { track, clip } = await seedAudioClip(transport);
    const utils = await renderPlaylist(transport);
    const { getByTestId } = utils;
    // A mixed selection: the pattern clip never reaches the dispatch.
    clickClip(utils, patternClip);
    clickClip(utils, clip, { shiftKey: true });
    await waitFor(() => getByTestId("clip-normalize"));
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.input(getByTestId("clip-normalize-target"), {
      target: { value: "-3" },
    });
    fireEvent.click(getByTestId("clip-normalize"));
    const norms = callsOf(spy, "normalize_clips");
    expect(norms).toHaveLength(1);
    expect(norms[0][0]).toEqual({
      cmd: "normalize_clips",
      args: { ids: [clip], target_db: -3 },
    });
    // The fake assumes a 0 dBFS peak: gain_db lands on the target.
    const tr = (await transport.query({
      query: "get_track",
      args: { track },
    })) as { track: { clips: { id: string; gain_db?: number }[] } };
    expect(tr.track.clips.find((c) => c.id === clip)?.gain_db).toBe(-3);
  });

  it("Strip silence dispatches one strip_silence with the four field values and selects the returned ids", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedAudioClip(transport);
    const utils = await renderPlaylist(transport);
    const { getByTestId } = utils;
    clickClip(utils, clip);
    await waitFor(() => getByTestId("clip-strip-silence"));

    fireEvent.input(getByTestId("strip-threshold"), {
      target: { value: "-40" },
    });
    fireEvent.input(getByTestId("strip-min-silence"), {
      target: { value: "150" },
    });
    fireEvent.input(getByTestId("strip-pad"), { target: { value: "20" } });
    fireEvent.input(getByTestId("strip-fade"), { target: { value: "8" } });
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.click(getByTestId("clip-strip-silence"));
    const strips = callsOf(spy, "strip_silence");
    expect(strips).toHaveLength(1);
    expect(strips[0][0]).toEqual({
      cmd: "strip_silence",
      args: {
        ids: [clip],
        threshold_db: -40,
        min_silence_ms: 150,
        pad_ms: 20,
        fade_ms: 8,
      },
    });
    // The fake reports "nothing silent" — the empty replacement list
    // clears the selection.
    await waitFor(() =>
      expect(
        getByTestId(`playlist-clip-${clip}`).classList.contains("selected"),
      ).toBe(false),
    );
  });

  it("a fade under 5 ms is refused locally — no dispatch, the range is named", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedAudioClip(transport);
    const utils = await renderPlaylist(transport);
    const { getByTestId } = utils;
    clickClip(utils, clip);
    await waitFor(() => getByTestId("strip-fade"));
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.input(getByTestId("strip-fade"), { target: { value: "3" } });
    fireEvent.click(getByTestId("clip-strip-silence"));
    expect(callsOf(spy, "strip_silence")).toHaveLength(0);
    await waitFor(() => getByTestId("playlist-error"));
    // Plain words on screen; the raw field name stays on the title.
    expect(getByTestId("playlist-error").textContent).toContain("fade");
    expect(getByTestId("playlist-error").textContent).toContain("5");
    expect(getByTestId("playlist-error").title).toContain("fade_ms");
  });
});

describe("playlist audio clip waveforms", () => {
  it("audio clip draws a waveform from audio_peaks — fetched once per audio id", async () => {
    const transport = new FakeTransport();
    const { track, audio, clip } = await seedAudioClip(transport);
    // A second clip of the same file shares the fetch.
    const clip2 = (
      await dispatch(transport, {
        cmd: "add_audio_clip",
        args: { track, audio, start: 4 * BAR, len: BAR },
      })
    ).clip_id as string;
    const qSpy = vi.spyOn(transport, "query");
    const { getByTestId } = await renderPlaylist(transport);

    await waitFor(() => {
      expect(getByTestId(`playlist-wave-${clip}`)).toBeTruthy();
      expect(getByTestId(`playlist-wave-${clip2}`)).toBeTruthy();
    });
    const peakCalls = qSpy.mock.calls.filter(
      ([q]) => (q as { query?: string }).query === "audio_peaks",
    );
    expect(peakCalls).toHaveLength(1);
    expect(peakCalls[0][0]).toEqual({
      query: "audio_peaks",
      args: { audio, buckets: 2048 },
    });
  });

  it("waveform window follows src_offset and clip length", async () => {
    const transport = new FakeTransport();
    transport.seedAudio({
      id: "a1",
      name: "clip.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 44100, // exactly one second of audio
    });
    const audioClip = (id: string, src: number, len: number) => ({
      type: "audio_clip" as const,
      id,
      takes: [{ audio: "a1", src_offset_sec: src }],
      active: 0,
      start: 0,
      len,
      gain_db: 0,
      fade_in: 0,
      fade_out: 0,
      fade_curve: "linear",
      muted: false,
      audio: "a1",
      src_offset_sec: src,
    });
    const ctx: ProjectContext = {
      project: {
        name: "t",
        tempo_bpm: 120,
        schema_version: 1,
        tracks: [
          {
            id: "t1",
            name: "Audio",
            kind: { type: "audio", arm: false, monitor: false },
            clips: [
              // 960 ticks = one beat = 0.5 s at 120 bpm → [0.25, 0.75] of 1 s
              audioClip("c1", 0.25, 960),
              // 4 bars = 2 s at 120 bpm → [0.5, 2.5], clamps at file end
              audioClip("c2", 0.5, 4 * BAR),
            ],
          },
        ],
        audio: {
          a1: {
            id: "a1",
            hash: "h",
            name: "clip.wav",
            sample_rate: 44100,
            channels: 2,
            frames: 44100,
          },
        },
      },
      can_undo: false,
      can_redo: false,
      project_path: null,
      open_tx_label: null,
      warnings: [],
    };
    const { getByTestId } = render(() => (
      <Playlist transport={transport} context={() => ctx} />
    ));

    // 2048 buckets over the 1 s file → 1/2048 s per bucket.
    await waitFor(() => {
      const w1 = getByTestId("playlist-wave-c1");
      expect(w1.getAttribute("data-bucket-start")).toBe("512");
      expect(w1.getAttribute("data-bucket-end")).toBe("1536");
      expect(w1.getAttribute("data-buckets-drawn")).toBe("1024");

      const w2 = getByTestId("playlist-wave-c2");
      expect(w2.getAttribute("data-bucket-start")).toBe("1024");
      expect(w2.getAttribute("data-bucket-end")).toBe("2048");
      expect(w2.getAttribute("data-buckets-drawn")).toBe("1024");
    });
  });

  it("audio_peaks error leaves the clip without a waveform", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedAudioClip(transport);
    // e.g. the blob has not synced to this machine yet.
    const real = transport.query.bind(transport);
    const qSpy = vi
      .spyOn(transport, "query")
      .mockImplementation((q) =>
        (q as { query?: string }).query === "audio_peaks"
          ? Promise.reject(new Error("audio_not_synced"))
          : real(q),
      );
    const { getByTestId, queryByTestId } = await renderPlaylist(transport);

    await waitFor(() => getByTestId(`playlist-clip-${clip}`));
    await waitFor(() =>
      expect(
        qSpy.mock.calls.some(
          ([q]) => (q as { query?: string }).query === "audio_peaks",
        ),
      ).toBe(true),
    );
    // Let the rejected fetch settle through the cache promise.
    await new Promise((r) => setTimeout(r, 0));
    expect(queryByTestId(`playlist-wave-${clip}`)).toBeNull();
    expect(getByTestId(`playlist-clip-${clip}`)).toBeTruthy();
  });
});

/** A track with one pattern clip whose slot holds `variants`
 * alternatives (variant 0 active). */
const seedStack = async (transport: FakeTransport, variants: number) => {
  const { track_id } = await dispatch(transport, {
    cmd: "add_track",
    args: { kind: "instrument" },
  });
  const { pattern_id, slot_id } = await dispatch(transport, {
    cmd: "create_pattern",
    args: { track: track_id },
  });
  for (let i = 0; i < variants - 1; i++) {
    await dispatch(transport, {
      cmd: "add_alternative",
      args: { slot: slot_id, from: "empty" },
    });
  }
  // Flip back to variant 0 so tests start from a known active index.
  await dispatch(transport, {
    cmd: "set_active_alternative",
    args: { slot: slot_id, index: 0 },
  });
  const { clip_id } = await dispatch(transport, {
    cmd: "add_pattern_clip",
    args: { track: track_id, slot: slot_id, start: 0 },
  });
  return {
    track: track_id as string,
    pattern: pattern_id as string,
    slot: slot_id as string,
    clip: clip_id as string,
  };
};

const slotVariants = async (transport: FakeTransport, slot: string) =>
  (await transport.query({ query: "get_slot", args: { slot } })) as {
    active: number;
    variants: unknown[];
  };

describe("playlist stacks", () => {
  it("stack badge shows the alternative count", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedStack(transport, 3);
    const { clip: single } = await seedClip(transport);
    const { getByTestId, queryByTestId } = await renderPlaylist(transport);

    const badge = getByTestId(`playlist-clip-${clip}-stack`);
    expect(badge.textContent).toBe("3");

    // A one-alternative slot shows the dice badge — the mouse path to
    // the popover's Dice button a keyboard-only Shift+D would roll.
    const singleBadge = getByTestId(`playlist-clip-${single}-stack`);
    expect(singleBadge.querySelector("svg")).not.toBeNull();
    expect(singleBadge.title).toContain("1 alternative");
    fireEvent.click(singleBadge);
    await waitFor(() => getByTestId("stack-popover"));
    expect(getByTestId("stack-dice")).toBeTruthy();
    fireEvent.click(singleBadge);
    await waitFor(() => expect(queryByTestId("stack-popover")).toBeNull());

    // Clicking it opens the docked popover listing every alternative.
    fireEvent.click(badge);
    await waitFor(() => getByTestId("stack-popover"));
    const slotId = getByTestId(`playlist-clip-${clip}`).getAttribute(
      "data-slot",
    );
    expect(getByTestId("stack-popover").getAttribute("data-slot")).toBe(slotId);
    for (const i of [0, 1, 2]) {
      expect(getByTestId(`stack-variant-${i}`)).toBeTruthy();
    }

    // Clicking the badge again closes it; reopening + Escape closes
    // it too.
    fireEvent.click(badge);
    await waitFor(() => expect(queryByTestId("stack-popover")).toBeNull());
    fireEvent.click(badge);
    await waitFor(() => getByTestId("stack-popover"));
    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() => expect(queryByTestId("stack-popover")).toBeNull());
  });

  it("] flips to the next alternative via set_active_alternative", async () => {
    const transport = new FakeTransport();
    const { clip, slot } = await seedStack(transport, 2);
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.mouseDown(getByTestId(`playlist-clip-${clip}`), {
      clientX: 5,
      button: 0,
    });
    fireEvent.mouseUp(window, { clientX: 5 });
    fireEvent.keyDown(getByTestId("playlist"), { key: "]" });

    const flips = () => callsOf(spy, "set_active_alternative");
    expect(flips()).toHaveLength(1);
    expect(flips()[0][0]).toEqual({
      cmd: "set_active_alternative",
      args: { slot, index: 1, quantize: "bar" },
    });
    // The mirror drives the next flip: ] again wraps around to 0,
    // [ steps back to 1.
    await waitFor(async () =>
      expect((await slotVariants(transport, slot)).active).toBe(1),
    );
    fireEvent.keyDown(getByTestId("playlist"), { key: "]" });
    expect(flips()[1][0]).toEqual({
      cmd: "set_active_alternative",
      args: { slot, index: 0, quantize: "bar" },
    });
    await waitFor(async () =>
      expect((await slotVariants(transport, slot)).active).toBe(0),
    );
    fireEvent.keyDown(getByTestId("playlist"), { key: "[" });
    expect(flips()[2][0]).toEqual({
      cmd: "set_active_alternative",
      args: { slot, index: 1, quantize: "bar" },
    });
  });

  it("[ and ] dispatch nothing with no selection or one alternative", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedStack(transport, 1);
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    // Nothing selected → no dispatch.
    fireEvent.keyDown(getByTestId("playlist"), { key: "]" });
    expect(callsOf(spy, "set_active_alternative")).toHaveLength(0);

    // A single-alternative slot has nowhere to flip to.
    fireEvent.mouseDown(getByTestId(`playlist-clip-${clip}`), {
      clientX: 5,
      button: 0,
    });
    fireEvent.mouseUp(window, { clientX: 5 });
    fireEvent.keyDown(getByTestId("playlist"), { key: "]" });
    fireEvent.keyDown(getByTestId("playlist"), { key: "[" });
    expect(callsOf(spy, "set_active_alternative")).toHaveLength(0);
  });

  it("keep then clean stack leaves one alternative", async () => {
    const transport = new FakeTransport();
    const { clip, slot } = await seedStack(transport, 3);
    const { getByTestId, queryByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.click(getByTestId(`playlist-clip-${clip}-stack`));
    await waitFor(() => getByTestId("stack-popover"));
    // No keeper yet — Clean is disabled rather than erroring.
    expect((getByTestId("stack-clean") as HTMLButtonElement).disabled).toBe(
      true,
    );

    fireEvent.click(getByTestId("stack-keep-1"));
    expect(callsOf(spy, "set_keeper")[0][0]).toEqual({
      cmd: "set_keeper",
      args: { slot, index: 1 },
    });
    await waitFor(() =>
      expect((getByTestId("stack-clean") as HTMLButtonElement).disabled).toBe(
        false,
      ),
    );
    expect(getByTestId("stack-variant-1").hasAttribute("data-keeper")).toBe(
      true,
    );

    fireEvent.click(getByTestId("stack-clean"));
    expect(callsOf(spy, "clean_stack")[0][0]).toEqual({
      cmd: "clean_stack",
      args: { slot },
    });
    // The stack collapsed to the keeper: one variant, the popover
    // closed itself; the badge stays as the single-alternative dice.
    await waitFor(async () =>
      expect((await slotVariants(transport, slot)).variants).toHaveLength(1),
    );
    await waitFor(() => {
      expect(queryByTestId("stack-popover")).toBeNull();
    });
    const remaining = getByTestId(`playlist-clip-${clip}-stack`);
    expect(remaining.querySelector("svg")).not.toBeNull();
    expect(remaining.title).toContain("1 alternative");
  });

  it("the popover flips a variant and removes one through dispatch", async () => {
    const transport = new FakeTransport();
    const { clip, slot } = await seedStack(transport, 2);
    const { getByTestId, queryByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.click(getByTestId(`playlist-clip-${clip}-stack`));
    await waitFor(() => getByTestId("stack-popover"));
    expect(getByTestId("stack-variant-0").hasAttribute("data-active")).toBe(
      true,
    );

    fireEvent.click(
      getByTestId("stack-variant-1").querySelector(
        ".stack-flip",
      ) as HTMLElement,
    );
    expect(callsOf(spy, "set_active_alternative")[0][0]).toEqual({
      cmd: "set_active_alternative",
      args: { slot, index: 1, quantize: "bar" },
    });
    await waitFor(() =>
      expect(getByTestId("stack-variant-1").hasAttribute("data-active")).toBe(
        true,
      ),
    );

    fireEvent.click(getByTestId("stack-remove-1"));
    expect(callsOf(spy, "remove_alternative")[0][0]).toEqual({
      cmd: "remove_alternative",
      args: { slot, index: 1 },
    });
    await waitFor(() => expect(queryByTestId("stack-variant-1")).toBeNull());
  });

  it("Ctrl+Shift+D adds an alternative", async () => {
    const transport = new FakeTransport();
    const { clip, slot } = await seedStack(transport, 2);
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.mouseDown(getByTestId(`playlist-clip-${clip}`), {
      clientX: 5,
      button: 0,
    });
    fireEvent.mouseUp(window, { clientX: 5 });
    fireEvent.keyDown(getByTestId("playlist"), {
      key: "D",
      ctrlKey: true,
      shiftKey: true,
    });

    const adds = callsOf(spy, "add_alternative");
    expect(adds).toHaveLength(1);
    expect(adds[0][0]).toEqual({
      cmd: "add_alternative",
      args: { slot, from: "copy_active" },
    });
    // Ctrl+Shift+D grows the stack, it does not duplicate the clip.
    expect(callsOf(spy, "duplicate_clips")).toHaveLength(0);
    // The badge now counts 3 — the mirror drove the update.
    await waitFor(() =>
      expect(getByTestId(`playlist-clip-${clip}-stack`).textContent).toBe("3"),
    );
  });

  it("Shift+D dices the selected clip's slot", async () => {
    const transport = new FakeTransport();
    const { clip, slot, pattern } = await seedStack(transport, 2);
    await dispatch(transport, {
      cmd: "add_notes",
      args: {
        pattern,
        notes: [
          { key: 36, start: 0, len: 240 },
          { key: 38, start: 960, len: 240 },
        ],
      },
    });
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.mouseDown(getByTestId(`playlist-clip-${clip}`), {
      clientX: 5,
      button: 0,
    });
    fireEvent.mouseUp(window, { clientX: 5 });
    const before = (await slotVariants(transport, slot)).variants.length;
    fireEvent.keyDown(getByTestId("playlist"), { key: "D", shiftKey: true });

    // Exactly one dice dispatch — not the copy or clip-duplicate paths.
    const dice = callsOf(spy, "dice");
    expect(dice).toHaveLength(1);
    expect(dice[0][0]).toEqual({
      cmd: "dice",
      args: { slot, clip, strength: 0.5, move: "surprise" },
    });
    expect(callsOf(spy, "add_alternative")).toHaveLength(0);
    expect(callsOf(spy, "duplicate_clips")).toHaveLength(0);
    // The roll lands on top of the stack — the mirror grew it to 3.
    await waitFor(async () =>
      expect((await slotVariants(transport, slot)).variants).toHaveLength(
        before + 1,
      ),
    );
    await waitFor(() =>
      expect(getByTestId(`playlist-clip-${clip}-stack`).textContent).toBe("3"),
    );
  });

  it("Shift+D without a selection dispatches nothing", async () => {
    const transport = new FakeTransport();
    await seedStack(transport, 2);
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.keyDown(getByTestId("playlist"), { key: "D", shiftKey: true });
    expect(callsOf(spy, "dice")).toHaveLength(0);
  });
});

describe("playlist multiplayer presence", () => {
  /** A list_peers reply with one connected peer; `selection` is meant
   * to be mutated — the hosting poll picks changes up on its next
   * 1 s tick, like the SharePanel avatar test does. */
  const peerReply = () => ({
    peers: [
      {
        peer: "peer-aa",
        name: "Sam",
        connected: true,
        presence: {
          view: "playlist",
          target: null,
          selection: [] as string[],
          playing: false,
          agent_busy: false,
        },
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
  });

  const mockListPeers = (
    transport: FakeTransport,
    reply: ReturnType<typeof peerReply>,
  ) => {
    const real = transport.query.bind(transport);
    vi.spyOn(transport, "query").mockImplementation((q) =>
      (q as { query?: string }).query === "list_peers"
        ? Promise.resolve(reply)
        : real(q),
    );
  };

  it("playlist_outlines_peer_selected_clip_in_peer_color", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedClip(transport);
    const reply = peerReply();
    mockListPeers(transport, reply);
    const { getByTestId, queryByTestId } = await renderPlaylist(transport);
    const clipEl = getByTestId(`playlist-clip-${clip}`);
    const slot = clipEl.getAttribute("data-slot");
    expect(typeof slot).toBe("string");

    // The peer has nothing selected yet → no ring, no tag.
    expect(clipEl.getAttribute("style") ?? "").not.toContain("inset 0 0 0");
    expect(queryByTestId(`playlist-peer-tag-${clip}`)).toBeNull();

    // The peer selects the clip's slot (clips travel as their entity,
    // the slot) — the next poll draws a 2 px ring in the peer's color.
    reply.peers[0].presence.selection = [slot!];
    await waitFor(
      () =>
        expect(clipEl.getAttribute("style") ?? "").toContain(
          `inset 0 0 0 2px ${peerColor("peer-aa")}`,
        ),
      { timeout: 3000 },
    );
    // ... and the first selected element carries the initials tag —
    // the peer "cursor". The label is the peer's display name ("Sam"
    // → "SA"), the id only on the data-peer attribute.
    const tag = getByTestId(`playlist-peer-tag-${clip}`);
    expect(tag.getAttribute("data-peer")).toBe("peer-aa");
    expect(tag.textContent).toBe("SA");
    expect(tag.getAttribute("title")).toContain("Sam");
    expect(tag.getAttribute("title")).not.toContain("peer-aa");
  });

  it("a remote edit flashes its elements in the peer's color with one name tag", async () => {
    const transport = new FakeTransport();
    const { track, clip } = await seedClip(transport);
    const reply = peerReply();
    mockListPeers(transport, reply);
    const { getByTestId, queryByTestId, getAllByTestId } =
      await renderPlaylist(transport);
    await waitFor(() => expect(inSession()).toBe(true));
    const clipEl = getByTestId(`playlist-clip-${clip}`);
    const slot = clipEl.getAttribute("data-slot");
    expect(typeof slot).toBe("string");

    // Nothing edited yet → no rings.
    expect(queryByTestId(`playlist-flash-track-${track}`)).toBeNull();
    expect(queryByTestId(`playlist-flash-clip-${clip}`)).toBeNull();

    // The peer edits the track and the clip's slot in one burst — both
    // elements ring in the peer's color, but the name tag lands on the
    // first element only (the lane head).
    reply.recent_edits = [
      {
        seq: 1,
        peer: "peer-aa",
        doc_peer: "7",
        agent: false,
        entities: [track, slot!],
      },
    ];
    pollPeers();
    await waitFor(() => getByTestId(`playlist-flash-track-${track}`));
    const headFlash = getByTestId(`playlist-flash-track-${track}`);
    expect(headFlash.getAttribute("style") ?? "").toContain(
      `inset 0 0 0 2px ${peerColor("peer-aa")}`,
    );
    expect(headFlash.getAttribute("aria-hidden")).toBe("true");
    const clipFlash = getByTestId(`playlist-flash-clip-${clip}`);
    expect(clipFlash.getAttribute("style") ?? "").toContain(
      `inset 0 0 0 2px ${peerColor("peer-aa")}`,
    );

    const tag = getByTestId(`playlist-flash-tag-track-${track}`);
    expect(tag.textContent).toBe("Sam");
    expect(tag.getAttribute("aria-hidden")).toBe("true");
    // One tag per peer per view — the clip rings untagged.
    expect(queryByTestId(`playlist-flash-tag-${clip}`)).toBeNull();

    // One polite line names the edited entity once for the burst.
    const lines = getAllByTestId("edit-flash-status");
    expect(lines).toHaveLength(1);
    expect(lines[0].textContent).toMatch(/^Sam edited \S/);

    // …and the ring goes away when the flash ends (~1.5 s).
    await waitFor(
      () => expect(queryByTestId(`playlist-flash-clip-${clip}`)).toBeNull(),
      { timeout: 4000 },
    );
    expect(queryByTestId("edit-flash-status")).toBeNull();
  });

  it("an agent-origin edit's tag reads the peer's agent", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedClip(transport);
    const reply = peerReply();
    mockListPeers(transport, reply);
    const { getByTestId } = await renderPlaylist(transport);
    await waitFor(() => expect(inSession()).toBe(true));
    const slot = getByTestId(`playlist-clip-${clip}`).getAttribute("data-slot");

    reply.recent_edits = [
      {
        seq: 1,
        peer: "peer-aa",
        doc_peer: "7",
        agent: true,
        entities: [slot!],
      },
    ];
    pollPeers();
    await waitFor(() => getByTestId(`playlist-flash-tag-${clip}`));
    expect(getByTestId(`playlist-flash-tag-${clip}`).textContent).toBe(
      "Sam's agent",
    );
  });

  it("local_selection_dispatches_select_in_session", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedClip(transport);
    await dispatch(transport, { cmd: "create_invite", args: {} });
    const { getByTestId } = await renderPlaylist(transport);
    // The store's first list_peers read reports the hosting session.
    await waitFor(() => expect(inSession()).toBe(true));
    const spy = vi.spyOn(transport, "dispatch");
    const clipEl = getByTestId(`playlist-clip-${clip}`);
    const slot = clipEl.getAttribute("data-slot");

    fireEvent.mouseDown(clipEl, { clientX: 5, button: 0 });
    fireEvent.mouseUp(window, { clientX: 5 });

    // Debounced ~100 ms: exactly one select, carrying the clip's
    // entity id — its slot — which the host rebroadcasts as our
    // presence.selection.
    await waitFor(() => expect(callsOf(spy, "select")).toHaveLength(1), {
      timeout: 3000,
    });
    expect(callsOf(spy, "select")[0][0]).toEqual({
      cmd: "select",
      args: { entities: [slot] },
    });
  });

  it("no_select_dispatch_outside_session", async () => {
    const transport = new FakeTransport();
    const { clip } = await seedClip(transport);
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.mouseDown(getByTestId(`playlist-clip-${clip}`), {
      clientX: 5,
      button: 0,
    });
    fireEvent.mouseUp(window, { clientX: 5 });

    // Past the debounce window: no select leaves the app while offline.
    await new Promise((r) => setTimeout(r, 300));
    expect(callsOf(spy, "select")).toHaveLength(0);
  });
});
