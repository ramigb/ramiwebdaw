import { expect, test, type Page } from "@playwright/test";
import { existsSync, rmSync } from "node:fs";
import {
  cleanup,
  engine,
  expectMenuInViewport,
  expectNoRawError,
} from "./firstTime.helpers";

// e2e/node.d.ts declares only the fs calls the earlier specs needed;
// this story's extra calls are declared structurally here, same
// approach taste.spec.ts takes.
declare module "node:fs" {
  export function existsSync(path: string): boolean;
  export function rmSync(
    path: string,
    options?: { force?: boolean; recursive?: boolean },
  ): void;
}

// M16 story (done-when): a first-time user clicks Export in the
// transport bar, picks the defaults, and a WAV lands in the project's
// exports/ folder — the UI showing the written path. The default
// project is unsaved, so the first "Export WAV" click surfaces the
// panel's own save flow (there is no separate File menu): "Save
// project…" → the docked inline folder field → Save runs save_project
// and the panel retries the export itself. The saved project lives
// under the repo's scratch target/ dir — the headless resolves the
// absolute path itself.
//
// The headless ws URL must match playwright.config.ts's VITE_RDAW_WS —
// the app's own transport resolves the same value.
const M16_SCREEN_DIR = "test-results/screens/M16";

async function shotM16(page: Page, name: string): Promise<void> {
  await page.screenshot({ path: `${M16_SCREEN_DIR}/${name}.png` });
}

test("first-time story: export my beat as WAV", async ({ page }) => {
  const projectDir = decodeURIComponent(
    new URL(
      `../../target/e2e-export-proj${process.env.RDAW_E2E_SCRATCH_SUFFIX ?? ""}`,
      import.meta.url,
    ).pathname,
  );
  try {
    // Clean slate: a fresh default project, unsaved — the state every
    // first-time user starts from. engine() here is cleanup-only, the
    // same role other specs give it.
    await page.goto("/");
    await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
    await engine(page, { cmd: "new_project", args: {} });
    await page.goto("/");

    // The closed state: one Export button in the transport bar.
    const exportButton = page.getByRole("button", { name: "Export mix" });
    await expect(exportButton).toBeVisible();
    await shotM16(page, "01-export-button");

    await exportButton.click();
    const popover = page.getByTestId("export-popover");
    await expect(popover).toBeVisible();
    await expectMenuInViewport(page, popover);
    // The Export WAV button is the real hit target — nothing clips or
    // covers it (elementFromPoint at its center is that button).
    const go = popover.getByRole("button", { name: "Export WAV" });
    const hitIsGo = await go.evaluate((el) => {
      const b = el.getBoundingClientRect();
      const hit = document.elementFromPoint(
        b.left + b.width / 2,
        b.top + b.height / 2,
      );
      return hit === el || el.contains(hit);
    });
    expect(hitIsGo, "Export WAV button is the elementFromPoint hit").toBe(true);
    await shotM16(page, "02-export-popover");

    // First export on an unsaved project: the popover explains the fix
    // — never the raw wire error.
    await go.click();
    await expect(page.getByTestId("export-save-first")).toContainText(
      "Save the project first — exports go into its exports/ folder",
    );
    await expectNoRawError(page);

    // The panel's save flow: outside Tauri "Save project…" reveals the
    // docked inline folder field; Save runs save_project and the panel
    // retries the export on its own.
    await page.getByTestId("export-save-pick").click();
    await page
      .getByRole("textbox", { name: "Project folder" })
      .fill(projectDir);
    await page
      .getByRole("button", { name: "Save project", exact: true })
      .click();

    // The export lands in <project>/exports/ and the popover shows the
    // written path.
    const result = page.getByTestId("export-result");
    await expect(result).toBeVisible({ timeout: 60_000 });
    await expect(result).toContainText("Saved to");
    const exportPath = page.getByRole("textbox", {
      name: "Exported file path",
    });
    const written = await exportPath.textContent();
    expect(written?.endsWith(".wav"), `export path ${written}`).toBe(true);
    expect(written).toContain("exports");
    // The long path elides its START — the file name's tail span is
    // really visible: non-zero width, inside the field's own box.
    const pathTail = exportPath.locator(".path-tail");
    await expect(pathTail).toHaveText(/^\/untitled\.wav$/);
    const tailBox = await pathTail.boundingBox();
    const pathBox = await exportPath.boundingBox();
    expect(tailBox, "path tail box").not.toBeNull();
    expect(pathBox, "export path box").not.toBeNull();
    expect(tailBox!.width).toBeGreaterThan(0);
    expect(tailBox!.x).toBeGreaterThanOrEqual(pathBox!.x - 0.5);
    expect(tailBox!.x + tailBox!.width).toBeLessThanOrEqual(
      pathBox!.x + pathBox!.width + 0.5,
    );
    // The WAV really landed under <project dir>/exports/.
    expect(existsSync(written!), `${written} exists`).toBe(true);
    // The default project's pattern is empty — digital silence reads
    // as the plain sentence, never "peak null dB".
    await expect(page.getByTestId("export-silent")).toHaveText(
      "The mix is silent — nothing is playing in this range",
    );
    await expectNoRawError(page);
    await shotM16(page, "03-export-success");
  } finally {
    // Leave the shared headless as found — stopped, no tx, a fresh
    // default (unsaved) project — and drop the temp project dir.
    await cleanup(page).catch(() => {});
    rmSync(projectDir, { force: true, recursive: true });
  }
});

test("first-time story: export my beat as MP3", async ({ page }) => {
  const projectDir = decodeURIComponent(
    new URL(
      `../../target/e2e-export-proj-mp3${process.env.RDAW_E2E_SCRATCH_SUFFIX ?? ""}`,
      import.meta.url,
    ).pathname,
  );
  try {
    // Same clean slate as the WAV story: a fresh default project.
    await page.goto("/");
    await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
    await engine(page, { cmd: "new_project", args: {} });
    await page.goto("/");

    // A real beat first — the story exports an actual mix, not silence:
    // a kick four-on-the-floor clicked into the Steps grid like the
    // beat story does (Steps is one F6 from the Playlist home view).
    await page.keyboard.press("F6");
    const grid = page.getByTestId("step-grid");
    await expect(grid).toBeVisible();
    const kickRow = grid.locator(".step-row").filter({
      has: page.getByText("kick", { exact: true }),
    });
    await expect(kickRow).toHaveCount(1);
    const kickMatch = /^step-row-(\d+)$/.exec(
      (await kickRow.getAttribute("data-testid")) ?? "",
    );
    expect(kickMatch, "kick row testid").not.toBeNull();
    const kick = Number(kickMatch![1]);
    for (const step of [0, 4, 8, 12]) {
      const cell = page.getByTestId(`step-${kick}-${step}`);
      await cell.click();
      await expect(cell).toHaveAttribute("aria-pressed", "true");
    }

    await page.getByRole("button", { name: "Export mix" }).click();
    const popover = page.getByTestId("export-popover");
    await expect(popover).toBeVisible();

    // The Format select swaps Bit depth for Bitrate (320 default) and
    // the file name follows the new extension.
    await popover.getByTestId("export-format").selectOption("mp3");
    await expect(popover.getByTestId("export-bitrate")).toHaveValue("320");
    await expect(popover.getByTestId("export-depth")).toHaveCount(0);
    await expect(popover.getByTestId("export-name")).toHaveValue(
      "untitled.mp3",
    );

    const go = popover.getByRole("button", { name: "Export MP3" });
    await expect(go).toBeVisible();
    await go.click();
    await expect(page.getByTestId("export-save-first")).toContainText(
      "Save the project first — exports go into its exports/ folder",
    );

    await page.getByTestId("export-save-pick").click();
    await page
      .getByRole("textbox", { name: "Project folder" })
      .fill(projectDir);
    await page
      .getByRole("button", { name: "Save project", exact: true })
      .click();

    // The MP3 really lands in <project dir>/exports/ and the result
    // line names it.
    const result = page.getByTestId("export-result");
    await expect(result).toBeVisible({ timeout: 60_000 });
    const exportPath = page.getByRole("textbox", {
      name: "Exported file path",
    });
    const written = await exportPath.textContent();
    expect(written?.endsWith(".mp3"), `export path ${written}`).toBe(true);
    expect(written).toContain("exports");
    // Same real-visibility check on the elided path's tail.
    const pathTail = exportPath.locator(".path-tail");
    await expect(pathTail).toHaveText(/^\/untitled\.mp3$/);
    const tailBox = await pathTail.boundingBox();
    const pathBox = await exportPath.boundingBox();
    expect(tailBox!.width).toBeGreaterThan(0);
    expect(tailBox!.x).toBeGreaterThanOrEqual(pathBox!.x - 0.5);
    expect(tailBox!.x + tailBox!.width).toBeLessThanOrEqual(
      pathBox!.x + pathBox!.width + 0.5,
    );
    expect(existsSync(written!), `${written} exists`).toBe(true);
    // The kick steps render a real mix: the stats line reports a peak
    // level and the silent-range note never appears.
    await expect(page.getByTestId("export-stats")).toContainText("peak");
    await expect(page.getByTestId("export-silent")).toHaveCount(0);
    await expectNoRawError(page);
    await shotM16(page, "export-mp3");
  } finally {
    await cleanup(page).catch(() => {});
    rmSync(projectDir, { force: true, recursive: true });
  }
});
