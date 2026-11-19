import { expect, test } from "@playwright/test";

// One command travels UI → core → event → UI, then undo travels the same
// path back. The tempo input is a read-only mirror plus a gesture draft;
// Ctrl+Z is ignored while an editable control has focus, by design.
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

  // Move focus off the input so the browser-level Ctrl+Z handler sees it.
  await page.getByTestId("main-view").click();
  await page.keyboard.press("Control+z");

  await expect(tempo).toHaveValue("90");
  await expect(undo).toBeDisabled();
});
