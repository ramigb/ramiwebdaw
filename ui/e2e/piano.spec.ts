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
const WS_URL = process.env.RDAW_E2E_WS_URL ?? "ws://127.0.0.1:8766";

/** Screenshot drop for this milestone: ui/test-results/screens/M4/. */
const M4_SCREEN_DIR = "test-results/screens/M4";

async function shotM4(page: Page, name: string): Promise<void> {
  await page.screenshot({ path: `${M4_SCREEN_DIR}/${name}.png` });
}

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

  // The real mouse wheel over the key column scrolls the keys (and
  // the grid with them).
  await page.mouse.move(keysBox!.x + geo.keyColW / 2, keysBox!.y + 40);
  await page.mouse.wheel(0, 200);
  await expect
    .poll(() => scroll.evaluate((el) => el.scrollTop))
    .toBeGreaterThan(scrollTop0);
  expect(await keys.evaluate((el) => el.scrollTop)).toBe(
    await scroll.evaluate((el) => el.scrollTop),
  );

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

test("right-drag erases notes in piano and steps as one gesture each", async ({
  page,
}) => {
  const KICK = 36;
  await page.goto("/");
  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} });
  await page.goto("/");

  const ctx = (await engine(page, { query: "get_context", args: {} })) as {
    project: { patterns: Record<string, unknown> };
  };
  const patternId = Object.keys(ctx.project.patterns ?? {})[0];
  expect(patternId, "default project has a pattern").toBeTruthy();
  const seedNotes = [
    { key: SNARE, start: 0, len: 240 },
    { key: KICK, start: 0, len: 240 },
  ];
  await engine(page, {
    cmd: "add_notes",
    args: { pattern: patternId, notes: seedNotes },
  });
  const histCount = async (): Promise<number> => {
    const r = (await engine(page, {
      cmd: "list_history",
      args: { limit: 200 },
    })) as { entries: unknown[] };
    return r.entries.length;
  };
  let history = await histCount();

  await page.keyboard.press("F7");
  const canvas = page.getByTestId("piano-canvas");
  await expect(canvas).toBeVisible();
  const geo = await pianoGeo(page);
  await expect(page.getByTestId("piano-notes").locator("li")).toHaveCount(2);
  const scroll = page.getByTestId("piano-scroll");
  await scroll.evaluate((el, y) => {
    el.scrollTop = Math.max(0, y - el.clientHeight / 2);
  }, geo.canvasY(37));
  const box = await canvas.boundingBox();
  expect(box, "piano canvas has a bounding box").not.toBeNull();
  const x = box!.x + geo.canvasX(geo.stepTicks / 2);
  const snareY = box!.y + geo.canvasY(SNARE);
  const kickY = box!.y + geo.canvasY(KICK);
  await page.mouse.move(x, snareY);
  await page.mouse.down({ button: "right" });
  for (const f of [0.25, 0.5, 0.75]) {
    await page.mouse.move(x, snareY + (kickY - snareY) * f);
  }
  expect(await histCount()).toBe(history);
  await page.mouse.move(x, kickY);
  await page.mouse.up({ button: "right" });
  await expect(page.getByTestId("piano-notes").locator("li")).toHaveCount(0);
  history += 1;
  expect(await histCount()).toBe(history);
  const afterPiano = (await engine(page, {
    query: "get_pattern",
    args: { pattern: patternId },
  })) as { pattern: { notes: unknown[] } };
  expect(afterPiano.pattern.notes).toHaveLength(0);

  await engine(page, {
    cmd: "add_notes",
    args: { pattern: patternId, notes: seedNotes },
  });
  history += 1;
  await page.keyboard.press("F6");
  await expect(page.getByTestId("step-grid")).toBeVisible();
  const snareCell = page.getByTestId(`step-${SNARE}-0`);
  const kickCell = page.getByTestId(`step-${KICK}-0`);
  await expect(snareCell).toHaveAttribute("aria-pressed", "true");
  await expect(kickCell).toHaveAttribute("aria-pressed", "true");
  await snareCell.scrollIntoViewIfNeeded();
  await kickCell.scrollIntoViewIfNeeded();
  const snareBox = await snareCell.boundingBox();
  const kickBox = await kickCell.boundingBox();
  expect(snareBox, "snare cell has a bounding box").not.toBeNull();
  expect(kickBox, "kick cell has a bounding box").not.toBeNull();
  const sx = snareBox!.x + snareBox!.width / 2;
  const sy = snareBox!.y + snareBox!.height / 2;
  const kx = kickBox!.x + kickBox!.width / 2;
  const ky = kickBox!.y + kickBox!.height / 2;
  await page.mouse.move(sx, sy);
  await page.mouse.down({ button: "right" });
  for (const f of [0.25, 0.5, 0.75]) {
    await page.mouse.move(sx + (kx - sx) * f, sy + (ky - sy) * f);
  }
  expect(await histCount()).toBe(history);
  await page.mouse.move(kx, ky);
  await page.mouse.up({ button: "right" });
  await expect(snareCell).toHaveAttribute("aria-pressed", "false");
  await expect(kickCell).toHaveAttribute("aria-pressed", "false");
  history += 1;
  expect(await histCount()).toBe(history);
  const afterSteps = (await engine(page, {
    query: "get_pattern",
    args: { pattern: patternId },
  })) as { pattern: { notes: unknown[] } };
  expect(afterSteps.pattern.notes).toHaveLength(0);

  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} });
});

// The M4 drag + instrument story against the live engine (C-111):
// add a Basic Synth through the Browser, draw a note in its Piano
// pattern, drag it with real mouse steps to another key and another
// step, then move a synth slider. Every gesture is exactly ONE
// command — one undo-history entry each, and none mid-gesture —
// proven by `list_history`, `get_pattern` and `get_context` read back
// over a second ws connection (the UI mirror is not proof alone).
test("piano drag and synth slider reach the engine", async ({ page }) => {
  await page.goto("/");

  // All specs share the run's one headless server: close any tx a
  // crashed turn left open, reset to the default project, and reload
  // so the mirror re-reads it.
  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} });
  await page.goto("/");

  // Product rule, checked live: one gesture commits exactly ONE
  // command → one undo-history entry (counted as playlist.spec.ts does).
  const histCount = async (): Promise<number> => {
    const r = (await engine(page, {
      cmd: "list_history",
      args: { limit: 200 },
    })) as { entries: unknown[] };
    return r.entries.length;
  };
  let history = await histCount();

  // A Basic Synth from the Browser lands ready to play and focused:
  // the Instrument strip shows its params, Piano opens its pattern.
  // The add is one tx of three commands — three history entries.
  await expect(
    page.getByTestId("browser-instrument-synth_basic"),
  ).toBeVisible();
  await page.getByTestId("browser-instrument-synth_basic").click();
  await expect(page.getByTestId("instrument-track")).toHaveText("Synth");
  const cutoff = page.getByTestId("param-cutoff_hz");
  await expect(cutoff).toBeVisible();
  history += 3; // add_track + create_pattern + add_pattern_clip (one tx)
  expect(await histCount()).toBe(history);

  // F7 → Piano on the focused track's (empty) pattern.
  await page.keyboard.press("F7");
  const canvas = page.getByTestId("piano-canvas");
  await expect(canvas).toBeVisible();
  const geo = await pianoGeo(page);

  const DRAW_KEY = 60;
  const DRAW_TICK = 2 * geo.stepTicks; // step 2
  const MOVE_KEY = 64;
  const MOVE_TICK = 5 * geo.stepTicks; // step 5

  // The roll opens scrolled to C4; center the row like the wheel
  // would so the draw and the drag both sit inside the viewport.
  const scroll = page.getByTestId("piano-scroll");
  await scroll.evaluate((el, y) => {
    el.scrollTop = Math.max(0, y - el.clientHeight / 2);
  }, geo.canvasY(DRAW_KEY));

  // Draw with the real mouse: down+up with no move writes the note —
  // one add_notes. Click a hair into the step so the 1/16 snap lands
  // on DRAW_TICK.
  const box = await canvas.boundingBox();
  expect(box, "piano canvas has a bounding box").not.toBeNull();
  await page.mouse.click(
    box!.x + geo.canvasX(DRAW_TICK + geo.stepTicks / 4),
    box!.y + geo.canvasY(DRAW_KEY),
  );
  const drawn = page
    .getByTestId("piano-notes")
    .locator(`li[data-key="${DRAW_KEY}"][data-start="${DRAW_TICK}"]`);
  await expect(drawn).toHaveCount(1);
  await expect(drawn).toHaveAttribute("data-len", "240");
  const noteId = await drawn.getAttribute("data-id");
  expect(noteId, "drawn note has an id").toBeTruthy();
  history += 1; // add_notes
  expect(await histCount()).toBe(history);

  // Drag the note's body three steps right (+720 ticks) and four keys
  // up in real mouse steps. The whole move is a local preview — no
  // commit until release — then exactly ONE update_notes.
  const noteX = box!.x + geo.canvasX(DRAW_TICK + geo.stepTicks / 2);
  const noteY = box!.y + geo.canvasY(DRAW_KEY);
  const targetX = box!.x + geo.canvasX(MOVE_TICK + geo.stepTicks / 2);
  const targetY = box!.y + geo.canvasY(MOVE_KEY);
  await page.mouse.move(noteX, noteY);
  await page.mouse.down();
  for (const f of [0.25, 0.5, 0.75]) {
    await page.mouse.move(
      noteX + (targetX - noteX) * f,
      noteY + (targetY - noteY) * f,
    );
  }
  // Mid-drag: preview only — the undo history must not have grown.
  expect(await histCount()).toBe(history);
  await page.mouse.move(targetX, targetY);
  await page.mouse.up();

  // The mirror shows the same note id at its new place — nothing else.
  const noteRows = page.getByTestId("piano-notes").locator("li");
  await expect(noteRows).toHaveCount(1);
  await expect(noteRows.first()).toHaveAttribute("data-id", noteId!);
  await expect(noteRows.first()).toHaveAttribute("data-key", String(MOVE_KEY));
  await expect(noteRows.first()).toHaveAttribute(
    "data-start",
    String(MOVE_TICK),
  );
  await expect(noteRows.first()).toHaveAttribute("data-len", "240");
  history += 1; // update_notes
  expect(await histCount()).toBe(history);
  await shotM4(page, "piano-note-dragged");

  // Engine truth: the Synth track's pattern holds exactly the moved
  // note — same id, new key and start, nothing else.
  const getCtx = () =>
    engine(page, { query: "get_context", args: { full: true } }) as Promise<{
      project: {
        tracks: {
          id: string;
          kind?: {
            instrument?: {
              type?: string;
              params?: Record<string, number>;
            };
          };
        }[];
        slots: Record<
          string,
          { track?: string; variants?: string[]; active?: number }
        >;
      };
    }>;
  const ctx = await getCtx();
  const synth = ctx.project.tracks.find(
    (t) => t.kind?.instrument?.type === "synth",
  );
  expect(synth, "a synth track in get_context").toBeTruthy();
  const slot = Object.values(ctx.project.slots ?? {}).find(
    (s) => s.track === synth!.id,
  );
  const patternId = slot?.variants?.[slot.active ?? 0];
  expect(typeof patternId).toBe("string");
  const reply = (await engine(page, {
    query: "get_pattern",
    args: { pattern: patternId },
  })) as {
    pattern: {
      notes: { id: string; key: number; start: number; len: number }[];
    };
  };
  expect(
    reply.pattern.notes.map((n) => `${n.id}:${n.key}:${n.start}:${n.len}`),
  ).toEqual([`${noteId}:${MOVE_KEY}:${MOVE_TICK}:240`]);

  // The cutoff slider is the synth's visible param control: a pointer
  // drag previews on input and commits ONE set_instrument_param on
  // release — the readout then shows the engine's materialized value.
  await cutoff.scrollIntoViewIfNeeded();
  const sb = await cutoff.boundingBox();
  expect(sb, "cutoff slider has a bounding box").not.toBeNull();
  const before = Number(await cutoff.inputValue());
  await page.mouse.move(sb!.x + sb!.width * 0.6, sb!.y + sb!.height / 2);
  await page.mouse.down();
  await page.mouse.move(sb!.x + sb!.width * 0.8, sb!.y + sb!.height / 2, {
    steps: 4,
  });
  await page.mouse.up();
  history += 1; // set_instrument_param
  expect(await histCount()).toBe(history);
  // After release + the mirror's refresh the input shows the engine
  // value again (a brief snap-back while the dispatch lands is fine).
  await expect
    .poll(async () => Number(await cutoff.inputValue()))
    .not.toBe(before);
  const shown = Number(await cutoff.inputValue());
  const ctx2 = await getCtx();
  const engineCutoff = ctx2.project.tracks.find((t) => t.id === synth!.id)
    ?.kind?.instrument?.params?.cutoff_hz;
  expect(engineCutoff).toBeCloseTo(shown, 9);
  await shotM4(page, "synth-cutoff-slider");

  // Leave the shared engine as found — fresh default project — so
  // later specs see their clean slate.
  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} });
});
