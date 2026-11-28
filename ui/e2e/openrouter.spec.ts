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

    // Keys live only in Settings; the panel shows the way there.
    await expect(page.getByTestId("agent-key")).toHaveCount(0);
    await expect(page.getByTestId("agent-key-state")).toContainText(
      "No OpenRouter key yet",
    );
    await expect(page.getByTestId("agent-base-url")).toHaveCount(0);

    const model = page.getByTestId("agent-model");
    await expect(model).toBeVisible();
    await expect(model).toHaveValue("deepseek/deepseek-v4.1-flash");
    // A free text box: any OpenRouter id can be pasted; suggestions are a hint list.
    await expect(model).toHaveJSProperty("tagName", "INPUT");
    expect(
      await page
        .locator("#agent-model-suggestions option")
        .evaluateAll((os) => os.map((o) => (o as HTMLOptionElement).value)),
    ).toEqual([
      "deepseek/deepseek-v4.1-flash",
      "openai/gpt-6-luna",
      "anthropic/claude-haiku-5.5",
    ]);

    await shot(page, "openrouter-provider");
    await expectNoRawError(page);
    await expectIconButtonsLabeled(page);
    expect(openRouterRequests).toEqual([]);
  } finally {
    await cleanup(page);
  }
});

test("switching from a local server to OpenRouter sends the key to OpenRouter, not the old URL", async ({
  page,
}) => {
  test.setTimeout(30_000);
  const hits: string[] = [];
  const bodies: string[] = [];
  // Fake both endpoints: nothing leaves the machine.
  await page.route(/openrouter\.ai|localhost:1234/, (route) => {
    hits.push(new URL(route.request().url()).host);
    bodies.push(route.request().postData() ?? "");
    return route.fulfill({ status: 500, body: "fake" });
  });
  await freshDefaultProject(page);

  try {
    await page.getByTestId("first-run-hint-dismiss").click();
    await page.getByRole("button", { name: "Agent", exact: true }).click();
    const provider = page.getByTestId("agent-provider");
    await provider.selectOption("openai_compatible");
    await page.getByTestId("agent-base-url").fill("http://localhost:1234/v1");

    await provider.selectOption("openrouter");
    await page.getByTestId("agent-open-keys").click();
    await expect(page.getByTestId("settings-panel")).toBeVisible();
    await page.getByTestId("api-key-openrouter").fill("sk-or-fake");
    await page.getByTestId("api-key-save-openrouter").click();
    await expect(page.getByTestId("api-key-state-openrouter")).toHaveText("Key saved");
    await expect(page.getByTestId("agent-key-state")).toHaveCount(0);
    await page.getByTestId("settings-close").click();
    await page.getByTestId("agent-model").fill("z-ai/glm-5.3");
    await page.getByTestId("agent-prompt").fill("make a beat");
    await page.getByTestId("agent-send").click();

    await expect.poll(() => hits.length).toBeGreaterThan(0);
    expect(hits.every((h) => h === "openrouter.ai")).toBe(true);
    // The pasted model id is the one sent.
    expect(bodies.some((b) => b.includes('"model":"z-ai/glm-5.3"'))).toBe(true);
  } finally {
    await cleanup(page);
  }
});
