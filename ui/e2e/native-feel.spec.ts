import { expect, test } from "@playwright/test";
import { cleanup, engine, freshDefaultProject } from "./firstTime.helpers";

// The app should feel like a desktop app, not a web page: no browser
// right-click menu anywhere, no reload/find keys, hairline scrollbars.
// Headless Chromium hides scrollbars by default; show them so the
// width check measures the real thing.
test.use({ launchOptions: { ignoreDefaultArgs: ["--hide-scrollbars"] } });

test.afterEach(async ({ page }) => cleanup(page));

test("no browser feel: menus, keys, scrollbars", async ({ page }) => {
  await freshDefaultProject(page);
  await expect(page.getByTestId("view-tabs")).toBeVisible();

  // Right-click on any blank area: the browser menu is suppressed.
  const shown = await page.evaluate(() =>
    [document.body, document.querySelector(".app"), document.querySelector('[data-testid="view-tabs"]')].map(
      (el) => el!.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true })),
    ),
  );
  expect(shown).toEqual([false, false, false]);

  // Browser keys (reload, find) do nothing.
  const prevented = await page.evaluate(() =>
    [{ key: "r", ctrlKey: true }, { key: "f", ctrlKey: true }, { key: "F3" }].map((init) => {
      const e = new KeyboardEvent("keydown", { ...init, bubbles: true, cancelable: true });
      document.body.dispatchEvent(e);
      return e.defaultPrevented;
    }),
  );
  expect(prevented).toEqual([true, true, true]);

  // Every scrollable element uses a hairline scrollbar.
  const widest = await page.evaluate(() => {
    let max = 0;
    for (const el of document.querySelectorAll<HTMLElement>("*")) {
      if (el.scrollHeight > el.clientHeight && el.clientHeight > 0) {
        const s = getComputedStyle(el);
        if (s.overflowY === "auto" || s.overflowY === "scroll") {
          max = Math.max(max, el.offsetWidth - el.clientWidth - parseFloat(s.borderLeftWidth) - parseFloat(s.borderRightWidth));
        }
      }
    }
    return max;
  });
  expect(widest).toBeLessThanOrEqual(6);

  // Right-click a track header: its own menu, and Mute works from it.
  const ctx = (await engine(page, { query: "get_context", args: {} })) as {
    project: { tracks: { id: string }[] };
  };
  const id = ctx.project.tracks[0].id;
  await page.getByTestId(`track-header-${id}`).click({ button: "right", position: { x: 60, y: 46 } });
  const menu = page.getByTestId("context-menu");
  await expect(menu).toBeVisible();
  await page.screenshot({ path: "test-results/screens/native-feel/track-menu.png" });
  await menu.getByRole("menuitem", { name: "Mute" }).click();
  await expect(menu).toBeHidden();
  await expect(page.getByTestId(`track-mute-${id}`)).toHaveAttribute("aria-pressed", "true");
});
