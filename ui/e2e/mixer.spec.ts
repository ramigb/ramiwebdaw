import { expect, test, type Page } from "@playwright/test";
import { TICKS_PER_STEP } from "../src/position";
import { shot } from "./firstTime.helpers";

// M9-11 story (done-when): raising the Drums track's send to the
// Reverb return in the Mixer (F9) while playing makes the Reverb
// return's peak meter leave the −96 dBFS floor — proven on the live
// headless engine, not the mirror alone. Setup (kick notes into the
// seeded one-bar pattern) goes through the engine ws helper; the
// gestures are real — F9 opens the Mixer, the Play button starts the
// transport, the send slider is pushed by keyboard (a range input
// commits on `change`, the same release a drag ends with). Truth is
// re-read over a second ws connection: get_context's strip.sends for
// the send level; the strip-meter's data-peak-db for the meter.
//
// The headless ws URL must match playwright.config.ts's VITE_RDAW_WS —
// the app's own transport resolves the same value.
const WS_URL = process.env.RDAW_E2E_WS_URL ?? "ws://127.0.0.1:8766";

interface EngineFrame {
  id?: number;
  ok?: boolean;
  value?: unknown;
  error?: { message?: string };
}

/** One request → one reply over a fresh WebSocket opened inside the
 * page, same frame shape WsTransport sends ({id, cmd|query, args}). */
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

/** get_context → the pieces this story needs (untrusted data — every
 * field is read defensively). */
interface CtxReply {
  project: {
    tracks?: {
      id?: string;
      name?: string;
      strip?: { sends?: Record<string, number> };
    }[];
    returns?: { id?: string; name?: string }[];
    patterns?: Record<string, unknown>;
  };
}

test("reverb send moves the Reverb return meter", async ({ page }) => {
  test.setTimeout(60_000);
  await page.goto("/");

  // All specs share the run's one headless server: close any tx a
  // crashed turn left open and reset to the default project.
  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} });
  await page.goto("/");
  await expect(page.getByTestId("playlist")).toBeVisible();

  try {
    // Setup over the ws helper: the seeded project already ships the
    // "Drums" kit track, a one-bar pattern clipped at tick 0 and the
    // stock "Reverb" return — only the kicks are missing.
    const ctx0 = (await engine(page, {
      query: "get_context",
      args: {},
    })) as CtxReply;
    const trackId = ctx0.project.tracks?.[0]?.id;
    const reverbId = ctx0.project.returns?.find((r) => r.name === "Reverb")?.id;
    const patternId = Object.keys(ctx0.project.patterns ?? {})[0];
    expect(trackId, "seeded project has a Drums track").toBeTruthy();
    expect(reverbId, 'seeded project has a "Reverb" return').toBeTruthy();
    expect(patternId, "seeded project has a pattern").toBeTruthy();

    // Four-on-the-floor kicks (pad key 36) — a steady signal for the
    // send and its reverb tail to meter.
    await engine(page, {
      cmd: "add_notes",
      args: {
        pattern: patternId,
        notes: [0, 4, 8, 12].map((step) => ({
          key: 36,
          start: step * TICKS_PER_STEP,
          len: TICKS_PER_STEP,
        })),
      },
    });

    // IN THE UI: F9 opens the Mixer; the track and return strips
    // render from the mirror.
    await page.keyboard.press("F9");
    await expect(page.getByTestId("mixer")).toBeVisible();
    await expect(page.getByTestId(`strip-${trackId}`)).toBeVisible();
    const send = page.getByTestId(`send-${trackId}-${reverbId}`);
    await expect(send).toBeVisible();
    const meter = page.getByTestId(`strip-meter-${reverbId}`);
    const peakDb = async () =>
      Number((await meter.getAttribute("data-peak-db")) ?? "-96");

    // IN THE UI: press Play — strips poll get_meters only while the
    // transport runs. Loop bar 1 too: the seeded clip is one bar, and
    // the kicks must keep sounding through the send raise below.
    await page.getByRole("button", { name: "Play", exact: true }).click();
    await expect(page.getByRole("button", { name: "Stop" })).toBeVisible();
    const loop = page.getByRole("button", { name: "Loop" });
    await loop.click();
    await expect(loop).toHaveAttribute("aria-pressed", "true");

    // Control: with the send off the Reverb bus gets no signal, so its
    // meter must stay on the −96 dBFS floor through ~1 s of playback —
    // the movement below is then caused by the send, not the beat.
    for (let i = 0; i < 7; i++) {
      expect(
        await peakDb(),
        "Reverb meter moved while its send was still off",
      ).toBeLessThanOrEqual(-96);
      await page.waitForTimeout(150);
    }

    // IN THE UI: raise the track's send to Reverb. End on a focused
    // range input sets its max and fires `change` — the release a drag
    // ends with — so exactly one set_send commits.
    await send.press("End");

    // Truth over the wire: the send now reads the committed level
    // (anything above the −120 "off" floor).
    const ctx1 = (await engine(page, {
      query: "get_context",
      args: {},
    })) as CtxReply;
    const level = ctx1.project.tracks?.find((t) => t.id === trackId)?.strip
      ?.sends?.[reverbId!];
    expect(
      level,
      `send level on the wire: ${JSON.stringify(ctx1.project.tracks)}`,
    ).toBeGreaterThan(-120);

    // The Reverb return meter leaves the floor within a few seconds of
    // playback — the send feeds the return's wet reverb.
    await expect.poll(peakDb, { timeout: 15_000 }).toBeGreaterThan(-96);

    // IN THE UI: stop playback before handing the engine back.
    await page.getByRole("button", { name: "Stop" }).click();
    await expect(
      page.getByRole("button", { name: "Play", exact: true }),
    ).toBeVisible();
  } finally {
    // Leave the shared engine as found — stopped, fresh default
    // project — so later specs see their clean slate.
    await engine(page, { cmd: "stop", args: {} }).catch(() => {});
    await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
    await engine(page, { cmd: "new_project", args: {} }).catch(() => {});
  }
});

// M14.5 "readable strips" (C-312): at 1280×720 every strip's FX slot
// shows its full kind name (the four slot controls moved to their own
// row), the track strip lists one labelled slider per return inside
// the strip's bounds, and the meter's dB tick labels never overlap.
// All layout — the project is the seeded default (Drums kit, Reverb +
// Delay returns each carrying their effect, Limiter on master).
test("mixer strips are readable: full FX names, every send, spaced meter ticks", async ({
  page,
}) => {
  test.setTimeout(60_000);
  await page.goto("/");
  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} });
  await page.goto("/");
  await expect(page.getByTestId("playlist")).toBeVisible();

  try {
    const ctx = (await engine(page, {
      query: "get_context",
      args: {},
    })) as CtxReply;
    const drums =
      ctx.project.tracks?.find((t) => t.name === "Drums") ??
      ctx.project.tracks?.[0];
    const returns = (ctx.project.returns ?? []).flatMap((r) =>
      typeof r.id === "string" ? [{ id: r.id, name: r.name ?? r.id }] : [],
    );
    expect(drums?.id, "seeded project has a Drums track").toBeTruthy();
    expect(
      returns.length,
      "seeded project has the default returns",
    ).toBeGreaterThanOrEqual(2);

    await page.keyboard.press("F9");
    await expect(page.getByTestId("mixer")).toBeVisible();
    const drumsStrip = page.getByTestId(`strip-${drums!.id}`);
    await expect(drumsStrip).toBeVisible();
    const stripBox = await drumsStrip.boundingBox();
    expect(stripBox).toBeTruthy();

    // Every FX slot shows its full kind name — once list_effect_kinds
    // lands the master strip reads "Limiter", not the raw kind id.
    await expect(page.getByTestId("strip-master")).toContainText("Limiter");
    const known = new Set(["EQ", "Reverb", "Delay", "Compressor", "Limiter"]);
    const fxNames = page.locator(".mixer .fx-name");
    const fxCount = await fxNames.count();
    expect(fxCount).toBeGreaterThanOrEqual(3);
    for (let i = 0; i < fxCount; i++) {
      const el = fxNames.nth(i);
      const text = (await el.textContent())?.trim() ?? "";
      expect(known.has(text), `fx-name shows a full kind name: "${text}"`).toBe(
        true,
      );
      const clipped = await el.evaluate((e) => e.scrollWidth > e.clientWidth);
      expect(clipped, `fx-name "${text}" is truncated`).toBe(false);
      expect(
        await el.getAttribute("title"),
        `fx-name "${text}" tooltip carries the name`,
      ).toContain(text);
    }

    // One labelled send slider per return — each fully inside the
    // strip and inside the viewport (not clipped by the sends row).
    expect(await drumsStrip.locator(".strip-send").count()).toBe(
      returns.length,
    );
    const sendsListBox = await drumsStrip
      .locator(".strip-sends-list")
      .boundingBox();
    expect(sendsListBox).toBeTruthy();
    const viewport = page.viewportSize()!;
    for (const r of returns) {
      const send = page.getByTestId(`send-${drums!.id}-${r.id}`);
      await expect(send).toBeVisible();
      const box = await send.boundingBox();
      expect(box, `send to "${r.name}" has a box`).toBeTruthy();
      const insideList =
        box!.x >= sendsListBox!.x - 1 &&
        box!.x + box!.width <= sendsListBox!.x + sendsListBox!.width + 1 &&
        box!.y >= sendsListBox!.y - 1 &&
        box!.y + box!.height <= sendsListBox!.y + sendsListBox!.height + 1;
      expect(
        insideList,
        `send to "${r.name}" clipped by the sends row: ${JSON.stringify(box)} vs ${JSON.stringify(sendsListBox)}`,
      ).toBe(true);
      const insideStrip =
        box!.x >= stripBox!.x &&
        box!.x + box!.width <= stripBox!.x + stripBox!.width &&
        box!.y >= stripBox!.y &&
        box!.y + box!.height <= stripBox!.y + stripBox!.height;
      expect(
        insideStrip,
        `send to "${r.name}" clipped by the strip: ${JSON.stringify(box)} vs ${JSON.stringify(stripBox)}`,
      ).toBe(true);
      const insideViewport =
        box!.x >= 0 &&
        box!.y >= 0 &&
        box!.x + box!.width <= viewport.width &&
        box!.y + box!.height <= viewport.height;
      expect(
        insideViewport,
        `send to "${r.name}" outside the viewport: ${JSON.stringify(box)}`,
      ).toBe(true);
    }

    // Meter dB ticks on the strip sit beside the bars in one column;
    // their vertical intervals must be pairwise disjoint.
    const ticks = drumsStrip.locator(".meter-tick");
    const tickCount = await ticks.count();
    expect(tickCount).toBeGreaterThanOrEqual(3);
    const boxes: { y: number; h: number }[] = [];
    for (let i = 0; i < tickCount; i++) {
      const b = await ticks.nth(i).boundingBox();
      expect(b, `meter tick ${i} has a box`).toBeTruthy();
      boxes.push({ y: b!.y, h: b!.height });
    }
    for (let i = 0; i < tickCount; i++) {
      for (let j = i + 1; j < tickCount; j++) {
        const overlap =
          Math.min(boxes[i].y + boxes[i].h, boxes[j].y + boxes[j].h) -
          Math.max(boxes[i].y, boxes[j].y);
        expect(
          overlap <= 0,
          `meter ticks ${i} and ${j} overlap by ${overlap.toFixed(1)} px: ${JSON.stringify(boxes)}`,
        ).toBe(true);
      }
    }

    await shot(page, "mixer-readable");
  } finally {
    await engine(page, { cmd: "stop", args: {} }).catch(() => {});
    await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
    await engine(page, { cmd: "new_project", args: {} }).catch(() => {});
  }
});
