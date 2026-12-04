import { expect, test, type Locator, type Page } from "@playwright/test";
import { TICKS_PER_BAR } from "../src/position";

// The M5 playlist story against the live engine, driven entirely with
// real mouse/keyboard on the fresh project's Playlist home view:
// place a pattern clip on each of two tracks (the second track is
// added through the Browser's Instruments list — the UI's way to get
// a second pattern), drag clip A one bar right, stretch clip B to two
// bars and Alt+click-split it at bar 6, mute the first track — then
// prove it by reading `get_context` and `list_history` from the core
// over a second ws connection (the UI mirror is not proof alone;
// one undo-history entry per command is a product rule).
//
// Card C-116; C-108 extends this spec with the WAV clip + sections.
//
// The headless ws URL must match playwright.config.ts's VITE_RDAW_WS —
// the app's own transport resolves the same value.
const WS_URL = process.env.RDAW_E2E_WS_URL ?? "ws://127.0.0.1:8766";

/** Screenshot drop for this milestone: ui/test-results/screens/M5/. */
const M5_SCREEN_DIR = "test-results/screens/M5";

async function shotM5(page: Page, name: string): Promise<void> {
  await page.screenshot({ path: `${M5_SCREEN_DIR}/${name}.png` });
}

interface EngineFrame {
  id?: number;
  ok?: boolean;
  value?: unknown;
  error?: { message?: string };
}

/**
 * One request → one reply over a fresh WebSocket opened inside the page,
 * using the same frame shape WsTransport sends ({id, cmd|query, args}).
 * Lets the story ask the engine for truth without touching prod code.
 */
function engine(
  page: Page,
  req: { cmd?: string; query?: string; args: Record<string, unknown> },
): Promise<unknown> {
  return page.evaluate(
    ({ url, req }) =>
      new Promise<unknown>((resolve, reject) => {
        const ws = new WebSocket(url);
        const timer = setTimeout(() => {
          ws.close();
          reject(new Error("engine reply timeout"));
        }, 10_000);
        ws.onopen = () => ws.send(JSON.stringify({ id: 1, ...req }));
        ws.onerror = () => {
          clearTimeout(timer);
          reject(new Error(`websocket to ${url} failed`));
        };
        ws.onmessage = (ev) => {
          let msg: EngineFrame;
          try {
            msg = JSON.parse(String(ev.data)) as EngineFrame;
          } catch {
            return; // untrusted frame: ignore
          }
          if (msg.id !== 1) return; // pushes and other replies: not ours
          clearTimeout(timer);
          ws.close();
          if (msg.ok === true) resolve(msg.value);
          else reject(new Error(msg.error?.message ?? "engine error"));
        };
      }),
    { url: WS_URL, req },
  );
}

// The get_context shapes this story asserts on (untrusted reply —
// checked field by field).
interface CtxClip {
  type: string;
  id: string;
  slot: string;
  start: number;
  len: number;
  offset: number;
  muted: boolean;
}
interface CtxTrack {
  id: string;
  name: string;
  mute: boolean;
  clips: CtxClip[];
}
interface Ctx {
  project: {
    tracks: CtxTrack[];
    slots: Record<
      string,
      { track?: string; variants?: string[]; active?: number }
    >;
    patterns: Record<string, { name?: string; length_ticks?: number }>;
  };
}

test("arrangement: place, move, split, mute (live engine)", async ({
  page,
}) => {
  await page.goto("/");

  // All specs share the run's one headless server: close any tx a
  // crashed turn left open, reset to the default project, and reload
  // so the mirror re-reads it.
  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} });
  await page.goto("/");

  // A fresh project opens on the Playlist home view — no F6 needed.
  const playlist = page.getByTestId("playlist");
  await expect(playlist).toBeVisible();
  // Timeline scale comes off the playlist root (TICKS_PER_PX in
  // Playlist.tsx) — x inside a lane's clip area = ticks / ticksPerPx.
  const ticksPerPx = Number(await playlist.getAttribute("data-ticks-per-px"));
  expect(ticksPerPx).toBeGreaterThan(0);
  const px = (ticks: number) => ticks / ticksPerPx;

  const lanes = page.locator("[data-testid^='playlist-lane-']");
  await expect(lanes).toHaveCount(1);
  const trackIdOf = async (lane: Locator) =>
    (await lane.getAttribute("data-testid"))!.slice(
      "playlist-lane-".length,
    );
  // Clip bodies only — the edge/link spans share the testid prefix but
  // carry no data-start.
  const clipsIn = (lane: Locator) =>
    lane.locator(
      ".pl-lane-clips [data-testid^='playlist-clip-'][data-start]",
    );

  // Product rule, checked live: every gesture commits exactly ONE
  // command → one undo-history entry. `list_history` is the doc
  // history (newest first), counting the app's commands as they land.
  const histCount = async (): Promise<number> => {
    const r = (await engine(page, {
      cmd: "list_history",
      args: { limit: 200 },
    })) as { entries: unknown[] };
    return r.entries.length;
  };
  let history = await histCount();

  // Setup gesture: the default project already plants a clip at bar 1
  // — exactly where clip A goes — so remove it with a real gesture
  // (click selects, Delete dispatches delete_clips).
  const drumsLane = lanes.first();
  const drumsId = await trackIdOf(drumsLane);
  const drumsArea = drumsLane.locator(".pl-lane-clips");
  const drumsClips = clipsIn(drumsLane);
  await expect(drumsClips).toHaveCount(1);
  await drumsClips.first().click();
  await page.keyboard.press("Delete");
  await expect(drumsClips).toHaveCount(0);
  history += 1; // delete_clips
  expect(await histCount()).toBe(history);

  // (1) Double-click the now-empty first lane at bar 1 → clip A on the
  // Drums track's existing pattern (no create_pattern — the track has
  // one). Mid-bar-1 snaps the start down to the bar line: tick 0.
  const areaBox = (await drumsArea.boundingBox())!;
  await page.mouse.dblclick(
    areaBox.x + px(TICKS_PER_BAR / 2),
    areaBox.y + 24,
  );
  await expect(drumsClips).toHaveCount(1);
  const clipA = drumsClips.first();
  await expect(clipA).toHaveAttribute("data-start", "0");
  await expect(clipA).toHaveAttribute("data-len", String(TICKS_PER_BAR));
  const clipAId = (await clipA.getAttribute("data-testid"))!.slice(
    "playlist-clip-".length,
  );
  history += 1; // add_pattern_clip
  expect(await histCount()).toBe(history);

  // (2) The second pattern comes the UI way: the Browser's Instruments
  // list adds a track that is ready to play (add_track + create_pattern
  // + add_pattern_clip at bar 1, one undo step). That bar-1 clip is
  // removed with a real gesture; a lane double-click then places the
  // track's pattern as clip B at bar 5.
  await expect(
    page.getByTestId("browser-instrument-synth_basic"),
  ).toBeVisible();
  await page.getByTestId("browser-instrument-synth_basic").click();
  await expect(lanes).toHaveCount(2);
  history += 3; // add_track + create_pattern + add_pattern_clip
  expect(await histCount()).toBe(history);
  const lane2 = lanes.nth(1);
  const synthId = await trackIdOf(lane2);
  const lane2Area = lane2.locator(".pl-lane-clips");
  const lane2Clips = clipsIn(lane2);
  await expect(lane2Clips).toHaveCount(1);
  await expect(lane2Clips.first()).toHaveAttribute("data-start", "0");
  await lane2Clips.first().click();
  await page.keyboard.press("Delete");
  await expect(lane2Clips).toHaveCount(0);
  history += 1; // delete_clips
  expect(await histCount()).toBe(history);
  const area2Box = (await lane2Area.boundingBox())!;
  await page.mouse.dblclick(
    area2Box.x + px(4 * TICKS_PER_BAR + TICKS_PER_BAR / 2),
    area2Box.y + 24,
  );
  const clipB = lane2Clips.first();
  await expect(clipB).toHaveAttribute(
    "data-start",
    String(4 * TICKS_PER_BAR),
  );
  await expect(clipB).toHaveAttribute("data-len", String(TICKS_PER_BAR));
  const clipBId = (await clipB.getAttribute("data-testid"))!.slice(
    "playlist-clip-".length,
  );
  history += 1; // add_pattern_clip on the track's existing pattern
  expect(await histCount()).toBe(history);

  // Clip B is one bar; the split lands on its middle at bar 6, so it
  // must reach bar 7 — drag its right edge out one bar first (the
  // pattern loops past the end). One trim_clip on release.
  const edgeR = page.getByTestId(`playlist-clip-${clipBId}-edge-r`);
  const eb = (await edgeR.boundingBox())!;
  await page.mouse.move(eb.x + eb.width / 2, eb.y + eb.height / 2);
  await page.mouse.down();
  await page.mouse.move(
    eb.x + eb.width / 2 + px(TICKS_PER_BAR),
    eb.y + eb.height / 2,
    { steps: 8 },
  );
  await page.mouse.up();
  await expect(clipB).toHaveAttribute(
    "data-len",
    String(2 * TICKS_PER_BAR),
  );
  history += 1; // trim_clip
  expect(await histCount()).toBe(history);

  // (3) Drag clip A's body one bar right → one move_clips on release.
  const ab = (await clipA.boundingBox())!;
  const ax = ab.x + ab.width / 2;
  const ay = ab.y + ab.height / 2;
  await page.mouse.move(ax, ay);
  await page.mouse.down();
  await page.mouse.move(ax + px(TICKS_PER_BAR), ay, { steps: 8 });
  await page.mouse.up();
  await expect(clipA).toHaveAttribute(
    "data-start",
    String(TICKS_PER_BAR),
  );
  history += 1; // move_clips
  expect(await histCount()).toBe(history);

  // (4) Alt+click clip B in its middle — bar 6 — → one split_clip.
  await clipB.click({
    modifiers: ["Alt"],
    position: { x: px(TICKS_PER_BAR), y: 20 },
  });
  await expect(lane2Clips).toHaveCount(2);
  history += 1; // split_clip
  expect(await histCount()).toBe(history);

  // (5) Mute the Drums track via its header's M button → set_track_mute.
  const mute = page.getByTestId(`track-mute-${drumsId}`);
  await mute.click();
  await expect(mute).toHaveAttribute("aria-pressed", "true");
  history += 1; // set_track_mute
  expect(await histCount()).toBe(history);

  // Engine truth over a second ws connection: `full` keeps clips/slots
  // from being size-capped out of the reply.
  const ctx = (await engine(page, {
    query: "get_context",
    args: { full: true },
  })) as Ctx;
  const tracks = ctx.project.tracks;
  console.log(
    "get_context tracks:",
    JSON.stringify(
      tracks.map((t) => ({
        id: t.id,
        name: t.name,
        mute: t.mute,
        clips: t.clips,
      })),
    ),
  );
  expect(tracks).toHaveLength(2);
  const drums = tracks.find((t) => t.id === drumsId);
  const synth = tracks.find((t) => t.id === synthId);
  expect(drums, "Drums track in get_context").toBeTruthy();
  expect(synth, "Synth track in get_context").toBeTruthy();

  // The track whose M button was clicked reports muted=true.
  expect(drums!.mute).toBe(true);
  expect(synth!.mute).toBe(false);

  // Clip A: placed at bar 1, dragged one bar right → start is one bar
  // in ticks.
  expect(drums!.clips).toHaveLength(1);
  const a = drums!.clips[0];
  expect(a.id).toBe(clipAId);
  expect(a.type).toBe("pattern_clip");
  expect(a.start).toBe(TICKS_PER_BAR);
  expect(a.len).toBe(TICKS_PER_BAR);
  expect(a.muted).toBe(false);

  // Clip B split at bar 6 into two linked halves that tile the
  // original: head keeps the id and start, tail starts where head ends.
  const parts = [...synth!.clips].sort((p, q) => p.start - q.start);
  expect(parts).toHaveLength(2);
  expect(parts[0].id).toBe(clipBId);
  expect(parts[0].start).toBe(4 * TICKS_PER_BAR);
  expect(parts[0].len).toBe(TICKS_PER_BAR);
  expect(parts[1].start).toBe(5 * TICKS_PER_BAR);
  expect(parts[1].len).toBe(TICKS_PER_BAR);
  expect(parts[0].start + parts[0].len).toBe(parts[1].start);
  expect(parts[1].slot).toBe(parts[0].slot);

  // Two patterns on the board: each clip's slot resolves to a
  // different pattern id.
  const patternOf = (c: CtxClip) => {
    const slot = ctx.project.slots[c.slot];
    return slot.variants?.[slot.active ?? 0];
  };
  expect(Object.keys(ctx.project.patterns)).toHaveLength(2);
  const patternA = patternOf(a);
  const patternB = patternOf(parts[0]);
  expect(patternA).toBeTruthy();
  expect(patternB).toBeTruthy();
  expect(patternA).not.toBe(patternB);

  // The tail's pattern offset keeps every note at its absolute
  // position: one pattern-pass deep into the loop, wrapped by the
  // pattern length (3840 % the 1-bar pattern → 0).
  const plenB = ctx.project.patterns[patternB!].length_ticks!;
  expect(parts[1].offset).toBe(TICKS_PER_BAR % plenB);

  // Exactly the expected clip count across the arrangement.
  expect(tracks.flatMap((t) => t.clips)).toHaveLength(3);

  // Leave the shared engine as found — fresh default project — so
  // later specs see their clean slate.
  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} });
});

// The M5 duplicate/make-unique/track-op story against the live
// engine (C-123): Ctrl+D copies the selected clip right after itself
// still linked to the same slot, the toolbar's Make unique forks the
// copy onto its own pattern stack, and a track-header rename commits
// — each gesture exactly ONE command, one undo-history entry, proven
// by `list_history` and `get_context` read back over a second ws
// connection (the UI mirror is not proof alone).
test("playlist: duplicate, make unique, track op (live engine)", async ({
  page,
}) => {
  await page.goto("/");

  // All specs share the run's one headless server: close any tx a
  // crashed turn left open, reset to the default project, and reload
  // so the mirror re-reads it.
  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} });
  await page.goto("/");

  const playlist = page.getByTestId("playlist");
  await expect(playlist).toBeVisible();
  const lanes = page.locator("[data-testid^='playlist-lane-']");
  await expect(lanes).toHaveCount(1);
  const drumsLane = lanes.first();
  const drumsId = (await drumsLane.getAttribute("data-testid"))!.slice(
    "playlist-lane-".length,
  );
  // Clip bodies only — the edge/link spans share the testid prefix but
  // carry no data-start.
  const drumsClips = drumsLane.locator(
    ".pl-lane-clips [data-testid^='playlist-clip-'][data-start]",
  );

  // Product rule, checked live: every gesture commits exactly ONE
  // command → one undo-history entry.
  const histCount = async (): Promise<number> => {
    const r = (await engine(page, {
      cmd: "list_history",
      args: { limit: 200 },
    })) as { entries: unknown[] };
    return r.entries.length;
  };
  let history = await histCount();

  const getCtx = () =>
    engine(page, {
      query: "get_context",
      args: { full: true },
    }) as Promise<Ctx>;

  // Click selects the default clip; Ctrl+D copies it right after
  // itself (the default delta), still linked to the same slot.
  const origClip = drumsClips.first();
  await expect(origClip).toHaveAttribute("data-start", "0");
  await expect(origClip).toHaveAttribute("data-len", String(TICKS_PER_BAR));
  const origSlot = await origClip.getAttribute("data-slot");
  expect(origSlot, "pattern clip carries its slot id").toBeTruthy();
  await origClip.click();
  await page.keyboard.press("Control+d");
  await expect(drumsClips).toHaveCount(2);
  history += 1; // duplicate_clips
  expect(await histCount()).toBe(history);

  // The copy starts where the original ends and keeps its slot.
  const copyClip = drumsLane.locator(
    `.pl-lane-clips [data-testid^='playlist-clip-'][data-start="${TICKS_PER_BAR}"]`,
  );
  await expect(copyClip).toHaveCount(1);
  await expect(copyClip).toHaveAttribute("data-len", String(TICKS_PER_BAR));
  await expect(copyClip).toHaveAttribute("data-slot", origSlot!);
  const copyId = (await copyClip.getAttribute("data-testid"))!.slice(
    "playlist-clip-".length,
  );

  // Engine truth: two clips on the track — the second a bar later,
  // both on the same slot.
  let ctx = await getCtx();
  let drums = ctx.project.tracks.find((t) => t.id === drumsId);
  expect(drums, "Drums track in get_context").toBeTruthy();
  let byStart = [...drums!.clips].sort((a, b) => a.start - b.start);
  expect(byStart).toHaveLength(2);
  expect(byStart[0].start).toBe(0);
  expect(byStart[1].start).toBe(TICKS_PER_BAR);
  expect(byStart[0].slot).toBe(byStart[1].slot);
  expect(byStart[0].slot).toBe(origSlot);

  // Make unique forks the copy onto its own pattern stack: click the
  // copy so it is the one selected clip, then the toolbar's Make
  // unique — the link badge on it is the visible hint this does.
  await copyClip.click();
  const makeUnique = page.getByTestId("clip-make-unique");
  await expect(makeUnique).toBeEnabled();
  await makeUnique.click();

  const forkedEl = page.getByTestId(`playlist-clip-${copyId}`);
  // Wait for the mirror to show the fork, then read the new slot id.
  await expect(forkedEl).not.toHaveAttribute("data-slot", origSlot!);
  history += 1; // make_slot_unique
  expect(await histCount()).toBe(history);
  const forkedSlot = await forkedEl.getAttribute("data-slot");
  expect(forkedSlot).toBeTruthy();
  expect(forkedSlot).not.toBe(origSlot);
  // The original keeps its slot — Make unique only forks the copy.
  await expect(origClip).toHaveAttribute("data-slot", origSlot!);

  // Engine truth: the forked clip's slot resolves to a DIFFERENT
  // pattern; the original's slot and pattern are untouched.
  ctx = await getCtx();
  drums = ctx.project.tracks.find((t) => t.id === drumsId);
  byStart = [...drums!.clips].sort((a, b) => a.start - b.start);
  expect(byStart).toHaveLength(2);
  const orig = byStart[0];
  const forked = byStart.find((c) => c.id === copyId)!;
  expect(forked.slot).toBe(forkedSlot);
  expect(orig.slot).toBe(origSlot);
  const patternOf = (slotId: string) => {
    const s = ctx.project.slots[slotId];
    return s.variants?.[s.active ?? 0];
  };
  expect(patternOf(forked.slot)).toBeTruthy();
  expect(patternOf(forked.slot)).not.toBe(patternOf(orig.slot));
  await shotM5(page, "duplicate-make-unique");

  // One track gesture through visible controls: right-click the track
  // header, choose Rename, type, Enter → ONE rename_track. (Header
  // double-click is now the pattern-editor shortcut.)
  await page
    .getByTestId(`track-header-${drumsId}`)
    .click({ button: "right", position: { x: 60, y: 12 } });
  await page
    .getByTestId("context-menu")
    .getByRole("menuitem", { name: "Rename" })
    .click();
  const nameInput = page.getByTestId(`track-name-${drumsId}`);
  await expect(nameInput).toBeFocused();
  await page.keyboard.type("Beats");
  await page.keyboard.press("Enter");
  await expect(page.getByTestId(`track-name-${drumsId}`)).toHaveText("Beats");
  history += 1; // rename_track
  expect(await histCount()).toBe(history);

  ctx = await getCtx();
  expect(ctx.project.tracks.find((t) => t.id === drumsId)?.name).toBe("Beats");
  await shotM5(page, "track-renamed");

  // Leave the shared engine as found — fresh default project — so
  // later specs see their clean slate.
  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} });
});

test("pattern length can be set in Piano Roll and via Playlist lower-right corner while upper-right loops", async ({
  page,
}) => {
  await page.goto("/");
  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} });
  await page.goto("/");

  const playlist = page.getByTestId("playlist");
  await expect(playlist).toBeVisible();
  const ticksPerPx = Number(await playlist.getAttribute("data-ticks-per-px"));
  expect(ticksPerPx).toBeGreaterThan(0);
  const px = (ticks: number) => ticks / ticksPerPx;

  const clip = playlist
    .locator(".pl-lane-clips [data-testid^='playlist-clip-'][data-start]")
    .first();
  await expect(clip).toHaveAttribute("data-len", String(TICKS_PER_BAR));
  const clipId = (await clip.getAttribute("data-testid"))!.slice(
    "playlist-clip-".length,
  );

  // 1. Open Piano Roll and change pattern length from 16 steps (1 bar) to 32 steps (2 bars).
  await page.getByTestId("view-tab-piano").click();
  const lenInput = page.getByTestId("piano-pattern-length-input");
  await expect(lenInput).toHaveValue("16");
  await expect(page.getByTestId("piano-pattern-bars")).toHaveText("1 bar");
  await lenInput.fill("32");
  await lenInput.press("Enter");
  await expect(page.getByTestId("piano-pattern-bars")).toHaveText("2 bars");
  await expect(
    page.getByTestId("piano-ruler-bars").locator('li[data-bar="2"]'),
  ).toBeAttached();

  // Back in Playlist: the clip grew to 2 bars with no loop marks.
  await page.getByTestId("view-tab-playlist").click();
  await expect(clip).toHaveAttribute("data-len", String(2 * TICKS_PER_BAR));
  await expect(clip.locator(".pl-loop-mark")).toHaveCount(0);

  // 2. Drag the clip's lower-right corner out 1 bar → expands the pattern to 3 bars (no loop mark).
  const patEdge = page.getByTestId(`playlist-clip-${clipId}-edge-r-pattern`);
  const pb = (await patEdge.boundingBox())!;
  await page.mouse.move(pb.x + pb.width / 2, pb.y + pb.height / 2);
  await page.mouse.down();
  await page.mouse.move(
    pb.x + pb.width / 2 + px(TICKS_PER_BAR),
    pb.y + pb.height / 2,
    { steps: 8 },
  );
  await page.mouse.up();
  await expect(clip).toHaveAttribute("data-len", String(3 * TICKS_PER_BAR));
  await expect(clip.locator(".pl-loop-mark")).toHaveCount(0);

  // Confirm Piano Roll sees 48 steps / 3 bars.
  await page.getByTestId("view-tab-piano").click();
  await expect(lenInput).toHaveValue("48");
  await expect(page.getByTestId("piano-pattern-bars")).toHaveText("3 bars");

  // 3. Back in Playlist: drag the upper-right corner out 1 bar → loops the clip to 4 bars (1 loop mark), pattern stays 48 steps.
  await page.getByTestId("view-tab-playlist").click();
  const loopEdge = page.getByTestId(`playlist-clip-${clipId}-edge-r`);
  const lb = (await loopEdge.boundingBox())!;
  await page.mouse.move(lb.x + lb.width / 2, lb.y + lb.height / 2);
  await page.mouse.down();
  await page.mouse.move(
    lb.x + lb.width / 2 + px(TICKS_PER_BAR),
    lb.y + lb.height / 2,
    { steps: 8 },
  );
  await page.mouse.up();
  await expect(clip).toHaveAttribute("data-len", String(4 * TICKS_PER_BAR));
  await expect(clip.locator(".pl-loop-mark")).toHaveCount(1);

  await page.getByTestId("view-tab-piano").click();
  await expect(lenInput).toHaveValue("48");

  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} });
});
