/**
 * Tauri OS file drop → playlist. In the desktop app the webview reports
 * real file paths plus a PHYSICAL-pixel position; Playlist maps it
 * through document.elementFromPoint (CSS px — position ÷
 * devicePixelRatio) to the lane under it and runs dropAudioFiles:
 * import_audio + add_audio_clip on the hovered audio lane, or one
 * add_track {kind:"audio"} first when the drop lands on an instrument
 * lane or empty space — all inside one begin_tx…end_tx.
 *
 * These tests stub __TAURI_INTERNALS__ and the webview module so the
 * onMount listener registers here, lay the rendered lanes out (jsdom
 * has no layout and no elementFromPoint — both are stubbed), and fire
 * the captured onDragDropEvent handler like the webview would.
 */
import { cleanup, render, waitFor } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import type { Command, DispatchResult } from "./transport";
import { FakeTransport } from "./transport/fake";

// keys.ts picks TauriKeyStore the moment __TAURI_INTERNALS__ is set;
// its invoke calls must not reach a real Tauri IPC bridge.
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(null)),
}));

/** The webview drag-drop event, as far as Playlist reads it. */
interface DragDropEvent {
  payload: {
    type: "enter" | "over" | "drop" | "leave";
    paths: string[];
    position: { x: number; y: number };
  };
}

const tauri = vi.hoisted(() => ({
  /** Handlers the component registered via onDragDropEvent. */
  handlers: [] as ((event: DragDropEvent) => void)[],
  /** The unlisten onDragDropEvent resolves with. */
  unlisten: vi.fn(),
}));

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: (cb: (event: DragDropEvent) => void) => {
      tauri.handlers.push(cb);
      return Promise.resolve(tauri.unlisten);
    },
  }),
}));

const BAR = 3840;
/** Lane headers are fixed-width; clip areas start right of them. */
const LANE_HEAD_PX = 192;

/** The commands a drop itself dispatches; mirror refetches (e.g.
 * list_history) are filtered out of the assertions. */
const DROP_CMDS = new Set([
  "begin_tx",
  "import_audio",
  "add_track",
  "add_audio_clip",
  "end_tx",
]);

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

const addTrack = async (
  transport: FakeTransport,
  kind: "instrument" | "audio",
) =>
  (await dispatch(transport, { cmd: "add_track", args: { kind } }))
    .track_id as string;

const renderPlaylist = async (transport: FakeTransport) => {
  const utils = render(() => <App transport={transport} />);
  await dispatch(transport, { cmd: "show", args: { view: "playlist" } });
  await waitFor(() => utils.getByTestId("playlist"));
  return utils;
};

// ---------------------------------------------------------------------------
// jsdom has no layout: each lane's clip area gets a box, and the
// elementFromPoint stub hit-tests those boxes like a browser would —
// the drop position (not a hardcoded element) picks the lane.

const boxes = new Map<
  Element,
  { left: number; top: number; right: number; bottom: number }
>();

const layOut = (
  el: Element,
  box: { left: number; top: number; width: number; height: number },
) => {
  const rect = {
    left: box.left,
    top: box.top,
    right: box.left + box.width,
    bottom: box.top + box.height,
  };
  boxes.set(el, rect);
  (el as HTMLElement).getBoundingClientRect = () =>
    ({
      ...rect,
      width: box.width,
      height: box.height,
      x: box.left,
      y: box.top,
      toJSON: () => ({}),
    }) as DOMRect;
};

const hitTest = (x: number, y: number): Element | null => {
  let hit: Element | null = null;
  for (const [el, r] of boxes) {
    const inside = x >= r.left && x < r.right && y >= r.top && y < r.bottom;
    // Deepest box wins: a child inside a laid-out parent shadows it.
    if (inside && (hit === null || hit.contains(el))) hit = el;
  }
  return hit;
};

const laneClips = (utils: ReturnType<typeof render>, track: string) =>
  utils
    .getByTestId(`playlist-lane-${track}`)
    .querySelector(".pl-lane-clips") as HTMLElement;

/** FakeTransport has no filesystem so its import_audio always errs —
 * a real core resolves the dropped path instead. Answer import_audio
 * with an id registered via seedAudio; every other command (add_track,
 * add_audio_clip, tx markers) runs against real fake state. */
const stubImport = (transport: FakeTransport, audioId: string) => {
  const real = transport.dispatch.bind(transport);
  const spy = vi.spyOn(transport, "dispatch").mockImplementation(
    (cmd: unknown, opts?: Parameters<FakeTransport["dispatch"]>[1]) => {
      if ((cmd as Command).cmd === "import_audio") {
        return Promise.resolve<DispatchResult>({
          ok: true,
          value: { audio_id: audioId },
          changed: true,
        });
      }
      return real(cmd, opts);
    },
  );
  const calls = () =>
    spy.mock.calls
      .map(([c]) => c as Command)
      .filter((c) => DROP_CMDS.has(c.cmd));
  return { calls };
};

/** Fire the registered webview handler like a real OS drop. */
const drop = (paths: string[], position: { x: number; y: number }) => {
  for (const h of tauri.handlers) {
    h({ payload: { type: "drop", paths, position } });
  }
};

beforeEach(() => {
  (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
  document.elementFromPoint = hitTest;
});

afterEach(() => {
  cleanup();
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
  delete (document as Partial<Document>).elementFromPoint;
  Object.defineProperty(window, "devicePixelRatio", {
    value: 1,
    configurable: true,
  });
  boxes.clear();
  tauri.handlers.length = 0;
  tauri.unlisten.mockClear();
  vi.restoreAllMocks();
});

describe("tauri file drop", () => {
  it("tauri_drop_on_audio_lane_adds_clip_on_that_track", async () => {
    const transport = new FakeTransport();
    const instrument = await addTrack(transport, "instrument");
    const audio = await addTrack(transport, "audio");
    const audioId = transport.seedAudio({
      name: "loop.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 44100,
    });
    const utils = await renderPlaylist(transport);
    await waitFor(() => expect(tauri.handlers).toHaveLength(1));
    const { calls } = stubImport(transport, audioId);

    const instArea = laneClips(utils, instrument);
    const audioArea = laneClips(utils, audio);
    layOut(instArea, { left: LANE_HEAD_PX, top: 0, width: 960, height: 40 });
    layOut(audioArea, { left: LANE_HEAD_PX, top: 40, width: 960, height: 40 });

    // The webview reports PHYSICAL px — with devicePixelRatio 2 the
    // CSS point under the drop is half the payload's.
    Object.defineProperty(window, "devicePixelRatio", {
      value: 2,
      configurable: true,
    });
    const css = { x: LANE_HEAD_PX + 150, y: 45 }; // inside the audio lane's box
    drop(["/music/loop.wav"], { x: css.x * 2, y: css.y * 2 });

    await waitFor(() =>
      expect(calls().map((c) => c.cmd)).toEqual([
        "begin_tx",
        "import_audio",
        "add_audio_clip",
        "end_tx",
      ]),
    );
    const [begin, imp, clip] = calls();
    expect(begin.args).toEqual({ label: "Drop audio" });
    expect(imp.args).toEqual({ path: "/music/loop.wav" });
    // 150 px past the clip area's left edge × 40 ticks/px = 6000 →
    // snapped down to the bar grid (data-ticks-per-px is rendered).
    const tpp = Number(
      utils.getByTestId("playlist").getAttribute("data-ticks-per-px"),
    );
    const snapped = Math.floor((150 * tpp) / BAR) * BAR;
    expect(clip.args).toEqual({ track: audio, audio: audioId, start: snapped });
    expect(snapped).toBe(BAR);

    // The mirror — not local state — renders the clip on that lane.
    // Re-query inside waitFor: the refetched context recreates the
    // lane DOM, so the pre-drop handle is detached by now.
    await waitFor(() => {
      const el = utils
        .getByTestId(`playlist-lane-${audio}`)
        .querySelector("[data-testid^='playlist-clip-']");
      expect(el?.getAttribute("data-start")).toBe(String(BAR));
      expect(el?.getAttribute("data-kind")).toBe("audio");
    });
    // The instrument lane stays empty.
    expect(
      utils
        .getByTestId(`playlist-lane-${instrument}`)
        .querySelector("[data-testid^='playlist-clip-']"),
    ).toBeNull();
  });

  it("tauri_drop_on_instrument_lane_creates_audio_track", async () => {
    const transport = new FakeTransport();
    const instrument = await addTrack(transport, "instrument");
    const audioId = transport.seedAudio({
      name: "hit.mp3",
      sample_rate: 44100,
      channels: 1,
      frames: 22050,
    });
    const utils = await renderPlaylist(transport);
    await waitFor(() => expect(tauri.handlers).toHaveLength(1));
    const { calls } = stubImport(transport, audioId);

    const instArea = laneClips(utils, instrument);
    layOut(instArea, { left: LANE_HEAD_PX, top: 0, width: 960, height: 40 });

    // 250 px in → 10000 ticks → snapped down to two bars.
    drop(["/music/hit.mp3"], { x: LANE_HEAD_PX + 250, y: 5 });

    await waitFor(() =>
      expect(calls().map((c) => c.cmd)).toEqual([
        "begin_tx",
        "import_audio",
        "add_track",
        "add_audio_clip",
        "end_tx",
      ]),
    );
    expect(calls()[2].args).toEqual({ kind: "audio", name: "hit" });

    // The mirror renders the created audio lane; the clip must be on
    // ITS track id, not the instrument lane's.
    const newTrack = await waitFor(() => {
      const lanes = [
        ...utils.container.querySelectorAll<HTMLElement>(
          "[data-testid^='playlist-lane-']",
        ),
      ];
      const el = lanes.find(
        (l) =>
          l.getAttribute("data-testid") !== `playlist-lane-${instrument}`,
      );
      if (el === undefined) throw new Error("new audio lane not rendered");
      return (el.getAttribute("data-testid") as string).slice(
        "playlist-lane-".length,
      );
    });
    const clip = calls()[3].args as Record<string, unknown>;
    expect(clip).toEqual({ track: newTrack, audio: audioId, start: 2 * BAR });

    await waitFor(() => {
      const el = utils
        .getByTestId(`playlist-lane-${newTrack}`)
        .querySelector("[data-testid^='playlist-clip-']");
      expect(el?.getAttribute("data-start")).toBe(String(2 * BAR));
      expect(el?.getAttribute("data-kind")).toBe("audio");
    });
    // Nothing was placed on the instrument lane itself.
    expect(
      utils
        .getByTestId(`playlist-lane-${instrument}`)
        .querySelector("[data-testid^='playlist-clip-']"),
    ).toBeNull();
  });

  it("tauri_batch_drop_creates_one_named_audio_track_per_file", async () => {
    const transport = new FakeTransport();
    const instrument = await addTrack(transport, "instrument");
    const a1 = transport.seedAudio({
      name: "drums.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 44100,
    });
    const a2 = transport.seedAudio({
      name: "bass.mp3",
      sample_rate: 44100,
      channels: 2,
      frames: 44100,
    });
    const utils = await renderPlaylist(transport);
    await waitFor(() => expect(tauri.handlers).toHaveLength(1));

    const real = transport.dispatch.bind(transport);
    const spy = vi.spyOn(transport, "dispatch").mockImplementation(
      (cmd: unknown, opts?: Parameters<FakeTransport["dispatch"]>[1]) => {
        const c = cmd as Command;
        if (c.cmd === "import_audio") {
          return Promise.resolve<DispatchResult>({
            ok: true,
            value: { audio_id: c.args.path === "/stems/drums.wav" ? a1 : a2 },
            changed: true,
          });
        }
        return real(cmd, opts);
      },
    );
    const calls = () =>
      spy.mock.calls
        .map(([c]) => c as Command)
        .filter((c) => DROP_CMDS.has(c.cmd));

    const instArea = laneClips(utils, instrument);
    layOut(instArea, { left: LANE_HEAD_PX, top: 0, width: 960, height: 40 });

    drop(["/stems/drums.wav", "/stems/bass.mp3"], { x: LANE_HEAD_PX + 250, y: 5 });

    await waitFor(() =>
      expect(calls().map((c) => c.cmd)).toEqual([
        "begin_tx",
        "import_audio",
        "add_track",
        "add_audio_clip",
        "import_audio",
        "add_track",
        "add_audio_clip",
        "end_tx",
      ]),
    );
    expect(calls()[2].args).toEqual({ kind: "audio", name: "drums" });
    expect(calls()[5].args).toEqual({ kind: "audio", name: "bass" });

    // Both new audio lanes render with their own clips at 2 bars.
    await waitFor(() => {
      const lanes = [
        ...utils.container.querySelectorAll<HTMLElement>(
          "[data-testid^='playlist-lane-']",
        ),
      ].filter(
        (l) => l.getAttribute("data-testid") !== `playlist-lane-${instrument}`,
      );
      expect(lanes).toHaveLength(2);
      for (const lane of lanes) {
        const clip = lane.querySelector("[data-testid^='playlist-clip-']");
        expect(clip?.getAttribute("data-start")).toBe(String(2 * BAR));
        expect(clip?.getAttribute("data-kind")).toBe("audio");
      }
    });
  });

  it("tauri_drop_listener_unlistens_on_cleanup", async () => {
    const transport = new FakeTransport();
    await addTrack(transport, "instrument");
    const utils = await renderPlaylist(transport);
    await waitFor(() => expect(tauri.handlers).toHaveLength(1));
    // Registration resolves in a .then chain — flush the microtasks so
    // `unlisten` is assigned before the unmount runs onCleanup.
    await new Promise((r) => setTimeout(r, 0));
    expect(tauri.unlisten).not.toHaveBeenCalled();

    utils.unmount();
    expect(tauri.unlisten).toHaveBeenCalledTimes(1);
  });

  it("registers no drop listener outside Tauri", async () => {
    delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
    const transport = new FakeTransport();
    await addTrack(transport, "instrument");
    await renderPlaylist(transport);
    await new Promise((r) => setTimeout(r, 0));
    expect(tauri.handlers).toHaveLength(0);
  });
});
