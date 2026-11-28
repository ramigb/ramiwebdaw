import { expect, test, type Page } from "@playwright/test";

// The M6 explore story against the live engine: make a beat on the
// step grid, dice the clip's slot three times with Shift+D, flip
// alternatives with `]` while playing, mark alternative "2." as the
// keeper and clean the stack down to it, scrub the history strip back
// to the moment right after the beat — the engine keeps playing, now
// the old version — then restore that moment. Every step reads core
// truth back over a second ws connection (get_context, get_pattern,
// get_transport, list_history).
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

// The slices of core replies this story reads — all defensive: the wire
// shape is untrusted, so every field is optional until asserted.
interface NoteReply {
  key: number;
  start: number;
  len: number;
  vel: number;
  detune: number;
}
interface ContextReply {
  previewing?: string | null;
  project: {
    slots?: Record<
      string,
      { variants?: string[]; active?: number; keeper?: number | null }
    >;
    patterns?: Record<string, { name?: string; notes?: NoteReply[] }>;
  };
}
interface TransportReply {
  playing?: boolean;
  playhead_ticks?: number;
  previewing?: string | null;
  pending_switch_ticks?: number | null;
}
interface HistoryReply {
  entries?: Array<{ id?: string }>;
}

const getContext = (page: Page): Promise<ContextReply> =>
  engine(page, {
    query: "get_context",
    args: { full: true },
  }) as Promise<ContextReply>;

const getTransport = (page: Page): Promise<TransportReply> =>
  engine(page, {
    query: "get_transport",
    args: {},
  }) as Promise<TransportReply>;

const getPatternNotes = async (
  page: Page,
  pid: string,
): Promise<NoteReply[]> => {
  const r = (await engine(page, {
    query: "get_pattern",
    args: { pattern: pid },
  })) as { pattern?: { notes?: NoteReply[] } };
  return Array.isArray(r.pattern?.notes) ? r.pattern.notes : [];
};

const listHistory = async (page: Page): Promise<string[]> => {
  const r = (await engine(page, {
    cmd: "list_history",
    args: { limit: 1000 },
  })) as HistoryReply;
  return (r.entries ?? [])
    .map((e) => e.id)
    .filter((id): id is string => typeof id === "string");
};

/** `key:start` — the cell identity, same check the beat story makes. */
const cellSig = (notes: NoteReply[]) =>
  notes.map((n) => `${n.key}:${n.start}`).sort();

/** Every note field — proves "the same notes", not just the same cells. */
const noteSig = (notes: NoteReply[]) =>
  notes.map((n) => `${n.key}:${n.start}:${n.len}:${n.vel}:${n.detune}`).sort();

test("explore beat dice flip keep clean scrub restore", async ({ page }) => {
  test.slow();
  await page.goto("/");

  // All specs share the run's one headless server: reset to the default
  // project so leftovers from other stories can't leak in, then reload
  // so the mirror re-reads it.
  await engine(page, { cmd: "new_project", args: {} });
  await page.goto("/");
  await expect(page.getByTestId("playlist")).toBeVisible();

  // ── 1 · make a beat on the step grid ────────────────────────────────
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

  const beat: Array<[number, number]> = [
    ...[1, 5, 9, 13].map((s): [number, number] => [kick, s - 1]),
    ...[5, 13].map((s): [number, number] => [snare, s - 1]),
    ...[1, 3, 5, 7, 9, 11, 13, 15].map((s): [number, number] => [hat, s - 1]),
  ];
  for (const [key, step] of beat) {
    const cell = page.getByTestId(`step-${key}-${step}`);
    await cell.click();
    await expect(cell).toHaveAttribute("aria-pressed", "true");
  }

  // Core truth: the one pattern holds exactly the clicked cells.
  const ctx1 = await getContext(page);
  const patternIds = Object.keys(ctx1.project.patterns ?? {});
  expect(patternIds).toHaveLength(1);
  const beatPid = patternIds[0];
  const want = beat.map(([key, step]) => `${key}:${step * STEP_TICKS}`).sort();
  const originalBeat = await getPatternNotes(page, beatPid);
  expect(cellSig(originalBeat)).toEqual(want);

  // The moment the scrub must land on: the newest history entry right
  // after the beat — the project as it was at the end of this step.
  const hist1 = await listHistory(page);
  const beatMoment = hist1[0];
  expect(beatMoment, "a history entry for the beat").toBeTruthy();

  // ── 2 · dice ×3 with Shift+D on the selected clip ───────────────────
  await page.keyboard.press("F5");
  const clip = page.locator(".pl-clip");
  await expect(clip).toHaveCount(1);
  await expect(clip).toBeVisible();
  const slotId = await clip.getAttribute("data-slot");
  expect(slotId, "clip data-slot").toBeTruthy();
  const slot = slotId as string;
  const variants = (c: ContextReply) => c.project.slots?.[slot]?.variants;
  const active = (c: ContextReply) => c.project.slots?.[slot]?.active;
  const keeper = (c: ContextReply) => c.project.slots?.[slot]?.keeper;

  // Clicking the clip selects it and focuses the playlist root — the
  // element whose keydown handler turns Shift+D into `dice`.
  await clip.click();
  for (let i = 0; i < 3; i++) {
    await page.keyboard.press("Shift+D");
    await expect
      .poll(() => getContext(page).then(variants), { timeout: 10_000 })
      .toHaveLength(i + 2);
  }
  const rolled = variants(await getContext(page))?.[3];
  expect(rolled).toBeTruthy();
  // Shift+D rolls a surprise move: the roll is named after it and the
  // beat really changed.
  const filledBeat = await getPatternNotes(page, rolled!);
  expect(noteSig(filledBeat)).not.toEqual(noteSig(originalBeat));
  const rolledName = (await getContext(page)).project.patterns?.[rolled!]?.name;
  expect(rolledName).toMatch(/ · (Fill|Busier|Sparser|Groove|Half-time|Remix)$/);

  // Original + 3 rolls, each roll a single history entry, the newest
  // alternative active.
  expect((await getContext(page)).project.slots?.[slot]?.active).toBe(3);
  expect(await listHistory(page)).toHaveLength(hist1.length + 3);

  // ── 3 · play, then `]` flips the stack while playing ────────────────
  // Focus is still the playlist root — Space reaches the app's play
  // toggle, `]` the slot flip.
  await page.keyboard.press(" ");
  await expect(page.getByRole("button", { name: "Stop" })).toBeVisible();
  await expect
    .poll(() => getTransport(page).then((t) => t.playing), { timeout: 10_000 })
    .toBe(true);
  // Press `]` early in a bar — the bar-quantized window below is then
  // at least three quarters of a bar, so the pending-switch polls can't
  // race the landing.
  await expect
    .poll(
      () => getTransport(page).then((t) => (t.playhead_ticks ?? 0) % 3840),
      // Fixed short interval: the default 1 s backoff aliases with the
      // 2 s bar and can miss the window forever.
      { timeout: 10_000, intervals: [100] },
    )
    .toBeLessThan(960);
  const playheadAtFlip = (await getTransport(page)).playhead_ticks ?? 0;
  const activeBeforeFlip = (await getContext(page)).project.slots?.[slot]
    ?.active;
  expect(activeBeforeFlip).toBe(3);

  await page.keyboard.press("]");
  // `]` wraps: the doc records the new active index right away even
  // though the audible switch quantizes to the next bar.
  await expect
    .poll(() => getContext(page).then(active), { timeout: 10_000 })
    .toBe(0);
  // The engine's side of the flip: `pending_switch_ticks` is the queued
  // landing tick — the next multiple of 3840 strictly after the playhead
  // read before the press (no loop is set in this story; a loop would
  // repoint the landing onto its start tick). The engine publishes it
  // once per rendered block, so the first non-null read can lag a block.
  let landTick = -1;
  await expect
    .poll(
      async () => {
        landTick = (await getTransport(page)).pending_switch_ticks ?? -1;
        return landTick;
      },
      { timeout: 10_000 },
    )
    .toBeGreaterThan(0);
  expect(landTick % 3840).toBe(0);
  const barAfterPress = Math.floor(playheadAtFlip / 3840) + 1;
  const playheadAfter = (await getTransport(page)).playhead_ticks ?? 0;
  expect(Math.floor(playheadAfter / 3840)).toBeLessThanOrEqual(barAfterPress);
  expect(landTick).toBe(barAfterPress * 3840);
  // Once the swap lands the pending read clears — and the first playhead
  // that sees it null is already past the landing tick (the e2e can't
  // hear; the tick plus the clear is the audible switch's proof).
  let playheadAtClear = 0;
  await expect
    .poll(
      async () => {
        const t = await getTransport(page);
        playheadAtClear = t.playhead_ticks ?? 0;
        return t.pending_switch_ticks ?? null;
      },
      { timeout: 10_000 },
    )
    .toBeNull();
  expect(playheadAtClear).toBeGreaterThanOrEqual(landTick);

  // Still playing, and the playhead really advanced — the flip cost
  // no pause.
  await expect.poll(() => getTransport(page).then((t) => t.playing)).toBe(true);
  await expect
    .poll(() => getTransport(page).then((t) => t.playhead_ticks), {
      timeout: 10_000,
    })
    .toBeGreaterThan(playheadAtFlip);

  // ── 4 · keep alternative "2." ────────────────────────────────────────
  // The stack badge on the clip docks the popover; row "2." is index 1
  // in the stack (rows are numbered 1-based for the user).
  await clip.locator("[data-stack-badge]").click();
  const popover = page.getByTestId("stack-popover");
  await expect(popover).toBeVisible();
  await popover
    .getByTestId("stack-variant-1")
    .locator("button.stack-flip")
    .click();
  await expect
    .poll(() => getContext(page).then(active), { timeout: 10_000 })
    .toBe(1);
  const keptPid = (await getContext(page)).project.slots?.[slot]?.variants?.[1];
  expect(keptPid, "pattern id of alternative 2").toBeTruthy();
  const keptNotes = noteSig(await getPatternNotes(page, keptPid as string));
  await popover.getByTestId("stack-keep-1").click();
  await expect
    .poll(() => getContext(page).then(keeper), { timeout: 10_000 })
    .toBe(1);

  // ── 5 · clean stack → only the keeper survives ──────────────────────
  await popover.getByTestId("stack-clean").click();
  await expect(popover).not.toBeVisible({ timeout: 10_000 });
  await expect
    .poll(
      () =>
        getContext(page).then((c) => ({
          variants: variants(c),
          active: active(c),
          keeper: keeper(c),
        })),
      { timeout: 10_000 },
    )
    .toEqual({ variants: [keptPid], active: 0, keeper: 0 });
  expect(noteSig(await getPatternNotes(page, keptPid as string))).toEqual(
    keptNotes,
  );

  // ── 6 · scrub history back to the moment right after the beat ────────
  const canvas = page.getByTestId("history-canvas");
  const histNow = await listHistory(page);
  const n = histNow.length;
  const targetIdx = histNow.indexOf(beatMoment);
  expect(targetIdx, "beat moment still in history").toBeGreaterThanOrEqual(0);
  // The strip's own entries must be settled before reading its geometry.
  await expect
    .poll(() => canvas.getAttribute("aria-valuemax"), { timeout: 10_000 })
    .toBe(String(n));
  const box = await canvas.boundingBox();
  expect(box).not.toBeNull();

  // A click on the strip previews the moment under it: moments run
  // oldest→newest left→right, so the target's bucket center is at this
  // fraction of the strip. (The right-edge gutter would preview "now";
  // the arrow-key correction below lands exactly regardless.)
  const frac = (n - 1 - targetIdx + 0.5) / n;
  await canvas.click({
    position: {
      x: Math.max(1, Math.floor(box!.width * frac) - 1),
      y: Math.floor(box!.height / 2),
    },
  });
  await expect(page.getByTestId("preview-banner")).toBeVisible({
    timeout: 10_000,
  });

  // Then the strip's keyboard control steps one moment at a time to land
  // exactly on the beat moment (newest-first index: "now" is −1, the
  // newest moment 0; ArrowLeft walks older, ArrowRight newer). One press
  // at a time: the next keydown reads the mirror's previewing, which only
  // moves after the preview_moment reply + re-query land — pressing
  // faster than that would repeat the same one-step move.
  await canvas.focus();
  for (let guard = 0; guard <= n; guard++) {
    const pv = (await getContext(page)).previewing ?? null;
    if (pv === beatMoment) break;
    const curIdx = pv === null ? -1 : histNow.indexOf(pv);
    expect(
      pv === null || curIdx >= 0,
      `previewed moment ${pv} is in history`,
    ).toBe(true);
    await page.keyboard.press(targetIdx > curIdx ? "ArrowLeft" : "ArrowRight");
    await expect
      .poll(() => getContext(page).then((c) => c.previewing ?? null), {
        timeout: 10_000,
      })
      .not.toBe(pv);
  }
  await expect
    .poll(() => getContext(page).then((c) => c.previewing ?? null), {
      timeout: 10_000,
    })
    .toBe(beatMoment);

  // And the ENGINE was sent that moment's snapshot — get_transport's
  // `previewing` is the bridge's record of the last project send, not
  // the doc's preview flag.
  await expect
    .poll(() => getTransport(page).then((t) => t.previewing ?? null), {
      timeout: 10_000,
    })
    .toBe(beatMoment);

  // While previewing, get_context IS that moment: the slot holds the
  // single original alternative with exactly the step-1 beat notes.
  const pctx = await getContext(page);
  const pvariants = pctx.project.slots?.[slot]?.variants ?? [];
  expect(pvariants).toHaveLength(1);
  const pnotes = pctx.project.patterns?.[pvariants[0]]?.notes ?? [];
  expect(cellSig(pnotes)).toEqual(want);

  // "Hear the old version": the transport keeps rolling and the engine
  // plays the moment's snapshot — render equality of a previewed moment
  // is already proven in crates/headless/tests/history_render.rs, so
  // here the check is that playback is still running and advancing.
  await expect.poll(() => getTransport(page).then((t) => t.playing)).toBe(true);
  const playheadInPreview = (await getTransport(page)).playhead_ticks ?? 0;
  await expect
    .poll(() => getTransport(page).then((t) => t.playhead_ticks), {
      timeout: 10_000,
    })
    .toBeGreaterThan(playheadInPreview);

  // The preview banner explains the read-only state. Entering Steps
  // WHILE previewing still resolves the moment's grid — get_pattern
  // answers from the preview since C-139 — and a step-grid click
  // dispatches nothing (a doc write would end the preview, polled below).
  await expect(page.getByTestId("preview-banner")).toBeVisible();
  await page.keyboard.press("F6");
  await expect(grid).toBeVisible();
  await expect(page.getByTestId("main-view")).toHaveAttribute(
    "data-readonly",
    "true",
  );
  await page.getByTestId(`step-${kick}-0`).click();
  expect(cellSig(await getPatternNotes(page, pvariants[0]))).toEqual(want);
  await expect
    .poll(() => getContext(page).then((c) => c.previewing ?? null))
    .toBe(beatMoment);

  // ── 7 · restore: the old version becomes the live project ───────────
  const histLenBeforeRestore = (await listHistory(page)).length;
  await page.getByTestId("history-restore").click();
  await expect
    .poll(() => getContext(page).then((c) => c.previewing ?? null), {
      timeout: 10_000,
    })
    .toBeNull();
  // The engine is back on the live project too.
  await expect
    .poll(() => getTransport(page).then((t) => t.previewing ?? null), {
      timeout: 10_000,
    })
    .toBeNull();
  const rctx = await getContext(page);
  const rvariants = rctx.project.slots?.[slot]?.variants ?? [];
  // Exactly the step-1 moment: the original pattern id is back on the
  // slot, holding the step-1 beat notes.
  expect(rvariants).toEqual([beatPid]);
  expect(cellSig(await getPatternNotes(page, beatPid))).toEqual(want);
  // History stays append-only: the restore is one new entry on top.
  expect((await listHistory(page)).length).toBeGreaterThan(
    histLenBeforeRestore,
  );

  // Stop playback, then leave the shared engine as found — fresh
  // default project so later specs see their clean slate.
  await page.getByRole("button", { name: "Stop" }).click();
  await expect(
    page.getByRole("button", { name: "Play", exact: true }),
  ).toBeVisible();
  await expect
    .poll(() => getTransport(page).then((t) => t.playing))
    .toBe(false);
  await engine(page, { cmd: "new_project", args: {} });
});
