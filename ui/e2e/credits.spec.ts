import { expect, test } from "@playwright/test";
import {
  cleanup,
  expectIconButtonsLabeled,
  expectNoRawError,
  freshDefaultProject,
  shot,
} from "./firstTime.helpers";

test("first-time user finds who made the app in Settings → About & credits", async ({ page }) => {
  test.setTimeout(30_000);
  await freshDefaultProject(page);
  try {
    await page.getByRole("button", { name: "Settings", exact: true }).click();
    await expect(page.getByTestId("settings-panel")).toBeVisible();
    // Provider keys live here, not in the agent panel.
    await expect(page.getByTestId("api-key-openrouter")).toBeVisible();

    await page.getByTestId("settings-credits").click();
    const credits = page.getByTestId("credits-page");
    await expect(credits).toBeVisible();
    await expect(page.getByTestId("credits-contributors").locator("li").first()).toContainText("Hamza");
    await expect(page.getByTestId("credits-testers").locator("li").first()).toContainText("First Mac beta tester");
    await expect(page.getByTestId("credits-agents")).toContainText("Claude");
    await expect(page.getByTestId("credits-libraries")).toContainText("loro");
    await expect(page.getByTestId("api-key-openrouter")).toBeHidden();
    await shot(page, "credits");
    await expectNoRawError(page);
    await expectIconButtonsLabeled(page);

    await page.getByTestId("settings-credits").click();
    await expect(credits).toHaveCount(0);
    await expect(page.getByTestId("api-key-openrouter")).toBeVisible();
  } finally {
    await cleanup(page);
  }
});
