import { test, expect } from "@playwright/test";
import { cleanup, engine, expectMenuInViewport } from "./firstTime.helpers";

test.afterEach(async ({ page }) => { await cleanup(page); });

test("chat-first studio changes the editable session and offers A2UI choices", async ({ page }) => {
  test.setTimeout(90_000);
  await page.goto("/");
  // Wait for the client before resetting the shared engine. The existing
  // context mirror refreshes on new_project, so no second navigation is needed.
  await page.getByTestId("agent-buddy").waitFor();
  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} });
  // Keep the crowded 1280px transport bar unchanged: the layout switch
  // belongs to the existing Agent dock, not the transport.
  await expect(page.getByTestId("transport-bar").getByTestId("studio-mode-toggle")).toHaveCount(0);
  await page.getByTestId("agent-buddy").click();
  const toggle = page.getByTestId("agent-panel").getByTestId("studio-mode-toggle");
  await expectMenuInViewport(page, toggle);
  await toggle.click();
  await expect(page.getByTestId("studio-session")).toBeVisible();
  await expect(page.getByTestId("main-view")).toBeHidden();
  await expect(page.getByTestId("agent-prompt")).toBeVisible();
  const provider = page.getByTestId("agent-provider");
  await provider.locator('option[value="scripted"]').waitFor({ state: "attached" });
  await provider.selectOption("scripted");
  await page.getByTestId("agent-model").selectOption("studio-demo");
  await page.getByTestId("agent-prompt").fill("Give me a new groove at 96 BPM");
  await page.getByTestId("agent-send").click();
  const reply = page.locator('[data-testid="agent-message"]:not([data-live])').getByTestId("a2ui-surface");
  await expect(reply).toBeVisible();
  await expect(reply.getByRole("button", { name: "Laid back" })).toBeEnabled();
  await page.getByRole("button", { name: "Laid back" }).click();
  await expect(page.getByTestId("agent-prompt")).toHaveValue("Make the drums more laid-back, keeping the melody.");
  await expect(page.getByTestId("studio-session")).toContainText("96 BPM");
  await page.getByTestId("studio-play").click();
  await expect(page.getByTestId("studio-play")).toHaveText("Stop");
  await page.getByTestId("studio-play").click();
  const session = page.getByTestId("studio-session");
  await session.locator(".studio-version").nth(1).click();
  await expect(page.getByTestId("agent-prompt")).toBeDisabled();
  await toggle.click();
  await expect(page.getByTestId("main-view")).toBeVisible();
  await expect(page.getByTestId("agent-prompt")).toBeDisabled();
  await toggle.click();
  await session.getByRole("button", { name: "Back to now" }).click();
  await expect(page.getByTestId("agent-prompt")).toBeEnabled();
  await page.getByRole("button", { name: "Open full DAW" }).click();
  await expect(page.getByTestId("main-view")).toBeVisible();
  await expect(page.getByTestId("tempo-input")).toHaveValue("96");
  await toggle.click();
  await expect(page.getByTestId("agent-prompt")).toHaveValue("Make the drums more laid-back, keeping the melody.");
  await expect(page.getByTestId("a2ui-surface")).toBeVisible();
});
