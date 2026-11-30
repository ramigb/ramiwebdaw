import { expect, test, type Page } from "@playwright/test";

// The M13 story (done-when): "Hum / Beatbox buttons that record N
// bars from the input." Against the shared live headless each button
// dispatches ONE hum_to_notes / beatbox_to_pattern with record_bars —
// the reply is a `job_id` at once (a "capture-<n>" job), the docked
// status line polls `job_status` (~250 ms) and counts the bars while
// the host rolls the transport from the playhead, captures N bars
// from the recording input, transcribes/labels the take and lands
// ONE new active alternative in the track's slot, then restores
// transport + playhead so nothing but the landing remains. A docked
// Stop sends ONE `cancel_job`; transport `stop` cancels the same way.
//
// WSL has no mic: playwright.config.ts installs `target/
// e2e-capture-input.wav` as a fake `Buffer` input (--fake-input),
// replayed from frame 0 on EVERY take, so all stories hear the same
// file — a hero-6-style sung C-major melody for the hum plus a
// synthesized kick/snare/hat groove layered over its first two bars
// for the beatbox. The take itself still records in real time (2 bars
// ≈ 4 s at 120 BPM plus model time), so the status waits are generous.
//
// Truth is re-read over a second ws connection — get_slot /
// get_pattern / get_transport / undo_history / job_status — never the
// UI mirror alone. page.on("websocket") taps the protocol so the
// story can also count the app's own dispatches and read the beatbox
// job result's `labeler`, which the docked status line does not show.
//
// The headless ws URL must match playwright.config.ts's VITE_RDAW_WS —
// the app's own transport resolves the same value.
const WS_URL = process.env.RDAW_E2E_WS_URL ?? "ws://127.0.0.1:8766";
const M13_SCREEN_DIR = "test-results/screens/M13";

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

// ── the protocol tap ───────────────────────────────────────────────
// One entry per ws connection (the app's transport plus every
// helper's): request frames the page sent by id, reply values by id.
interface WireConn {
  sent: Map<number, { cmd?: string; args?: Record<string, unknown> }>;
  replies: Map<number, unknown>;
}

/** Passively mirrors every frame between the page and the headless.
 * `page.on("websocket")` observes without touching the wire — safer
 * than routeWebSocket forwarding around the long-running record_bars
 * take. Ids are per-connection, so sent/replies live on the
 * connection — a helper's id 1 never shadows the app's. */
function tapProtocol(page: Page): WireConn[] {
  const conns: WireConn[] = [];
  page.on("websocket", (ws) => {
    if (ws.url() !== `${WS_URL}/` && ws.url() !== WS_URL) return;
    const conn: WireConn = { sent: new Map(), replies: new Map() };
    conns.push(conn);
    ws.on("framesent", (frame) => {
      try {
        const f = JSON.parse(String(frame.payload)) as {
          id?: unknown;
          cmd?: unknown;
          args?: unknown;
        };
        if (typeof f.id === "number") {
          conn.sent.set(f.id, {
            cmd: typeof f.cmd === "string" ? f.cmd : undefined,
            args:
              typeof f.args === "object" && f.args !== null
                ? (f.args as Record<string, unknown>)
                : undefined,
          });
        }
      } catch {
        // Not a JSON frame — ignore.
      }
    });
    ws.on("framereceived", (frame) => {
      try {
        const f = JSON.parse(String(frame.payload)) as {
          id?: unknown;
          value?: unknown;
        };
        if (typeof f.id === "number") conn.replies.set(f.id, f.value);
      } catch {
        // Not a JSON frame — ignore.
      }
    });
  });
  return conns;
}

/** Every `cmd` the page dispatched and the reply it got (if any). */
const callsTo = (conns: WireConn[], cmd: string) =>
  conns.flatMap((c) =>
    [...c.sent.entries()]
      .filter(([, f]) => f.cmd === cmd)
      .map(([id, f]) => ({ args: f.args, value: c.replies.get(id) })),
  );

// ── untrusted reply slices ─────────────────────────────────────────
interface SlotVariant {
  pattern_id?: string;
  note_count?: number;
  origin?: { type?: string } | null;
}
interface SlotReply {
  active?: number;
  variants?: SlotVariant[];
}
interface TransportReply {
  playing?: boolean;
  playhead_ticks?: number;
}
interface UndoHistory {
  undo?: Array<{ label?: string }>;
}
interface JobStatusReply {
  job_id?: string;
  kind?: string;
  state?: string;
  bars_done?: number;
  bars_total?: number;
  error?: string;
  result?: { pattern_id?: string; hits?: number; labeler?: string };
}
interface CtxClip {
  type?: string;
}
interface Ctx {
  project: {
    tracks?: Array<{ id?: string; clips?: CtxClip[] }>;
    audio?: Record<string, unknown>;
  };
}

const getSlot = (page: Page, slot: string) =>
  engine(page, { query: "get_slot", args: { slot } }) as Promise<SlotReply>;

const getTransport = (page: Page) =>
  engine(page, {
    query: "get_transport",
    args: {},
  }) as Promise<TransportReply>;

const getContext = (page: Page) =>
  engine(page, {
    query: "get_context",
    args: { full: true },
  }) as Promise<Ctx>;

const undoHistory = (page: Page) =>
  engine(page, {
    query: "undo_history",
    args: { limit: 100 },
  }) as Promise<UndoHistory>;

const jobStatus = (page: Page, jobId: string) =>
  engine(page, {
    query: "job_status",
    args: { job_id: jobId },
  }) as Promise<JobStatusReply>;

const getPatternNotes = async (page: Page, pid: string) => {
  const r = (await engine(page, {
    query: "get_pattern",
    args: { pattern: pid },
  })) as { pattern?: { notes?: unknown[] } };
  return Array.isArray(r.pattern?.notes) ? r.pattern.notes : [];
};

// ── shared setup ───────────────────────────────────────────────────
/** One instrument track of `preset` with a seeded pattern clip at
 * tick 0 — the slot the capture lands a new alternative on. Selects
 * the track and shows the pattern so the instrument strip targets it
 * (the default project's own tracks would win otherwise). */
async function seedCaptureTrack(page: Page, preset: string) {
  const trackId = (
    (await engine(page, {
      cmd: "add_track",
      args: { kind: "instrument", instrument_preset: preset },
    })) as { track_id: string }
  ).track_id;
  const created = (await engine(page, {
    cmd: "create_pattern",
    args: { track: trackId },
  })) as { slot_id: string; pattern_id: string };
  await engine(page, {
    cmd: "add_pattern_clip",
    args: { track: trackId, pattern: created.pattern_id, start: 0 },
  });
  await engine(page, { cmd: "select", args: { entities: [trackId] } });
  await engine(page, {
    cmd: "show",
    args: { view: "steps", target: created.pattern_id },
  });
  return { trackId, slotId: created.slot_id, patternId: created.pattern_id };
}

/** The fresh default project every story starts from — the shared
 * headless serves one run, so reset before measuring anything. */
async function freshProject(page: Page) {
  await page.goto("/");
  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} });
  // The capture records bars at the project tempo — pin 120 BPM so
  // 2 bars is the 4 s the take is built for.
  await engine(page, { cmd: "set_tempo", args: { bpm: 120 } });
  await page.goto("/");
  await expect(page.getByTestId("playlist")).toBeVisible();
}

// Every spec shares the run's one headless server: end any tx a crash
// left open and reset to the default project for the next spec.
test.afterEach(async ({ page }) => {
  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} }).catch(() => {});
});

test("hum button records 2 bars into a new active alternative", async ({
  page,
}) => {
  test.setTimeout(120_000);
  const conns = tapProtocol(page);
  await freshProject(page);
  const { trackId, slotId, patternId } = await seedCaptureTrack(
    page,
    "synth_basic",
  );

  const capture = page.getByTestId("capture-hum");
  await expect(capture).toBeVisible();
  await expect(page.getByTestId("capture-beatbox")).toHaveCount(0);

  const slot0 = await getSlot(page, slotId);
  const stack0 = slot0.variants?.length ?? -1;
  const undoBefore = (await undoHistory(page)).undo?.length ?? -1;
  const t0 = await getTransport(page);
  const ctx0 = await getContext(page);
  const audio0 = Object.keys(ctx0.project.audio ?? {}).length;

  // THE GESTURE: pick 2 bars, click Hum — the job's status line
  // counts the bars while the take records.
  await page.getByTestId("capture-bars").selectOption("2");
  await page.getByTestId("capture-start").click();
  const status = page
    .getByTestId("instrument-panel")
    .getByTestId("capture-status");
  await expect(status).toHaveText("Recording bar 1 of 2…", {
    timeout: 15_000,
  });
  // The docked Stop shows while the take runs — nothing floats.
  await expect(page.getByTestId("capture-stop")).toBeVisible();
  // So does the live input level, so I can see the app hears me.
  await expect(page.getByTestId("capture-meter")).toBeVisible();

  // The host records 2 bars from the fake input, transcribes and lands
  // — the take runs in real time (~4 s + model), so wait long.
  await expect(status).toHaveText("New alternative added", {
    timeout: 60_000,
  });
  await expect(page.getByTestId("capture-start")).toBeEnabled();
  await expect(page.getByRole("dialog")).toHaveCount(0);

  // The button dispatched exactly ONE hum_to_notes with record_bars;
  // its reply is the job, and the job's done record names the landed
  // pattern.
  const calls = callsTo(conns, "hum_to_notes");
  expect(calls).toHaveLength(1);
  expect(calls[0].args).toMatchObject({ track: trackId, record_bars: 2 });
  const jobId = (calls[0].value as { job_id?: string } | undefined)?.job_id;
  expect(jobId).toMatch(/^capture-/);
  const jobDone = await jobStatus(page, jobId as string);
  expect(jobDone.state).toBe("done");
  const landedPid = jobDone.result?.pattern_id;

  // ONE undo step on the stack, named for the landing.
  const hist = await undoHistory(page);
  expect(hist.undo?.length).toBe(undoBefore + 1);
  expect(String(hist.undo?.[0]?.label ?? "")).toMatch(/Hum to notes/);

  // The slot gained exactly one alternative and the NEW one is active,
  // carrying the hum origin and ≥ 1 transcribed note.
  const slot1 = await getSlot(page, slotId);
  const variants = slot1.variants ?? [];
  expect(variants).toHaveLength(stack0 + 1);
  const active = slot1.active ?? -1;
  const landed = variants[active];
  expect(landed.pattern_id).not.toBe(patternId);
  expect(landed.pattern_id).toBe(landedPid);
  expect(landed.origin?.type).toBe("hum");
  expect(landed.note_count).toBeGreaterThanOrEqual(1);
  expect(
    (await getPatternNotes(page, landed.pattern_id as string)).length,
  ).toBeGreaterThanOrEqual(1);

  // The capture left no trace: transport stopped, playhead back where
  // it was, and the take never landed as an audio clip or blob.
  const t1 = await getTransport(page);
  expect(t1.playing).toBe(false);
  expect(t1.playhead_ticks).toBe(t0.playhead_ticks ?? 0);
  const ctx1 = await getContext(page);
  expect(Object.keys(ctx1.project.audio ?? {})).toHaveLength(audio0);
  const track = ctx1.project.tracks?.find((t) => t.id === trackId);
  expect(
    track?.clips?.filter((c) => c.type === "audio_clip") ?? [],
  ).toHaveLength(0);

  // ONE undo through the UI restores the previous active alternative.
  await page.getByTestId("undo-button").click();
  await expect
    .poll(
      () =>
        getSlot(page, slotId).then((s) => ({
          n: s.variants?.length ?? -1,
          active: s.variants?.[s.active ?? -1]?.pattern_id,
        })),
      { timeout: 10_000 },
    )
    .toEqual({ n: stack0, active: patternId });
});

test("beatbox button records 2 bars into a new active alternative", async ({
  page,
}) => {
  test.setTimeout(120_000);
  const conns = tapProtocol(page);
  await freshProject(page);
  const { trackId, slotId, patternId } = await seedCaptureTrack(
    page,
    "starter_kit",
  );

  const capture = page.getByTestId("capture-beatbox");
  await expect(capture).toBeVisible();
  await expect(page.getByTestId("capture-hum")).toHaveCount(0);

  const slot0 = await getSlot(page, slotId);
  const stack0 = slot0.variants?.length ?? -1;
  const undoBefore = (await undoHistory(page)).undo?.length ?? -1;
  const t0 = await getTransport(page);
  const ctx0 = await getContext(page);
  const audio0 = Object.keys(ctx0.project.audio ?? {}).length;

  // THE GESTURE: pick 2 bars, click Beatbox.
  await page.getByTestId("capture-bars").selectOption("2");
  await page.getByTestId("capture-start").click();
  const status = page
    .getByTestId("instrument-panel")
    .getByTestId("capture-status");
  await expect(status).toHaveText("Recording bar 1 of 2…", {
    timeout: 15_000,
  });
  await expect(page.getByTestId("capture-stop")).toBeVisible();

  await expect(status).toHaveText("New alternative added", {
    timeout: 60_000,
  });
  await expect(page.getByTestId("capture-start")).toBeEnabled();
  await expect(page.getByRole("dialog")).toHaveCount(0);

  // Exactly ONE beatbox_to_pattern with record_bars; its reply is the
  // job. The job's done record names the landed pattern, counts the
  // hits, and says which labeler ran (CLAP zero-shot when confident,
  // spectral otherwise).
  const calls = callsTo(conns, "beatbox_to_pattern");
  expect(calls).toHaveLength(1);
  expect(calls[0].args).toMatchObject({ track: trackId, record_bars: 2 });
  const jobId = (calls[0].value as { job_id?: string } | undefined)?.job_id;
  expect(jobId).toMatch(/^capture-/);
  const jobDone = await jobStatus(page, jobId as string);
  expect(jobDone.state).toBe("done");
  const reply = jobDone.result;
  expect(typeof reply?.pattern_id).toBe("string");
  expect(reply?.hits ?? 0).toBeGreaterThanOrEqual(1);
  expect(String(reply?.labeler)).toMatch(/^(clap\+spectral|spectral)/);

  const hist = await undoHistory(page);
  expect(hist.undo?.length).toBe(undoBefore + 1);
  expect(String(hist.undo?.[0]?.label ?? "")).toMatch(/Beatbox to pattern/);

  // The slot gained exactly one alternative and the NEW one is active,
  // carrying the beatbox origin and ≥ 1 labeled hit as a pad note.
  const slot1 = await getSlot(page, slotId);
  const variants = slot1.variants ?? [];
  expect(variants).toHaveLength(stack0 + 1);
  const active = slot1.active ?? -1;
  const landed = variants[active];
  expect(landed.pattern_id).not.toBe(patternId);
  expect(landed.pattern_id).toBe(reply?.pattern_id);
  expect(landed.origin?.type).toBe("beatbox");
  expect(landed.note_count).toBeGreaterThanOrEqual(1);
  expect(
    (await getPatternNotes(page, landed.pattern_id as string)).length,
  ).toBeGreaterThanOrEqual(1);

  // The capture left no trace: transport stopped, playhead back where
  // it was, and the take never landed as an audio clip or blob.
  const t1 = await getTransport(page);
  expect(t1.playing).toBe(false);
  expect(t1.playhead_ticks).toBe(t0.playhead_ticks ?? 0);
  const ctx1 = await getContext(page);
  expect(Object.keys(ctx1.project.audio ?? {})).toHaveLength(audio0);
  const track = ctx1.project.tracks?.find((t) => t.id === trackId);
  expect(
    track?.clips?.filter((c) => c.type === "audio_clip") ?? [],
  ).toHaveLength(0);

  // ONE undo through the UI restores the previous active alternative.
  await page.getByTestId("undo-button").click();
  await expect
    .poll(
      () =>
        getSlot(page, slotId).then((s) => ({
          n: s.variants?.length ?? -1,
          active: s.variants?.[s.active ?? -1]?.pattern_id,
        })),
      { timeout: 10_000 },
    )
    .toEqual({ n: stack0, active: patternId });
});

test("a first-time user stops an 8-bar hum take — the count moves, Stop cancels, nothing is added", async ({
  page,
}) => {
  test.setTimeout(120_000);
  const conns = tapProtocol(page);
  await freshProject(page);
  const { slotId } = await seedCaptureTrack(page, "synth_basic");

  const slot0 = await getSlot(page, slotId);
  const stack0 = slot0.variants?.length ?? -1;
  const undoBefore = (await undoHistory(page)).undo?.length ?? -1;

  // THE GESTURE: pick 8 bars, click Hum — the status line counts the
  // recorded bars while the docked Stop waits next to it.
  await page.getByTestId("capture-bars").selectOption("8");
  await page.getByTestId("capture-start").click();
  const status = page
    .getByTestId("instrument-panel")
    .getByTestId("capture-status");
  await expect(status).toHaveText("Recording bar 1 of 8…", {
    timeout: 15_000,
  });
  const stop = page.getByTestId("capture-stop");
  await expect(stop).toBeVisible();
  await expect(page.getByTestId("capture-start")).toBeDisabled();
  // The song rolls along, and the top bar says so.
  const playing = page.getByRole("button", { name: "Stop", exact: true });
  await expect(playing).toBeVisible();
  // The count moves as the take records (a bar is 2 s at 120 BPM).
  await expect(status).toHaveText("Recording bar 2 of 8…", {
    timeout: 20_000,
  });
  await page.screenshot({
    path: `${M13_SCREEN_DIR}/capture-recording.png`,
  });

  // THE STOP: one click sends ONE cancel_job; the next poll reports
  // the cancelled take and the status says nothing was added.
  await stop.click();
  await expect(stop).toBeDisabled();
  await expect(status).toHaveText("Recording stopped. Nothing was added.", {
    timeout: 15_000,
  });
  await expect(page.getByTestId("capture-stop")).toHaveCount(0);
  await expect(page.getByTestId("capture-start")).toBeEnabled();
  await expect(playing).toHaveCount(0);

  // The wire saw exactly one take and one cancel carrying its job id.
  expect(callsTo(conns, "hum_to_notes")).toHaveLength(1);
  const cancels = callsTo(conns, "cancel_job");
  expect(cancels).toHaveLength(1);
  expect(
    String((cancels[0].args as { job_id?: string } | undefined)?.job_id),
  ).toMatch(/^capture-/);

  // Nothing landed: the slot and the undo stack are exactly as they
  // were, and the transport is stopped again.
  const slot1 = await getSlot(page, slotId);
  expect(slot1.variants ?? []).toHaveLength(stack0);
  expect((await undoHistory(page)).undo?.length ?? -1).toBe(undoBefore);
  const t1 = await getTransport(page);
  expect(t1.playing).toBe(false);
});
