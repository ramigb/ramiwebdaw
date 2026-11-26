import { expect, type Locator, type Page } from "@playwright/test";
import { findUnlabeledIconButtons } from "../src/test/iconButtonScan";

// Shared helpers for the M14.5 first-time-user stories
// (ui/e2e/first-time.spec.ts now, the stories 3+4 spec later). The
// engine() ws helper is the same one beat.spec.ts and the other specs
// carry inline; shot() files every view/menu a story opens for review;
// the three expect* helpers encode the §4.11 rules a first-time user
// relies on (no raw tool errors, no clipped menus, no unlabeled icon
// buttons); cleanup() leaves the shared headless as found.
//
// The headless ws URL must match playwright.config.ts's VITE_RDAW_WS —
// the app's own transport resolves the same value.
export const WS_URL =
  process.env.RDAW_E2E_WS_URL ?? "ws://127.0.0.1:8766";

/** Screenshot drop for the milestone's review: ui/test-results/screens/M14.5/. */
export const SCREEN_DIR = "test-results/screens/M14.5";

interface EngineFrame {
  id?: number;
  ok?: boolean;
  value?: unknown;
  error?: { message?: string };
}

/**
 * One request → one reply over a fresh WebSocket opened inside the page,
 * using the same frame shape WsTransport sends ({id, cmd|query, args}).
 * First-time stories use it ONLY to read truth (get_context,
 * get_pattern, get_meters) and for cleanup — never to change project
 * state the way a user couldn't.
 */
export function engine(
  page: Page,
  req: {
    cmd?: string;
    query?: string;
    args: Record<string, unknown>;
    /** Dispatch origin — `"agent"` marks the op as the peer's agent's
     * (list_peers → recent_edits labels it "…'s agent"). */
    origin?: string;
  },
  url: string = WS_URL,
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
    { url, req },
  );
}

/**
 * Full-page screenshot for the "screenshots of every view and menu
 * reviewed" done-when. Playwright creates the parent directories of a
 * screenshot path itself, so `name` is just the file stem.
 */
export async function shot(page: Page, name: string): Promise<void> {
  await page.screenshot({ path: `${SCREEN_DIR}/${name}.png` });
}

/**
 * §4.11: tool-shaped errors (command names, ids, JSON, codes) never
 * appear in the UI. Fails when the page's visible text matches the raw
 * error shapes a rejected engine call would leak. Call after every
 * story step.
 */
export async function expectNoRawError(page: Page): Promise<void> {
  const text = await page.evaluate(() => document.body.innerText);
  const m =
    /invalid_args|unknown_command|not_found|tx_open|\{"code"|Error:/.exec(text);
  expect(
    m,
    `raw tool/JSON error visible on the page ("${m?.[0]}"): ${JSON.stringify(
      text.slice(Math.max(0, (m?.index ?? 0) - 80), (m?.index ?? 0) + 120),
    )}`,
  ).toBeNull();
}

/**
 * §4.11/M14.5: menus and popovers must not be clipped by a docked panel
 * (portal + position: fixed). Fails when `menu`'s bounding box isn't
 * fully inside the viewport, or when document.elementFromPoint at its
 * center returns something outside the menu — i.e. it is clipped or
 * covered by a panel. Use on every menu/popover a story opens (and on
 * the docked picker regions a story treats as one).
 */
export async function expectMenuInViewport(
  page: Page,
  menu: Locator,
): Promise<void> {
  const r = await menu.evaluate((el) => {
    const b = el.getBoundingClientRect();
    const cx = b.left + b.width / 2;
    const cy = b.top + b.height / 2;
    const hit = document.elementFromPoint(cx, cy);
    return {
      box: { x: b.x, y: b.y, w: b.width, h: b.height },
      vw: window.innerWidth,
      vh: window.innerHeight,
      inside: hit !== null && (hit === el || el.contains(hit)),
      hit: hit === null ? "nothing" : hit.tagName.toLowerCase() + ":" + String(hit.textContent).slice(0, 50) + ":" + String(hit.className),
    };
  });
  const inView =
    r.box.x >= 0 &&
    r.box.y >= 0 &&
    r.box.x + r.box.w <= r.vw &&
    r.box.y + r.box.h <= r.vh;
  expect(
    inView,
    `menu bounding box clipped by the viewport: ${JSON.stringify(r)}`,
  ).toBe(true);
  expect(
    r.inside,
    `menu center is covered by <${r.hit}> — clipped or under a panel: ${JSON.stringify(r)}`,
  ).toBe(true);
}

/**
 * §"every control has a one-sentence tooltip": runs the shared
 * icon-button scan (ui/src/test/iconButtonScan.ts — pure DOM, no test
 * framework imports) inside the page and expects no icon-only button
 * missing aria-label/title. The function source is injected so the
 * page doesn't need the module. Call once per view.
 */
export async function expectIconButtonsLabeled(page: Page): Promise<void> {
  const bad = (await page.evaluate(
    `(${findUnlabeledIconButtons.toString()})(document)`,
  )) as string[];
  expect(bad, "icon-only buttons missing aria-label/title").toEqual([]);
}

/**
 * Leave the shared headless engine as found — transport stopped, no tx
 * dangling, a fresh default project — so the next spec sees its clean
 * slate. Run in finally/afterEach; every step is best-effort.
 */
export async function cleanup(page: Page): Promise<void> {
  await engine(page, { cmd: "stop", args: {} }).catch(() => {});
  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} }).catch(() => {});
}

/**
 * Reset the shared engine to the default project and reload so the
 * mirror re-reads it — the clean slate every story starts from.
 */
export async function freshDefaultProject(page: Page): Promise<void> {
  await page.goto("/");
  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} });
  await page.goto("/");
}

/** Grid geometry lives on the piano canvas as data attributes — read it
 * from the DOM instead of copying PianoRoll.tsx constants (C-113). */
export async function pianoGeo(page: Page) {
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
    canvasX: (tick: number) => (tick * geo.pxPerStep) / geo.stepTicks,
    canvasY: (key: number) => (127 - key) * geo.rowH + geo.rowH / 2,
  };
}

/** `get_context` → the active pattern id on `trackId`'s slot. */
export async function trackPatternId(
  page: Page,
  trackId: string,
): Promise<string> {
  const ctx = (await engine(page, { query: "get_context", args: {} })) as {
    project?: {
      slots?: Record<
        string,
        { track?: string; variants?: string[]; active?: number }
      >;
    };
  };
  for (const slot of Object.values(ctx.project?.slots ?? {})) {
    if (slot?.track !== trackId) continue;
    const pid = Array.isArray(slot.variants)
      ? slot.variants[typeof slot.active === "number" ? slot.active : 0]
      : undefined;
    if (typeof pid === "string") return pid;
  }
  throw new Error(`no pattern slot found for track ${trackId}`);
}
