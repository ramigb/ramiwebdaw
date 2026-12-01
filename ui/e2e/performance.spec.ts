import { expect, test } from "@playwright/test";
import {
  cleanup,
  engine,
  expectNoRawError,
  freshDefaultProject,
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
