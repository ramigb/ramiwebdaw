import { expect, test } from "@playwright/test";
import { copyFileSync, mkdtempSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { cleanup, expectNoRawError, freshDefaultProject } from "./firstTime.helpers";

declare module "node:fs" {
  export function copyFileSync(src: string, dest: string): void;
  export function mkdtempSync(prefix: string): string;
  export function realpathSync(path: string): string;
  export function rmSync(
    path: string,
    options?: { force?: boolean; recursive?: boolean },
  ): void;
}
declare module "node:path" {
  export function dirname(path: string): string;
}

// First-time-user story (Rami, 2026-11-30: "can we add soundfonts
// support?"): I have a .sf2 in my sample folder. I click it in the
// Browser, a track appears that plays it, and I pick another sound from
// the font in the instrument panel. Undo puts the first sound back.

let dir = "";
test.afterEach(async ({ page }) => {
  await cleanup(page);
  if (dir !== "") rmSync(dir, { force: true, recursive: true });
});

test("click a SoundFont in my folder, then pick one of its sounds", async ({
  page,
}, testInfo) => {
  dir = realpathSync(mkdtempSync(join(tmpdir(), "rdaw-sf2-")));
  const font = join(dirname(testInfo.file), "..", "..", "assets", "gm", "Jnsgm2.sf2");
  copyFileSync(font, join(dir, "My Font.sf2"));

  await freshDefaultProject(page);
  // The SoundFonts tab is visible from the default project and says
  // where to get free fonts (the app never downloads them).
  await expect(page.getByTestId("browser-soundfonts")).toBeVisible();
  await expect(page.getByTestId("browser-font-MuseScore General")).toContainText("MIT");

  await page.getByTestId("browser-add-folder").click();
  await page.getByTestId("browser-folder-input").fill(dir);
  await page.getByTestId("browser-folder-submit").click();
  const name = dir.split("/").pop()!;
  await page
    .getByTestId("browser-folder-list")
    .getByRole("button", { name: new RegExp(name) })
    .first()
    .click();

  const entry = page.getByTestId("folder-soundfont-My Font.sf2");
  await entry.scrollIntoViewIfNeeded();
  await entry.click();

  const pick = page.getByTestId("soundfont-preset");
  await expect(page.getByTestId("instrument-soundfont")).toBeVisible();
  await expect(pick).toHaveValue("0:0");
  await expect(page.getByTestId("instrument-preset")).toContainText("My Font.sf2");
  await expect(pick.locator("option")).not.toHaveCount(0);

  await pick.selectOption("0:40");
  await expect(pick).toHaveValue("0:40");

  await page.keyboard.press("Control+z");
  await expect(pick).toHaveValue("0:0");
  await expectNoRawError(page);
});
