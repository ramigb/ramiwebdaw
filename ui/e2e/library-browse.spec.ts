import { expect, test } from "@playwright/test";
import {
  copyFileSync,
  mkdirSync,
  mkdtempSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { cleanup, expectNoRawError, freshDefaultProject } from "./firstTime.helpers";

// e2e/node.d.ts declares only the fs calls the other specs need.
declare module "node:fs" {
  export function copyFileSync(src: string, dest: string): void;
  export function mkdirSync(path: string): void;
  export function mkdtempSync(prefix: string): string;
  export function realpathSync(path: string): string;
  export function writeFileSync(path: string, data: Uint8Array): void;
  export function rmSync(
    path: string,
    options?: { force?: boolean; recursive?: boolean },
  ): void;
}
declare module "node:path" {
  export function dirname(path: string): string;
}

// First-time-user story (Rami, 2026-11-28: "it shows but it's broken"):
// I add my sample folder, open it like a file tree, and drag a snare
// from a subfolder onto a Steps pad row. The row now plays that file
// and is named after it, and the whole drop is one undo step.

let dir = "";
test.afterEach(async ({ page }) => {
  await cleanup(page);
  if (dir !== "") rmSync(dir, { force: true, recursive: true });
});

test("browse a library folder and drag a file onto a Steps pad", async ({
  page,
}, testInfo) => {
  dir = realpathSync(mkdtempSync(join(tmpdir(), "rdaw-browse-")));
  const kit = join(dirname(testInfo.file), "..", "..", "assets", "kit");
  mkdirSync(join(dir, "Snares"));
  copyFileSync(join(kit, "snare.wav"), join(dir, "Snares", "Tight Snare.wav"));

  await freshDefaultProject(page);
  await page.keyboard.press("F6");
  await expect(page.getByTestId("step-grid")).toBeVisible();

  await page.getByTestId("browser-add-folder").click();
  await page.getByTestId("browser-folder-input").fill(dir);
  await page.getByTestId("browser-folder-submit").click();

  const name = dir.split("/").pop()!;
  await page
    .getByTestId("browser-folder-list")
    .getByRole("button", { name: new RegExp(name) })
    .first()
    .click();
  await page.getByTestId("folder-node-Snares").click();
  const file = page.getByTestId("folder-file-Tight Snare.wav");
  await file.scrollIntoViewIfNeeded();

  const from = await file.boundingBox();
  const to = await page.getByTestId("step-row-36").boundingBox();
  expect(from && to).toBeTruthy();
  await page.mouse.move(from!.x + from!.width / 2, from!.y + from!.height / 2);
  await page.mouse.down();
  await page.mouse.move(to!.x + 40, to!.y + to!.height / 2, { steps: 12 });
  await expect(page.getByTestId("step-row-36")).toHaveClass(/drop-hover/);
  await page.mouse.up();
  await expect(page.getByTestId("pad-name-36")).toContainText("Tight Snare");

  // One undo puts the kick back.
  await page.keyboard.press("Control+z");
  await expect(page.getByTestId("pad-name-36")).toContainText("kick");
  await expectNoRawError(page);
});

// Rami, 2026-11-28: a sample dropped in Steps but not on a row makes a
// new pad instead of doing nothing — kit samples and my own files.
test("drop a sample below the Steps rows to add a new pad", async ({
  page,
}, testInfo) => {
  dir = realpathSync(mkdtempSync(join(tmpdir(), "rdaw-newpad-")));
  const kit = join(dirname(testInfo.file), "..", "..", "assets", "kit");
  copyFileSync(join(kit, "tom.wav"), join(dir, "Big Tom.wav"));

  await freshDefaultProject(page);
  await page.keyboard.press("F6");
  await expect(page.getByTestId("step-grid")).toBeVisible();
  const rowsBefore = await page.locator('[data-testid^="step-row-"]').count();

  await page.getByTestId("browser-add-folder").click();
  await page.getByTestId("browser-folder-input").fill(dir);
  await page.getByTestId("browser-folder-submit").click();
  const name = dir.split("/").pop()!;
  await page
    .getByTestId("browser-folder-list")
    .getByRole("button", { name: new RegExp(name) })
    .first()
    .click();
  const file = page.getByTestId("folder-file-Big Tom.wav");
  await file.scrollIntoViewIfNeeded();

  // Drop on the "Add pad" row: Steps, but not on a pad row.
  const from = await file.boundingBox();
  const to = await page.getByTestId("add-pad-row").boundingBox();
  expect(from && to).toBeTruthy();
  await page.mouse.move(from!.x + from!.width / 2, from!.y + from!.height / 2);
  await page.mouse.down();
  await page.mouse.move(to!.x + to!.width - 20, to!.y + to!.height / 2, {
    steps: 12,
  });
  await expect(page.getByTestId("add-pad-row")).toHaveClass(/drop-hover/);
  await page.mouse.up();

  await expect(page.locator('[data-testid^="step-row-"]')).toHaveCount(rowsBefore + 1);
  await expect(page.locator('[data-testid^="pad-name-"]').last()).toContainText("Big Tom");
  await expectNoRawError(page);
});

// Rami, 2026-11-29: "give the agent access to files like MIDI". A .mid
// in my library folder shows in the browser with the next step: ask the
// agent (it reads it with read_midi_file).
test("a MIDI file in a library folder shows with a hint to ask the agent", async ({
  page,
}) => {
  dir = realpathSync(mkdtempSync(join(tmpdir(), "rdaw-midi-")));
  const track = [0x00, 0x90, 0x3c, 0x50, 0x60, 0x80, 0x3c, 0x00, 0x00, 0xff, 0x2f, 0x00];
  writeFileSync(
    join(dir, "song.mid"),
    new Uint8Array([
      ...Array.from("MThd", (c) => c.charCodeAt(0)),
      0, 0, 0, 6, 0, 0, 0, 1, 0, 0x60,
      ...Array.from("MTrk", (c) => c.charCodeAt(0)),
      0, 0, 0, track.length,
      ...track,
    ]),
  );

  await freshDefaultProject(page);
  await page.getByTestId("browser-add-folder").click();
  await page.getByTestId("browser-folder-input").fill(dir);
  await page.getByTestId("browser-folder-submit").click();
  const name = dir.split("/").pop()!;
  await page
    .getByTestId("browser-folder-list")
    .getByRole("button", { name: new RegExp(name) })
    .first()
    .click();

  const midi = page.getByTestId("folder-midi-song.mid");
  await expect(midi).toBeVisible();
  await expect(midi).toHaveAttribute("title", /Ask the agent/);
  await midi.click();
  await expectNoRawError(page);
});

// Rami, 2026-11-30: "Sample library also should have its own refresh".
// I open my folder, drop a new file into it outside the app, click
// Refresh folders, and the new file shows without reopening anything.
test("Refresh folders shows a file added after the folder was opened", async ({
  page,
}, testInfo) => {
  dir = realpathSync(mkdtempSync(join(tmpdir(), "rdaw-refresh-")));
  const kit = join(dirname(testInfo.file), "..", "..", "assets", "kit");
  copyFileSync(join(kit, "snare.wav"), join(dir, "Old Snare.wav"));

  await freshDefaultProject(page);
  await page.getByTestId("browser-add-folder").click();
  await page.getByTestId("browser-folder-input").fill(dir);
  await page.getByTestId("browser-folder-submit").click();
  const name = dir.split("/").pop()!;
  await page
    .getByTestId("browser-folder-list")
    .getByRole("button", { name: new RegExp(name) })
    .first()
    .click();
  await expect(page.getByTestId("folder-file-Old Snare.wav")).toBeVisible();

  copyFileSync(join(kit, "snare.wav"), join(dir, "New Snare.wav"));
  await expect(page.getByTestId("folder-file-New Snare.wav")).toHaveCount(0);
  await page.getByTestId("browser-refresh-folders").click();
  await expect(page.getByTestId("folder-file-New Snare.wav")).toBeVisible();
  await expectNoRawError(page);
});
