import { expect, test, type Page } from "@playwright/test";
import { rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  cleanup,
  engine,
  expectMenuInViewport,
  expectNoRawError,
  freshDefaultProject,
} from "./firstTime.helpers";

// e2e/node.d.ts declares rmSync without `recursive`; this story's temp
// project dir needs it (same augmentation approach export.spec.ts uses).
declare module "node:fs" {
  export function rmSync(
    path: string,
    options?: { force?: boolean; recursive?: boolean },
  ): void;
}

// M16-9 story (done-when): a first-time user saves the project, starts
// a new one and opens the saved one again — all from the visible
// "Project" menu at the left of the transport bar (Ctrl+S too), never
// seeing a tool/JSON error. Outside Tauri there is no native folder
// dialog, so the menu's docked inline "Project folder" field takes the
// path. The saved project lives in a unique os.tmpdir() dir — the
// headless resolves the absolute path itself.
const M16_SCREEN_DIR = "test-results/screens/M16";

async function shotM16(page: Page, name: string): Promise<void> {
  await page.screenshot({ path: `${M16_SCREEN_DIR}/${name}.png` });
}

interface Ctx {
  project: { name: string; tracks: { id: string; name: string }[] };
  project_path: string | null;
}

const trackNames = async (page: Page): Promise<string[]> => {
  const ctx = (await engine(page, { query: "get_context", args: {} })) as Ctx;
  return ctx.project.tracks.map((t) => t.name);
};

test("first-time story: save my project, start a new one, open it again", async ({
  page,
}) => {
  const projectDir = join(tmpdir(), `rdaw-e2e-project-${Date.now()}`);
  try {
    // Clean slate: the default project, unsaved — the state every
    // first-time user starts from.
    await freshDefaultProject(page);
    // Fresh browser context → the first-run hint is back; dismiss it
    // like a person.
    await page.getByTestId("first-run-hint-dismiss").click();

    // Make the project mine: add a Melodic Sampler through the
    // Browser's Instruments picker — a visible control, no engine().
    await page.getByTestId("browser-instrument-sampler_melodic").click();
    await expect(page.getByTestId("instrument-track")).toHaveText("Sampler");
    await expectNoRawError(page);

    // The closed state: one Project button at the left of the top bar.
    const projectButton = page.getByRole("button", { name: "Project menu" });
    await expect(projectButton).toBeVisible();
    await shotM16(page, "01-project-button");

    await projectButton.click();
    const popover = page.getByTestId("project-menu");
    await expect(popover).toBeVisible();
    await expectMenuInViewport(page, popover);
    // The menu items are the real hit targets — nothing clips or
    // covers them (elementFromPoint at an item's center is that item).
    const saveItem = popover.getByRole("menuitem", { name: "Save project", exact: true });
    const hitIsItem = await saveItem.evaluate((el) => {
      const b = el.getBoundingClientRect();
      const hit = document.elementFromPoint(
        b.left + b.width / 2,
        b.top + b.height / 2,
      );
      return hit === el || el.contains(hit);
    });
    expect(hitIsItem, "Save menu item is the elementFromPoint hit").toBe(true);
    await shotM16(page, "02-project-menu");

    // Save as…: no native dialog outside Tauri → the docked inline
    // "Project folder" field inside the popover.
    await popover
      .getByRole("menuitem", { name: "Save project as", exact: true })
      .click();
    const folderField = popover.getByRole("textbox", {
      name: "Project folder",
    });
    await expect(folderField).toBeVisible();
    await shotM16(page, "03-save-field");
    await folderField.fill(projectDir);
    await popover
      .getByRole("button", { name: "Save project" })
      .click();
    // Success: the menu closes, the status announces it.
    await expect(popover).toHaveCount(0);
    await expect(page.getByTestId("project-status")).toHaveText("Saved");
    await expectNoRawError(page);

    // The footer line names the saved folder.
    await projectButton.click();
    await expect(page.getByTestId("project-saved-in")).toHaveText(
      `Saved in ${projectDir}`,
    );
    await page.keyboard.press("Escape");
    await expect(popover).toHaveCount(0);

    // New project: the inline confirm asks first (never a floating
    // dialog), then the added track is gone.
    await projectButton.click();
    await popover.getByRole("menuitem", { name: "New project", exact: true }).click();
    const confirm = page.getByTestId("project-confirm");
    await expect(confirm).toContainText(
      "Start a new project? Unsaved changes are lost.",
    );
    await confirm
      .getByRole("button", { name: "Start new project" })
      .click();
    await expect(page.getByTestId("project-status")).toHaveText(
      "New project",
    );
    await expect
      .poll(async () => trackNames(page))
      .not.toContain("Sampler");
    await expectNoRawError(page);

    // Open…: the same field, the same dir, the track is back.
    await projectButton.click();
    await popover.getByRole("menuitem", { name: "Open project", exact: true }).click();
    await popover
      .getByRole("textbox", { name: "Project folder" })
      .fill(projectDir);
    await popover
      .getByRole("button", { name: "Open project" })
      .click();
    // The fresh project is unsaved — the inline confirm again.
    await page
      .getByTestId("project-confirm")
      .getByRole("button", { name: "Open project anyway" })
      .click();
    await expect(page.getByTestId("project-status")).toHaveText(
      "Opened Untitled",
    );
    await expect.poll(async () => trackNames(page)).toContain("Sampler");
    await expectNoRawError(page);
    await shotM16(page, "04-after-open");
  } finally {
    // Leave the shared headless as found — stopped, no tx, a fresh
    // default project — and drop the temp project dir.
    await cleanup(page).catch(() => {});
    rmSync(projectDir, { force: true, recursive: true });
  }
});
