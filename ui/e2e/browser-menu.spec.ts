import { expect, test, type Page } from "@playwright/test";

// The Browser's right-click menu: context-aware items (disabled ones say
// why), drawn above every panel (hit-tested, like the branch menu), and
// its actions work against the live engine. Must match playwright.config.ts.
const WS_URL = process.env.RDAW_E2E_WS_URL ?? "ws://127.0.0.1:8766";

function engine(
  page: Page,
  req: { cmd?: string; query?: string; args: Record<string, unknown> },
): Promise<unknown> {
  return page.evaluate(
    ({ url, req }) =>
      new Promise<unknown>((resolve, reject) => {
        const ws = new WebSocket(url);
        ws.onopen = () => ws.send(JSON.stringify({ id: 1, ...req }));
        ws.onerror = () => reject(new Error(`websocket to ${url} failed`));
        ws.onmessage = (ev) => {
          const msg = JSON.parse(String(ev.data)) as {
            id?: number;
            ok?: boolean;
            value?: unknown;
            error?: { message?: string };
          };
          if (msg.id !== 1) return;
          ws.close();
          if (msg.ok) resolve(msg.value);
          else reject(new Error(msg.error?.message ?? "engine error"));
        };
      }),
    { url: WS_URL, req },
  );
}

type Ctx = {
  project: {
    tracks: {
      id: string;
      name: string;
      kind?: { instrument?: { mode?: { pads?: unknown[] } } };
    }[];
  };
};

test("right-click a kit sample: menu on top, add as pad, new sampler track", async ({
  page,
}) => {
  await page.goto("/");
  await engine(page, { cmd: "new_project", args: {} });
  await page.reload();
  await page.getByTestId("view-tab-playlist").click();

  const ctx = (await engine(page, { query: "get_context", args: {} })) as Ctx;
  const drums = ctx.project.tracks.find((t) => t.name === "Drums")!;
  const padsBefore = drums.kind!.instrument!.mode!.pads!.length;

  await page.getByTestId("kit-sample-clap").click({ button: "right" });
  const menu = page.getByTestId("context-menu");
  await expect(menu).toBeVisible();
  // The menu sticks out of the Browser over the main view: it must be
  // the topmost thing where it is drawn.
  const onTop = await menu.evaluate((m) => {
    const r = m.getBoundingClientRect();
    const hit = document.elementFromPoint(r.right - 8, r.top + r.height / 2);
    return hit !== null && m.contains(hit);
  });
  expect(onTop).toBe(true);
  // Drums is a kit, not a melodic sampler: that item says why it's off.
  const load = menu.getByRole("menuitem", { name: /Load into the selected sampler/ });
  await expect(load).toBeDisabled();
  await expect(load).toContainText("Select a Melodic Sampler track first.");

  await menu.getByRole("menuitem", { name: "Add as a new pad on Drums" }).click();
  await expect(menu).toHaveCount(0);
  await expect
    .poll(async () => {
      const c = (await engine(page, { query: "get_context", args: {} })) as Ctx;
      return c.project.tracks.find((t) => t.id === drums.id)!.kind!.instrument!
        .mode!.pads!.length;
    })
    .toBe(padsBefore + 1);

  // Esc closes without doing anything.
  await page.getByTestId("kit-sample-clap").click({ button: "right" });
  await expect(menu).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(menu).toHaveCount(0);

  // A new melodic sampler loaded with this sample, selected.
  await page.getByTestId("kit-sample-clap").click({ button: "right" });
  await menu
    .getByRole("menuitem", { name: "New Melodic Sampler track with this sample" })
    .click();
  await expect(page.getByTestId("instrument-track")).toHaveText("Sampler");
  await expect(page.getByTestId("param-sample")).toHaveValue("kit:clap");
});
