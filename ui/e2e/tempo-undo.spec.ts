import { expect, test } from "@playwright/test";

// One command travels UI → core → event → UI, then undo travels the same
// path back. The tempo input is a read-only mirror plus a gesture draft;
// Enter commits and leaves the field, so Ctrl+Z goes to the core's undo.
test("tempo 120 → shows 120 → Ctrl+Z → 90", async ({ page }) => {
  await page.goto("/");

  const tempo = page.getByTestId("tempo-input");
  const undo = page.getByTestId("undo-button");

  // The core's new-project default, once the mirror connects.
  await expect(tempo).toHaveValue("90");
  await expect(undo).toBeDisabled();

  await tempo.fill("120");
  await tempo.press("Enter");
  await expect(tempo).toHaveValue("120");
  await expect(undo).toBeEnabled();

  await page.keyboard.press("Control+z");

  await expect(tempo).toHaveValue("90");
  await expect(undo).toBeDisabled();
});
