import { expect, test } from "@playwright/test";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { cleanup, engine, freshDefaultProject } from "./firstTime.helpers";

// Rami's layout notes: hide the browser, track heads stay put while the
// playlist scrolls, zoom both ways in Playlist and Piano, and selecting
// an audio clip never pushes the tracks down.

test.afterEach(async ({ page }) => cleanup(page));

function writeWav(file: string, frames: number): void {
  const data = frames * 2;
  const bytes = new Uint8Array(44 + data);
  const v = new DataView(bytes.buffer);
  const ascii = (off: number, s: string) => {
    for (let i = 0; i < s.length; i++) bytes[off + i] = s.charCodeAt(i);
  };
  ascii(0, "RIFF");
  v.setUint32(4, 36 + data, true);
  ascii(8, "WAVEfmt ");
  v.setUint32(16, 16, true);
  v.setUint16(20, 1, true);
  v.setUint16(22, 1, true);
  v.setUint32(24, 48_000, true);
  v.setUint32(28, 96_000, true);
  v.setUint16(32, 2, true);
  v.setUint16(34, 16, true);
  ascii(36, "data");
  v.setUint32(40, data, true);
  for (let i = 0; i < frames; i++) v.setInt16(44 + i * 2, i % 100 < 50 ? 8000 : -8000, true);
  fs.writeFileSync(file, bytes);
}

test("first-time user: hide the browser, zoom, sticky heads, clip bar", async ({ page }) => {
  await freshDefaultProject(page);
  await page.getByTestId("view-tab-playlist").click();
  await expect(page.getByTestId("playlist")).toBeVisible();

  // Browser toggle: the visible button hides it, Ctrl+B brings it back.
  const browser = page.getByTestId("browser-panel");
  await expect(browser).toBeVisible();
  const mainW = (await page.getByTestId("main-view").boundingBox())!.width;
  await page.getByTestId("browser-toggle").click();
  await expect(browser).toBeHidden();
  expect((await page.getByTestId("main-view").boundingBox())!.width).toBeGreaterThan(mainW + 200);
  await page.keyboard.press("Control+b");
  await expect(browser).toBeVisible();

  // Horizontal zoom: bars get wider, the buttons say so.
  const pl = page.getByTestId("playlist");
  const tpp = async () => Number(await pl.getAttribute("data-ticks-per-px"));
  const before = await tpp();
  await page.getByTestId("playlist-zoom-in").click();
  expect(await tpp()).toBeLessThan(before);
  await page.getByTestId("playlist-zoom-out").click();
  expect(await tpp()).toBeCloseTo(before, 5);

  // Vertical zoom: lanes get taller.
  const ctx = (await engine(page, { query: "get_context", args: {} })) as {
    project: { tracks: { id: string }[] };
  };
  const id = ctx.project.tracks[0].id;
  const head = page.getByTestId(`track-header-${id}`);
  const h0 = (await head.boundingBox())!.height;
  await page.getByTestId("playlist-rows-taller").click();
  await page.getByTestId("playlist-rows-taller").click();
  expect((await head.boundingBox())!.height).toBeGreaterThan(h0);

  // Sticky heads: zoom way in, scroll right, the head stays at the left.
  for (let i = 0; i < 4; i++) await page.getByTestId("playlist-zoom-in").click();
  const x0 = (await head.boundingBox())!.x;
  await page.locator(".pl-scroll").evaluate((el) => (el.scrollLeft = 600));
  await expect.poll(async () => (await head.boundingBox())!.x).toBeCloseTo(x0, 0);
  await page.screenshot({ path: "test-results/screens/layout/zoomed-sticky.png" });

  // Clip bar: selecting an audio clip does not move the timeline.
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "rdaw-layout-e2e-"));
  const wav = path.join(tmp, "loop.wav");
  writeWav(wav, 48_000);
  await page.getByTestId("browser-import-audio").click();
  await page.getByTestId("browser-import-input").fill(wav);
  await page.getByTestId("browser-import-submit").click();
  const clip = page.locator('[data-testid^="playlist-clip-"]').filter({ hasText: "loop" }).first();
  await page.locator(".pl-scroll").evaluate((el) => (el.scrollLeft = 0));
  await expect(clip).toBeVisible();
  await expect(page.getByTestId("clip-bar-hint")).toBeVisible();
  const scrollTop = (await page.locator(".pl-scroll").boundingBox())!.y;
  await clip.click();
  await expect(page.getByTestId("clip-normalize")).toBeVisible();
  expect((await page.locator(".pl-scroll").boundingBox())!.y).toBe(scrollTop);
  await page.screenshot({ path: "test-results/screens/layout/clip-bar.png" });

  // Piano roll zoom.
  await page.keyboard.press("F7");
  const canvas = page.getByTestId("piano-canvas");
  await expect(canvas).toBeVisible();
  const step0 = Number(await canvas.getAttribute("data-px-per-step"));
  const row0 = Number(await canvas.getAttribute("data-row-h"));
  await page.getByTestId("piano-zoom-in").click();
  await page.getByTestId("piano-rows-taller").click();
  expect(Number(await canvas.getAttribute("data-px-per-step"))).toBeGreaterThan(step0);
  expect(Number(await canvas.getAttribute("data-row-h"))).toBeGreaterThan(row0);
  await page.getByTestId("piano-zoom-out").click();
  await page.getByTestId("piano-rows-shorter").click();

  // Max zoom on the longest pattern still draws: the canvas stays under
  // the browser's size limit instead of going blank.
  const full = (await engine(page, { query: "get_context", args: { full: true } })) as {
    project: { slots: Record<string, { track: string; variants: string[]; active: number }> };
  };
  const slot = Object.values(full.project.slots).find((s) => s.track === id)!;
  await engine(page, {
    cmd: "set_pattern_length",
    args: { pattern: slot.variants[slot.active], length_ticks: 3840 * 64 },
  });
  const zoomIn = page.getByTestId("piano-zoom-in");
  const rowsTaller = page.getByTestId("piano-rows-taller");
  for (let i = 0; i < 6; i++) await rowsTaller.click({ force: true });
  // The longer pattern lowers the cap: keep pressing until it stops.
  for (let i = 0; i < 12; i++) {
    if (!(await zoomIn.isEnabled())) break;
    await zoomIn.click({ timeout: 1000 }).catch(() => {});
  }
  await expect(zoomIn).toBeDisabled();
  const drawn = await canvas.evaluate((c: HTMLCanvasElement) => {
    const px = c.getContext("2d")!.getImageData(5, 5, 1, 1).data;
    return { w: c.width, h: c.height, alpha: px[3] };
  });
  expect(drawn.w).toBeLessThanOrEqual(32_000);
  expect(drawn.w * drawn.h).toBeLessThanOrEqual(32_000_000);
  expect(drawn.alpha).toBeGreaterThan(0);
});
