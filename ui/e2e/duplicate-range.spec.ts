import { expect, test, type Page } from "@playwright/test";
import { TICKS_PER_BAR } from "../src/position";

const WS_URL = process.env.RDAW_E2E_WS_URL ?? "ws://127.0.0.1:8766";

interface EngineFrame {
  id?: number;
  ok?: boolean;
  value?: unknown;
  error?: { message?: string };
}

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
            return;
          }
          if (msg.id !== 1) return;
          clearTimeout(timer);
          ws.close();
          if (msg.ok === true) resolve(msg.value);
          else reject(new Error(msg.error?.message ?? "engine error"));
        };
      }),
    { url: WS_URL, req },
  );
}

interface Ctx {
  project: {
    loop_region: { start: number; end: number } | null;
    tracks: Array<{
      id: string;
      clips: Array<{ id: string; slot?: string; start: number; len: number }>;
    }>;
  };
}

test("first-time user: drag loop over bars 1–2 and duplicate loop range to bars 3–4", async ({
  page,
}) => {
  await page.goto("/");
  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} });
  await page.goto("/");

  const playlist = page.getByTestId("playlist");
  await expect(playlist).toBeVisible();
  const ticksPerPx = Number(await playlist.getAttribute("data-ticks-per-px"));
  expect(ticksPerPx).toBeGreaterThan(0);

  // Drag the ruler over bars 1–2 (ticks 0 .. 2 * TICKS_PER_BAR).
  const ruler = page.getByTestId("playlist-ruler");
  const box = await ruler.boundingBox();
  expect(box).not.toBeNull();
  const xStart = box!.x + 1;
  const xEnd = box!.x + (2 * TICKS_PER_BAR) / ticksPerPx;
  const y = box!.y + box!.height / 2;

  await page.mouse.move(xStart, y);
  await page.mouse.down();
  await page.mouse.move(xEnd, y, { steps: 6 });
  await page.mouse.up();

  // Wait for the loop region and the visible "Duplicate loop range" button.
  await expect(page.getByTestId("playlist-loop")).toBeVisible();
  const dupBtn = page.getByTestId("duplicate-loop-range");
  await expect(dupBtn).toBeVisible();
  await expect(dupBtn).toHaveText(/Duplicate loop range/);

  await dupBtn.click();

  // Verify no error appeared and the default clip at bar 1 was copied to bar 3.
  await expect(page.getByTestId("playlist-error")).toHaveCount(0);
  await expect
    .poll(async () => {
      const ctx = (await engine(page, {
        query: "get_context",
        args: {},
      })) as Ctx;
      return ctx.project.tracks[0]?.clips.map((c) => ({
        start: c.start,
        len: c.len,
        slot: c.slot,
      }));
    })
    .toEqual([
      {
        start: 0,
        len: TICKS_PER_BAR,
        slot: expect.any(String),
      },
      {
        start: 2 * TICKS_PER_BAR,
        len: TICKS_PER_BAR,
        slot: expect.any(String),
      },
    ]);

  // Verify the copy stays linked to the same slot.
  const ctx = (await engine(page, { query: "get_context", args: {} })) as Ctx;
  const clips = ctx.project.tracks[0]!.clips;
  expect(clips[0]!.slot).toBe(clips[1]!.slot);
});
