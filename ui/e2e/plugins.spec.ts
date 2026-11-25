import { expect, test } from "@playwright/test";
import { engine } from "./firstTime.helpers";

// First-time user, no plugins installed (CI/WSL): both visible ways to
// find plugins work, explain the next step, and never show an error.
test("look for VST plugins from the Browser and from the Mixer", async ({
  page,
}) => {
  await page.goto("/");
  await engine(page, { cmd: "new_project", args: {} });
  await page.reload();
  const section = page.getByTestId("browser-plugins");
  await section.scrollIntoViewIfNeeded();
  const scan = page.getByTestId("browser-plugins-scan");
  await expect(scan).toHaveText("Find my plugins");
  await scan.click();
  await expect(scan).toBeEnabled({ timeout: 30_000 });
  await expect(section.getByRole("alert")).toHaveCount(0);

  await page.getByTestId("view-tab-mixer").click();
  const add = page.getByTestId("fx-add-master");
  await add.selectOption("scan-plugins");
  await expect(add).toHaveValue("");
  await expect(page.getByTestId("strip-error-master")).toHaveCount(0);
  await page.screenshot({ path: "test-results/screens/plugins-empty.png" });
});
