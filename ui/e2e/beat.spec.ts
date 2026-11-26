import { expect, test, type Page } from "@playwright/test";

// The beat story against the live engine: click a basic beat into the
// default project's step grid (kick 1/5/9/13, snare 5/13, closed hat on
// every odd step), press Space, watch the playhead move, then read the
// core's `get_pattern` back over a second ws connection and check it
// holds exactly the clicked notes (start = step × 240 ticks).
//
// The headless ws URL must match playwright.config.ts's VITE_RDAW_WS —
// the app's own transport resolves the same value.
const WS_URL = process.env.RDAW_E2E_WS_URL ?? "ws://127.0.0.1:8766";
const STEP_TICKS = 240;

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

test("click a basic beat → play → get_pattern matches", async ({ page }) => {
  await page.goto("/");

  // All specs share the run's one headless server: reset to the default
  // project so leftovers from other stories can't leak in, then reload
  // so the mirror re-reads it.
  await engine(page, { cmd: "new_project", args: {} });
  await page.goto("/");

  // A fresh project opens on the Playlist home view — the core's
  // default `show` view. F6 takes the user to Steps.
  await expect(page.getByTestId("playlist")).toBeVisible();
  await page.keyboard.press("F6");

  const grid = page.getByTestId("step-grid");
  await expect(grid).toBeVisible();

  // Pad keys come from the rendered rows (their data-testids), not from
  // the kit's constants — find each row by its pad label.
  const rowKey = async (label: string): Promise<number> => {
    const row = grid.locator(".step-row").filter({
      has: page.getByText(label, { exact: true }),
    });
    await expect(row).toHaveCount(1);
    const testid = await row.getAttribute("data-testid");
    const match = /^step-row-(\d+)$/.exec(testid ?? "");
    expect(match, `row for "${label}"`).not.toBeNull();
    return Number(match![1]);
  };
  const kick = await rowKey("kick");
  const snare = await rowKey("snare");
  const hat = await rowKey("hat_closed");

  // Steps here are the 1-based numbers the cells announce ("step 1"…);
  // the cell index in the testid is step − 1.
  const beat: Array<[number, number]> = [
    // kick four-on-the-floor: steps 1, 5, 9, 13
    ...[1, 5, 9, 13].map((s): [number, number] => [kick, s - 1]),
    // snare backbeat: steps 5, 13
    ...[5, 13].map((s): [number, number] => [snare, s - 1]),
    // closed hat on every odd step: 1, 3, …, 15 — the 8th-note grid
    ...[1, 3, 5, 7, 9, 11, 13, 15].map((s): [number, number] => [hat, s - 1]),
  ];

  for (const [key, step] of beat) {
    const cell = page.getByTestId(`step-${key}-${step}`);
    await cell.click();
    await expect(cell).toHaveAttribute("aria-pressed", "true");
  }

  // Space toggles play/stop — but not while a button has focus (it would
  // natively re-activate and re-toggle that cell), so focus the
  // sequencer container first, exactly like the app's F6 does.
  const position = page.getByTestId("position");
  const before = await position.textContent();
  await page.getByTestId("step-sequencer").focus();
  await page.keyboard.press(" ");
  await expect(page.getByRole("button", { name: "Stop" })).toBeVisible();
  await expect
    .poll(() => position.textContent(), { timeout: 5_000 })
    .not.toBe(before);

  // The core, asked directly over its own ws protocol, must hold exactly
  // the clicked cells — no more, no fewer.
  const ctx = (await engine(page, { query: "get_context", args: {} })) as {
    project: { patterns: Record<string, unknown> };
  };
  const patternIds = Object.keys(ctx.project.patterns ?? {});
  expect(patternIds).toHaveLength(1);
  const reply = (await engine(page, {
    query: "get_pattern",
    args: { pattern: patternIds[0] },
  })) as { pattern: { notes: Array<{ key: number; start: number }> } };

  const want = beat.map(([key, step]) => `${key}:${step * STEP_TICKS}`).sort();
  const got = reply.pattern.notes.map((n) => `${n.key}:${n.start}`).sort();
  expect(got).toEqual(want);

  await page.getByRole("button", { name: "Stop" }).click();
  await expect(page.getByRole("button", { name: "Play", exact: true })).toBeVisible();

  // Leave the shared engine as found — fresh default project, empty undo
  // stack, playhead back at 0 — so later specs see their clean slate.
  await engine(page, { cmd: "new_project", args: {} });
});
