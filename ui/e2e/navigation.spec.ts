import { expect, test } from "@playwright/test";

// The shell stays navigable: every view tab reaches its view, and the
// branch menu in the transport bar opens on top of the main view (it was
// clipped by the bar's overflow and covered by main). Real clicks, no
// `force`, so Playwright's hit-target check fails if anything covers them.
test("view tabs switch views and the branch menu is clickable over main", async ({ page }) => {
  await page.goto("/");

  for (const [tab, root] of [
    ["steps", "step-sequencer"],
    ["piano", "piano-roll"],
    ["mixer", "mixer"],
    ["playlist", "playlist"],
  ] as const) {
    await page.getByTestId(`view-tab-${tab}`).click();
    await expect(page.getByTestId(root)).toBeVisible();
  }

  await page.getByTestId("branch-toggle").click();
  // Hit-test before any click: Playwright would scroll a clipped panel into
  // view inside the bar, which hides the bug. The panel's middle must be
  // the topmost thing on screen, as the user sees it.
  const onTop = await page.getByTestId("branch-panel").evaluate((panel) => {
    const r = panel.getBoundingClientRect();
    const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
    return hit !== null && panel.contains(hit);
  });
  expect(onTop).toBe(true);
  const name = page.getByTestId("branch-new-name");
  await name.click();
  await name.fill("nav-check");
  await page.getByTestId("branch-create").click();
  await expect(page.getByTestId("branch-list")).toContainText("nav-check");
});
