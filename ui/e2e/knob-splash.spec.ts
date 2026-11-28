import { expect, test } from "@playwright/test";
import { cleanup, expectNoRawError, freshDefaultProject } from "./firstTime.helpers";

// First-time-user stories (Rami, 2026-11-28):
// - The app opens on a splash with its version and build number, and the
//   splash goes away by itself once the project is there.
// - I drag a pad knob somewhere odd, middle-click it, and it is back at
//   its default; a fresh kit pad's gain reads 0 dB.

test.afterEach(async ({ page }) => {
  await cleanup(page);
});

test("the splash shows the version, then gets out of the way", async ({ page }) => {
  const html = await (await page.request.get("/")).text();
  expect(html).toMatch(/v\d+\.\d+\.\d+ · build (\d+|dev) \(/);
  await freshDefaultProject(page);
  await expect(page.getByTestId("splash")).toHaveCount(0);
  await expect(page.getByTestId("step-grid").or(page.getByTestId("playlist"))).toBeVisible();
});

test("middle-click puts a pad knob back to its default", async ({ page }) => {
  await freshDefaultProject(page);
  await page.keyboard.press("F6");
  const gain = page.getByTestId("pad-param-gain_db");
  const pan = page.getByTestId("pad-param-pan");
  await expect(pan).toBeAttached();
  await expect(gain).toHaveValue("0");

  // Drag the pan dial up: the value moves off center.
  const dial = page.locator(".knob-dial").filter({ has: pan });
  const box = await dial.boundingBox();
  expect(box).toBeTruthy();
  const x = box!.x + box!.width / 2;
  const y = box!.y + box!.height / 2;
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x, y - 40, { steps: 6 });
  await page.mouse.up();
  await expect(pan).not.toHaveValue("0");

  await page.mouse.move(x, y);
  await page.mouse.down({ button: "middle" });
  await page.mouse.up({ button: "middle" });
  await expect(pan).toHaveValue("0");
  await expectNoRawError(page);
});
