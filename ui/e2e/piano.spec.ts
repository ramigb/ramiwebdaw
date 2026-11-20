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

// Canvas geometry from PianoRoll.tsx: 40 px per 240-tick step
// (1/6 px per tick), 16 px rows, key k's row top at (127 − k) × 16.
const PX_PER_TICK = 40 / 240;
const ROW_H = 16;
const SNARE = 38;
const STEP = 4; // 0-based step index → tick 960
const TICK = STEP * 240;

const canvasX = (tick: number) => tick * PX_PER_TICK;
const canvasY = (key: number) => (127 - key) * ROW_H + ROW_H / 2;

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

  // The roll opens scrolled to C4; scroll the grid (what the wheel
  // would do) so the snare row sits inside the viewport.
  const scroll = page.getByTestId("piano-scroll");
  await scroll.evaluate((el, y) => {
    el.scrollTop = Math.max(0, y - el.clientHeight / 2);
  }, canvasY(SNARE));

  // Draw with the real mouse: down+up with no move is "draw a note
  // here". The click lands at tick 1020, a hair into step 4 — far
  // from tick 1080, where the 1/16 snap would round up to step 5.
  const box = await canvas.boundingBox();
  expect(box, "piano canvas has a bounding box").not.toBeNull();
  await page.mouse.click(box!.x + canvasX(TICK + 60), box!.y + canvasY(SNARE));

  // The mirror's hidden note list reports the drawn note.
  const drawn = page
    .getByTestId("piano-notes")
    .locator(`li[data-key="${SNARE}"][data-start="${TICK}"]`);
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
  expect(got).toEqual([`${SNARE}:${TICK}`]);

  // Leave the shared engine as found — fresh default project — so
  // later specs see their clean slate.
  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} });
});
