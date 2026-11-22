import { expect, test, type Page } from "@playwright/test";

// The M4 piano-draw story against the live engine: open the default
// Drums pattern in the Piano view (F7), draw a note with a real mouse
// click on the canvas at the snare row (key 38), step 4 (tick 960),
// then check the mirror's hidden note list, switch to Steps (F6) to
// see that cell on, and finally read the core's `get_pattern` back
// over a second ws connection — the UI mirror is not proof alone.
//
// The headless ws URL must match playwright.config.ts's VITE_RDAW_WS —
// the app's own transport resolves the same value.
const WS_URL = "ws://127.0.0.1:8766";

const SNARE = 38;
const STEP = 4; // 0-based step index → tick 960

/** Grid geometry lives on the piano canvas as data attributes — the
 * spec reads it from the DOM instead of copying PianoRoll.tsx
 * constants (C-113). */
async function pianoGeo(page: Page) {
  const geo = await page.getByTestId("piano-canvas").evaluate((el) => {
    const d = (el as HTMLElement).dataset;
    return {
      rowH: Number(d.rowH),
      pxPerStep: Number(d.pxPerStep),
      stepTicks: Number(d.stepTicks),
      keyColW: Number(d.keyColW),
      rulerH: Number(d.rulerH),
    };
  });
  return {
    ...geo,
    tick: STEP * geo.stepTicks,
    canvasX: (tick: number) => (tick * geo.pxPerStep) / geo.stepTicks,
    canvasY: (key: number) => (127 - key) * geo.rowH + geo.rowH / 2,
  };
}

interface EngineFrame {
  id?: number;
  ok?: boolean;
  value?: unknown;
  error?: { message?: string };
}

/**
 * One request → one reply over a fresh WebSocket opened inside the page,
 * using the same frame shape WsTransport sends ({id, cmd|query, args}).
 * Lets the story ask the engine for truth without touching prod code.
 */
function engine(
  page: Page,
  req: { cmd?: string; query?: string; args: Record<string, unknown> },
): Promise<unknown> {
  return page.evaluate(
    ({ url, req }) =>
      new Promise<unknown>((resolve, reject) => {
        const ws = new WebSocket(url);
        const timer = setTimeout(() => {
          ws.close();
          reject(new Error("engine reply timeout"));
        }, 10_000);
        ws.onopen = () => ws.send(JSON.stringify({ id: 1, ...req }));
        ws.onerror = () => {
          clearTimeout(timer);
          reject(new Error(`websocket to ${url} failed`));
        };
        ws.onmessage = (ev) => {
          let msg: EngineFrame;
          try {
            msg = JSON.parse(String(ev.data)) as EngineFrame;
          } catch {
            return; // untrusted frame: ignore
          }
          if (msg.id !== 1) return; // pushes and other replies: not ours
          clearTimeout(timer);
          ws.close();
          if (msg.ok === true) resolve(msg.value);
          else reject(new Error(msg.error?.message ?? "engine error"));
        };
      }),
    { url: WS_URL, req },
  );
}

test("piano draw shows in steps", async ({ page }) => {
  await page.goto("/");

  // All specs share the run's one headless server: close any tx a
  // crashed turn left open (ignored when none is — new_project refuses
  // under an open tx), reset to the default project, and reload so the
  // mirror re-reads it.
  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} });
  await page.goto("/");

  // A fresh project opens on the Playlist home view — F6 for Steps.
  await page.keyboard.press("F6");
  await expect(page.getByTestId("step-grid")).toBeVisible();

  // F7 switches the main view to Piano through the `show` command —
  // the default project already has the Drums pattern open.
  await page.keyboard.press("F7");
  const canvas = page.getByTestId("piano-canvas");
  await expect(canvas).toBeVisible();
  const geo = await pianoGeo(page);

  // The keyboard column docks left of the grid, the bar ruler above
  // it — their sizes come from the same data attributes.
  const scroll = page.getByTestId("piano-scroll");
  const keys = page.getByTestId("piano-keys");
  const ruler = page.getByTestId("piano-ruler");
  await expect(keys).toBeVisible();
  await expect(ruler).toBeVisible();
  const scrollBox = await scroll.boundingBox();
  const keysBox = await keys.boundingBox();
  const rulerBox = await ruler.boundingBox();
  expect(scrollBox, "piano scroll area has a bounding box").not.toBeNull();
  expect(keysBox, "piano key column has a bounding box").not.toBeNull();
  expect(rulerBox, "piano ruler has a bounding box").not.toBeNull();
  expect(Math.round(keysBox!.width)).toBe(geo.keyColW);
  expect(Math.round(rulerBox!.height)).toBe(geo.rulerH);
  // The key column's right edge meets the grid's left edge; the
  // ruler's bottom edge meets the grid's top edge.
  expect(Math.round(keysBox!.x + keysBox!.width)).toBe(
    Math.round(scrollBox!.x),
  );
  expect(Math.round(rulerBox!.y + rulerBox!.height)).toBe(
    Math.round(scrollBox!.y),
  );

  // The roll opens scrolled to C4 — its key sits mid-column. Clicking
  // it auditions through `audition_note`: a runtime preview only, so
  // the pattern below must still hold exactly the drawn note.
  const scrollTop0 = await scroll.evaluate((el) => el.scrollTop);
  await page.mouse.click(
    keysBox!.x + geo.keyColW / 2,
    keysBox!.y + geo.canvasY(60) - scrollTop0,
  );
  await expect(page.getByTestId("piano-error")).toHaveCount(0);

  // The roll opens scrolled to C4; scroll the grid (what the wheel
  // would do) so the snare row sits inside the viewport.
  await scroll.evaluate((el, y) => {
    el.scrollTop = Math.max(0, y - el.clientHeight / 2);
  }, geo.canvasY(SNARE));

  // Draw with the real mouse: down+up with no move is "draw a note
  // here". The click lands at tick 1020, a hair into step 4 — far
  // from tick 1080, where the 1/16 snap would round up to step 5.
  const box = await canvas.boundingBox();
  expect(box, "piano canvas has a bounding box").not.toBeNull();
  await page.mouse.click(
    box!.x + geo.canvasX(geo.tick + 60),
    box!.y + geo.canvasY(SNARE),
  );

  // The mirror's hidden note list reports the drawn note.
  const drawn = page
    .getByTestId("piano-notes")
    .locator(`li[data-key="${SNARE}"][data-start="${geo.tick}"]`);
  await expect(drawn).toHaveCount(1);
  await expect(drawn).toHaveAttribute("data-len", "240");

  // F6 back to Steps: the same note lights the snare row's cell 4
  // (the cell announces it as "step 5"; the testid index is 0-based).
  await page.keyboard.press("F6");
  await expect(page.getByTestId("step-grid")).toBeVisible();
  await expect(page.getByTestId(`step-${SNARE}-${STEP}`)).toHaveAttribute(
    "aria-pressed",
    "true",
  );

  // Engine truth: the one pattern holds exactly the drawn note.
  const ctx = (await engine(page, { query: "get_context", args: {} })) as {
    project: { patterns: Record<string, unknown> };
  };
  const patternIds = Object.keys(ctx.project.patterns ?? {});
  expect(patternIds).toHaveLength(1);
  const reply = (await engine(page, {
    query: "get_pattern",
    args: { pattern: patternIds[0] },
  })) as { pattern: { notes: Array<{ key: number; start: number }> } };
  const got = reply.pattern.notes.map((n) => `${n.key}:${n.start}`).sort();
  expect(got).toEqual([`${SNARE}:${geo.tick}`]);

  // Leave the shared engine as found — fresh default project — so
  // later specs see their clean slate.
  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} });
});
