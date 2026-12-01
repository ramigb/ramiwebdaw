import { expect, test } from "@playwright/test";
import {
  cleanup,
  engine,
  expectNoRawError,
  freshDefaultProject,
  pianoGeo,
  SCREEN_DIR,
  shot,
  trackPatternId,
} from "./firstTime.helpers";

// First-time story (docs/ideas/player-plan.md): an agent performed the
// notes of the open pattern. The user sees a violet "Performed" switch in
// the piano toolbar, clicks it to hear the notes flat, and clicks again to
// get the performance back. The engine's own pattern confirms each step.

test.afterEach(async ({ page }) => cleanup(page));

test("performed notes can be heard flat and back", async ({ page }) => {
  await freshDefaultProject(page);
  const ctx = (await engine(page, { query: "get_context", args: {} })) as {
    project: { tracks: { id: string }[] };
  };
  const pid = await trackPatternId(page, ctx.project.tracks[0].id);
  const added = (await engine(page, {
    cmd: "add_notes",
    args: { pattern: pid, notes: [{ key: 36, start: 0, len: 240 }] },
  })) as { note_ids: string[] };
  const noteId = added.note_ids[0];

  // No performance yet: no switch, nothing to confuse a new user.
  await page.keyboard.press("F7");
  await expect(page.getByTestId("piano-canvas")).toBeVisible();
  await expect(page.getByTestId("piano-performance")).toHaveCount(0);

  // The agent plays the first note a little late (what set_performance does).
  await engine(page, {
    cmd: "set_performance",
    args: { pattern: pid, notes: [{ id: noteId, gestures: { shift_ms: 12 } }] },
  });
  const sw = page.getByTestId("piano-performance");
  await expect(sw).toBeVisible();
  await expect(sw).toHaveAttribute("aria-pressed", "true");
  await expect(sw).toHaveText("Performed");
  await shot(page, "performance-switch");
  await expect(page.locator(`[data-testid="piano-notes"] li[data-id="${noteId}"]`)).toHaveAttribute(
    "data-performed",
    "",
  );

  const perfOn = async () =>
    (
      (await engine(page, { query: "get_pattern", args: { pattern: pid } })) as {
        pattern: { performance: { on: boolean } };
      }
    ).pattern.performance.on;

  await sw.click();
  await expect(sw).toHaveText("Flat");
  await expect(sw).toHaveAttribute("aria-pressed", "false");
  expect(await perfOn()).toBe(false);

  await sw.click();
  await expect(sw).toHaveText("Performed");
  expect(await perfOn()).toBe(true);
  await expectNoRawError(page);
});

test("a performed note's bend can be edited by hand and undone", async ({ page }) => {
  await freshDefaultProject(page);
  const ctx = (await engine(page, { query: "get_context", args: {} })) as {
    project: { tracks: { id: string }[] };
  };
  const pid = await trackPatternId(page, ctx.project.tracks[0].id);
  const added = (await engine(page, {
    cmd: "add_notes",
    args: { pattern: pid, notes: [{ key: 60, start: 0, len: 960 }] },
  })) as { note_ids: string[] };
  const noteId = added.note_ids[0];
  await engine(page, {
    cmd: "set_performance",
    args: {
      pattern: pid,
      notes: [
        {
          id: noteId,
          gestures: {
            bend: [
              [0, -100],
              [180, 0],
            ],
            expr: [
              [0, 0.7],
              [180, 1],
            ],
          },
        },
      ],
    },
  });

  await page.keyboard.press("F7");
  const grid = page.getByTestId("piano-canvas");
  await expect(grid).toBeVisible();
  const geo = await pianoGeo(page);
  const gridBox = await grid.boundingBox();
  expect(gridBox).not.toBeNull();
  await page.mouse.click(
    gridBox!.x + geo.canvasX(60),
    gridBox!.y + geo.canvasY(60),
  );

  // The Velocity lane switches to Performance; the grid keeps its height.
  const gridH = (await grid.boundingBox())!.height;
  await page.getByTestId("piano-lane-switch").click();
  await expect(page.getByTestId("piano-lane-switch")).toHaveText("Performance");
  expect((await grid.boundingBox())!.height).toBeGreaterThan(gridH * 0.5);
  const lane = page.getByTestId("piano-performance-canvas");
  await expect(lane).toBeVisible();
  await expect(lane).toHaveAttribute("data-note-id", noteId);
  await expect(
    page.getByTestId("piano-perf-points").locator('li[data-curve="bend"]'),
  ).toHaveCount(2);
  await expect(
    page.getByTestId("piano-perf-points").locator('li[data-curve="expr"]'),
  ).toHaveCount(2);

  const violetPixels = await grid.evaluate(
    (el, args) => {
      const canvas = el as HTMLCanvasElement;
      const g = canvas.getContext("2d");
      if (g === null) return 0;
      const width = args.x1 - args.x0;
      const data = g.getImageData(args.x0, args.y0, width, args.y1 - args.y0).data;
      let count = 0;
      for (let i = 0; i < data.length; i += 4) {
        const y = args.y0 + Math.floor(i / 4 / width);
        if (y >= args.skipY0 && y < args.skipY1) continue;
        const r = data[i];
        const gr = data[i + 1];
        const b = data[i + 2];
        const a = data[i + 3];
        if (a > 180 && r > 150 && gr < 180 && b > 210 && b > r) count++;
      }
      return count;
    },
    {
      x0: 0,
      x1: Math.ceil(geo.canvasX(960)),
      y0: Math.max(0, Math.floor((127 - 60 - 2) * geo.rowH)),
      y1: Math.min(128 * geo.rowH, Math.ceil((127 - 60 + 3) * geo.rowH)),
      skipY0: Math.floor((127 - 60) * geo.rowH + geo.rowH - 4),
      skipY1: Math.ceil((127 - 60) * geo.rowH + geo.rowH),
    },
  );
  expect(violetPixels).toBeGreaterThan(4);
  await lane.screenshot({ path: `${SCREEN_DIR}/performance-lane.png` });
  await shot(page, "performance-lane-in-piano");

  const bendAt = async () =>
    (
      (await engine(page, { query: "get_pattern", args: { pattern: pid } })) as {
        pattern: {
          performance: { notes: Record<string, { bend?: [number, number][] }> };
        };
      }
    ).pattern.performance.notes[noteId]?.bend ?? [];
  expect(await bendAt()).toEqual([
    [0, -100],
    [180, 0],
  ]);

  const point = page
    .getByTestId("piano-perf-points")
    .locator('li[data-curve="bend"][data-index="1"]');
  const px = Number(await point.getAttribute("data-x"));
  const py = Number(await point.getAttribute("data-y"));
  const laneBox = await lane.boundingBox();
  expect(laneBox).not.toBeNull();
  const sx = laneBox!.x + px;
  const sy = laneBox!.y + py;
  await page.mouse.move(sx, sy);
  await page.mouse.down();
  await page.mouse.move(sx + 12, sy + 14, { steps: 4 });
  await page.mouse.up();

  await expect.poll(bendAt).not.toEqual([
    [0, -100],
    [180, 0],
  ]);
  const edited = await bendAt();
  expect(edited).toHaveLength(2);
  expect(edited[1][0]).toBeGreaterThan(180);
  expect(edited[1][1]).toBeLessThan(0);
  expect(edited[1][0]).toBeLessThanOrEqual(12000);
  expect(edited[1][1]).toBeGreaterThanOrEqual(-2400);

  await page.keyboard.press("Control+z");
  await expect.poll(bendAt).toEqual([
    [0, -100],
    [180, 0],
  ]);
  await expectNoRawError(page);
});
