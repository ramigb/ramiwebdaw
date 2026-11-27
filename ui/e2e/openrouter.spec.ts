import { expect, test } from "@playwright/test";
import {
  cleanup,
  expectIconButtonsLabeled,
  expectMenuInViewport,
  expectNoRawError,
  freshDefaultProject,
  shot,
} from "./firstTime.helpers";

test("first-time user picks OpenRouter in the agent panel", async ({ page }) => {
  test.setTimeout(30_000);
  const openRouterRequests: string[] = [];
  page.on("request", (request) => {
    if (request.url().startsWith("https://openrouter.ai/")) {
      openRouterRequests.push(request.url());
    }
  });
  await freshDefaultProject(page);

  try {
    const hint = page.getByTestId("first-run-hint");
    await expect(hint).toBeVisible();
    await page.getByTestId("first-run-hint-dismiss").click();
    await expect(hint).toHaveCount(0);

    await page.getByRole("button", { name: "Agent", exact: true }).click();
    const panel = page.getByTestId("agent-panel");
    await expect(panel).toBeVisible();
    await expectMenuInViewport(page, panel);

    const provider = page.getByTestId("agent-provider");
    await provider
      .locator('option[value="openrouter"]')
      .waitFor({ state: "attached" });
    await provider.selectOption("openrouter");
    await expect(provider).toHaveValue("openrouter");

    await expect(page.getByTestId("agent-key")).toBeVisible();
    await expect(page.getByTestId("agent-key-save")).toBeVisible();
    await expect(page.getByTestId("agent-key-state")).toContainText(
      "No key saved for this provider",
    );
    await expect(page.getByTestId("agent-base-url")).toHaveCount(0);

    const model = page.getByTestId("agent-model");
    await expect(model).toBeVisible();
    await expect(model).toHaveValue("openai/gpt-4o-mini");
    expect(await model.locator("option").allTextContents()).toEqual([
      "openai/gpt-4o-mini",
      "deepseek/deepseek-chat-v3.1",
      "google/gemini-2.5-flash",
    ]);

    await shot(page, "openrouter-provider");
    await expectNoRawError(page);
    await expectIconButtonsLabeled(page);
    expect(openRouterRequests).toEqual([]);
  } finally {
    await cleanup(page);
  }
});
