import { expect, test, type Page } from "@playwright/test";
import {
  cleanup,
  engine,
  expectIconButtonsLabeled,
  expectMenuInViewport,
  expectNoRawError,
  freshDefaultProject,
  pianoGeo,
  shot,
  trackPatternId,
} from "./firstTime.helpers";

// e2e/node.d.ts declares only the fs/os/path calls the temp-WAV specs
// need; `node:child_process` is typed nowhere and a literal
// `import("node:child_process")` (or a static import) would fail tsc,
// so story 3's fixture run keeps the specifier computed — a plain
// `string`, which TS does not resolve and Node resolves as usual.
// Specs run as ESM ("type": "module") — paths resolve from
// import.meta.url.

// M14.5 done-when, five stories: a first-time user, starting from the
// default project and using only visible controls (view tabs, step
// cells, the Browser's instrument list, the Instrument panel's sample,
// preset and Slicer-source pickers, the piano canvas, transport
// buttons, the mixer's send slider), can (1) make a beat and hear it,
// (2) add a Melodic Sampler, pick a sample, draw notes in Piano and
// hear THAT track play, (3) import a WAV, slice it and play the
// slices from Steps, (4) send the drums to Reverb in the Mixer
// and hear it, and (5) open every side panel and menu reachable from
// the default layout (Settings, Agent, History, the Browser's
// right-click menu, the clip stack popover, the branch picker, the
// mixer's add-FX picker) with nothing clipped by a panel.
// engine() only reads truth (get_context/get_pattern)
// and cleans up — it never changes project state, so every project
// mutation is a real click or key the UI offers. Every view and
// picker the stories open is screenshotted to
// ui/test-results/screens/M14.5/ for review.

const STEP_TICKS = 240;

interface CtxReply {
  project?: {
    tracks?: {
      id?: string;
      name?: string;
      kind?: {
        type?: string;
        instrument?: { type?: string; mode?: { type?: string } };
      };
      clips?: { type?: string }[];
      strip?: { sends?: Record<string, number> };
    }[];
    returns?: { id?: string; name?: string }[];
    patterns?: Record<string, unknown>;
  };
}

/** The generated WAV story 3 imports, absolute for the inline field. */
const SLICE_WAV = decodeURIComponent(
  new URL(
    `../../target/e2e-slice-input${process.env.RDAW_E2E_SCRATCH_SUFFIX ?? ""}.wav`,
    import.meta.url,
  ).pathname,
);
/** The deterministic WAV writer, run once per file in beforeAll. */
const SLICE_FIXTURE = decodeURIComponent(
  new URL("./fixtures/make-slice-input.mjs", import.meta.url).pathname,
);

test.beforeAll(async () => {
  // The WAV a person would already have on disk: regenerate it so the
  // story's import field gets a real, current absolute path.
  const { execFileSync } = (await import("node:child_process" as string)) as {
    execFileSync: (file: string, args?: string[]) => unknown;
  };
  execFileSync("node", [SLICE_FIXTURE, SLICE_WAV]);
});

/** Resolve a Steps row's pad key from its rendered label. */
async function rowKey(page: Page, label: string): Promise<number> {
  const row = page
    .getByTestId("step-grid")
    .locator(".step-row")
    .filter({ has: page.getByText(label, { exact: true }) });
  await expect(row).toHaveCount(1);
  const testid = await row.getAttribute("data-testid");
  const match = /^step-row-(\d+)$/.exec(testid ?? "");
  expect(match, `row for "${label}"`).not.toBeNull();
  return Number(match![1]);
}

const peakDb = async (page: Page, stripId: string) => {
  const attr = await page
    .getByTestId(`strip-meter-${stripId}`)
    .getAttribute("data-peak-db");
  expect(attr, `strip-meter-${stripId} has no data-peak-db`).not.toBeNull();
  return Number(attr);
};

test("first-time story 1: make a beat and play it", async ({ page }) => {
  test.setTimeout(90_000);
  await freshDefaultProject(page);

  try {
    // The first-run hint is the visible next step a fresh user gets:
    // read it, then dismiss it through its close button.
    const hint = page.getByTestId("first-run-hint");
    await expect(hint).toBeVisible();
    await expect(hint).toContainText("click steps to make a beat");
    await expectMenuInViewport(page, hint);
    await expectIconButtonsLabeled(page);
    await shot(page, "01-default");
    // Follow the hint: its "Steps" link opens the Steps view.
    await page.getByTestId("first-run-hint-steps").click();
    await page.getByTestId("first-run-hint-dismiss").click();
    await expect(hint).toHaveCount(0);
    await expectNoRawError(page);

    const grid = page.getByTestId("step-grid");
    await expect(grid).toBeVisible();
    await expectNoRawError(page);

    // A basic beat on the seeded Drums kit: kick four-on-the-floor,
    // snare backbeat, closed hat on every odd step.
    const kick = await rowKey(page, "kick");
    const snare = await rowKey(page, "snare");
    const hat = await rowKey(page, "hat_closed");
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
    await expectNoRawError(page);
    await expectIconButtonsLabeled(page);
    await shot(page, "02-steps-beat");

    // Play with the visible transport button; loop the one-bar clip so
    // it keeps sounding while the meter watches.
    const position = page.getByTestId("position");
    const before = await position.textContent();
    await page.getByRole("button", { name: "Play", exact: true }).click();
    await expect(page.getByRole("button", { name: "Stop" })).toBeVisible();
    const loop = page.getByRole("button", { name: "Loop" });
    await loop.click();
    await expect(loop).toHaveAttribute("aria-pressed", "true");
    await expect
      .poll(() => position.textContent(), { timeout: 5_000 })
      .not.toBe(before);
    await expectNoRawError(page);

    // Hear it: on the Mixer the master strip's peak meter leaves the
    // −96 dBFS floor — and so does the Drums track's own strip, so the
    // beat is really sounding through its channel, not just the bus.
    const ctx = (await engine(page, {
      query: "get_context",
      args: {},
    })) as CtxReply;
    const drumsTrackId = ctx.project?.tracks?.find(
      (t) => t.name === "Drums",
    )?.id;
    expect(drumsTrackId, "Drums track in get_context").toBeTruthy();
    await page.getByTestId("view-tab-mixer").click();
    await expect(page.getByTestId("mixer")).toBeVisible();
    await expect
      .poll(() => peakDb(page, "master"), { timeout: 15_000 })
      .toBeGreaterThan(-96);
    await expect
      .poll(() => peakDb(page, drumsTrackId!), { timeout: 15_000 })
      .toBeGreaterThan(-96);
    await shot(page, "03-mixer-playing");
    await expectNoRawError(page);
    await expectIconButtonsLabeled(page);

    // Truth over the wire: the one pattern holds exactly the clicked
    // cells (start = step × 240 ticks).
    const patternIds = Object.keys(ctx.project?.patterns ?? {});
    expect(patternIds).toHaveLength(1);
    const reply = (await engine(page, {
      query: "get_pattern",
      args: { pattern: patternIds[0] },
    })) as { pattern: { notes: { key: number; start: number }[] } };
    const want = beat
      .map(([key, step]) => `${key}:${step * STEP_TICKS}`)
      .sort();
    const got = reply.pattern.notes.map((n) => `${n.key}:${n.start}`).sort();
    expect(got).toEqual(want);

    await page.getByRole("button", { name: "Stop" }).click();
    await expect(
      page.getByRole("button", { name: "Play", exact: true }),
    ).toBeVisible();
    await expectNoRawError(page);
  } finally {
    await cleanup(page);
  }
});

test("first-time story 2: add a Melodic Sampler, pick a sample, draw notes in Piano, hear it", async ({
  page,
}) => {
  test.setTimeout(90_000);
  await freshDefaultProject(page);

  try {
    // Fresh context again: the hint is back, dismiss it like a person.
    const hint = page.getByTestId("first-run-hint");
    await expect(hint).toBeVisible();
    await page.getByTestId("first-run-hint-dismiss").click();
    await expect(hint).toHaveCount(0);
    await shot(page, "04-default");
    await expectNoRawError(page);

    // Add the instrument: the Browser's Instruments section is the
    // picker — docked, visible, one click per preset.
    const picker = page.getByTestId("browser-instruments");
    await expectMenuInViewport(page, picker);
    await expect(picker).toContainText("Melodic Sampler");
    await shot(page, "05-instrument-picker");
    await page.getByTestId("browser-instrument-sampler_melodic").click();
    await expect(page.getByTestId("instrument-track")).toHaveText("Sampler");
    // The preset ships with a starter-kit sample already loaded, so the
    // panel's next-step line points at Piano right away.
    await expect(page.getByTestId("instrument-next")).toContainText("Piano");
    await expectNoRawError(page);

    const ctx = (await engine(page, {
      query: "get_context",
      args: {},
    })) as CtxReply;
    const trackId = ctx.project?.tracks?.find((t) => t.name === "Sampler")?.id;
    expect(trackId, "the new Sampler track in get_context").toBeTruthy();

    // Pick the sample through the Instrument panel's visible `sample`
    // picker — the enum select the panel renders for a melodic sampler,
    // listing the starter-kit refs. The preset defaults to kit:kick_808;
    // picking "snare" commits one set_instrument_param.
    await expectMenuInViewport(page, page.getByTestId("instrument-panel"));
    const sample = page.getByTestId("param-sample");
    await expect(sample).toBeVisible();
    await sample.selectOption({ label: "snare" });
    await expect(sample).toHaveValue("kit:snare");
    await expectNoRawError(page);
    await shot(page, "06-sample-picked");

    // Open Piano for the new track and draw a small C-major triad
    // (C4/E4/G4 on steps 1, 5 and 9 of the bar).
    await page.getByTestId("view-tab-piano").click();
    await expect(page.getByTestId("piano-roll")).toBeVisible();
    await expect(page.getByTestId("piano-empty")).toHaveCount(0);
    const canvas = page.getByTestId("piano-canvas");
    await expect(canvas).toBeVisible();
    const geo = await pianoGeo(page);
    const scroll = page.getByTestId("piano-scroll");
    const notes: Array<[number, number]> = [
      [60, 0],
      [64, 960],
      [67, 1920],
    ];
    for (const [key, tick] of notes) {
      // Scroll the grid to the note's row the way a mouse user does:
      // hover the piano scroll area and turn the real wheel until the
      // row is centred (the target clamped to the scroll range).
      const target = await scroll.evaluate((el, y) => {
        const max = Math.max(0, el.scrollHeight - el.clientHeight);
        return Math.min(Math.max(0, y - el.clientHeight / 2), max);
      }, geo.canvasY(key));
      const sbox = await scroll.boundingBox();
      expect(sbox, "piano scroll area has a bounding box").not.toBeNull();
      await page.mouse.move(
        sbox!.x + sbox!.width / 2,
        sbox!.y + sbox!.height / 2,
      );
      const dy = target - (await scroll.evaluate((el) => el.scrollTop));
      await page.mouse.wheel(0, dy);
      await expect
        .poll(async () =>
          Math.abs((await scroll.evaluate((el) => el.scrollTop)) - target),
        )
        .toBeLessThanOrEqual(2);
      const box = await canvas.boundingBox();
      expect(box, "piano canvas has a bounding box").not.toBeNull();
      // +60 ticks lands inside the step, well short of the snap edge.
      await page.mouse.click(
        box!.x + geo.canvasX(tick + 60),
        box!.y + geo.canvasY(key),
      );
      await expect(
        page
          .getByTestId("piano-notes")
          .locator(`li[data-key="${key}"][data-start="${tick}"]`),
      ).toHaveCount(1);
      await expectNoRawError(page);
    }
    await expect(page.getByTestId("piano-count")).toHaveText("3 notes");
    await expectIconButtonsLabeled(page);
    await shot(page, "07-piano-notes");

    // Truth: the notes sit on THIS track's pattern (its slot's active
    // variant), not on the Drums pattern.
    const patternId = await trackPatternId(page, trackId!);
    const reply = (await engine(page, {
      query: "get_pattern",
      args: { pattern: patternId },
    })) as { pattern: { notes: { key: number; start: number }[] } };
    const got = reply.pattern.notes.map((n) => `${n.key}:${n.start}`).sort();
    expect(got).toEqual(notes.map(([k, t]) => `${k}:${t}`).sort());

    // Hear it from that track: Mixer → its strip → Play → the strip's
    // peak meter leaves the −96 dBFS floor.
    await page.getByTestId("view-tab-mixer").click();
    await expect(page.getByTestId("mixer")).toBeVisible();
    await expect(page.getByTestId(`strip-${trackId}`)).toBeVisible();
    await page.getByRole("button", { name: "Play", exact: true }).click();
    await expect(page.getByRole("button", { name: "Stop" })).toBeVisible();
    const loop = page.getByRole("button", { name: "Loop" });
    await loop.click();
    await expect(loop).toHaveAttribute("aria-pressed", "true");
    await expect
      .poll(() => peakDb(page, trackId!), { timeout: 15_000, intervals: [50] })
      .toBeGreaterThan(-96);
    await shot(page, "08-mixer-sampler");
    await expectNoRawError(page);
    await expectIconButtonsLabeled(page);

    await page.getByRole("button", { name: "Stop" }).click();
    await expect(
      page.getByRole("button", { name: "Play", exact: true }),
    ).toBeVisible();
    await expectNoRawError(page);
  } finally {
    await cleanup(page);
  }
});

test("first-time story 3: import a WAV, slice it, play slices from Steps", async ({
  page,
}) => {
  test.setTimeout(90_000);
  await freshDefaultProject(page);

  try {
    const hint = page.getByTestId("first-run-hint");
    await expect(hint).toBeVisible();
    await page.getByTestId("first-run-hint-dismiss").click();
    await expect(hint).toHaveCount(0);
    await shot(page, "09-default");
    await expectNoRawError(page);

    // The Browser's Instruments section is where a first-time user
    // looks for a Slicer. Clicking it with nothing imported can't add
    // the track — set_instrument "slicer" needs an audio id — so the
    // entry opens a calm inline "pick an audio file" step right under
    // itself: a hint plus an Import… button, not a red error.
    const picker = page.getByTestId("browser-instruments");
    await expectMenuInViewport(page, picker);
    await page.getByTestId("browser-instrument-slicer").click();
    const pickRow = page.getByTestId("browser-slicer-row");
    await expect(pickRow).toBeVisible();
    await expect(pickRow).toContainText("Pick one");
    await expect(page.getByTestId("browser-track-error")).toHaveCount(0);
    await expectMenuInViewport(page, pickRow);
    await shot(page, "10-browser-slicer-import-row");
    await expectNoRawError(page);

    // Outside Tauri there is no native file dialog (pickPaths says
    // "no-dialog"), so the row's Import… opens the docked inline path
    // field — the same pattern the Browser's "Import audio" uses, but
    // this one builds a NEW Slicer track instead of landing a raw
    // audio clip that would sound over the slices.
    await page.getByTestId("browser-slicer-import").click();
    const importField = page.getByTestId("browser-slicer-import-field");
    await expect(importField).toBeVisible();
    await page.getByTestId("browser-slicer-import-input").fill(SLICE_WAV);
    await shot(page, "11-slicer-import-path");
    await page.getByTestId("browser-slicer-import-submit").click();

    // One undo step: import_audio + a NEW "Slicer" track +
    // set_instrument land together — the row closes, the panel swaps
    // to the slice view over the file's waveform (a single marker at
    // 0 until it is chopped).
    await expect(pickRow).toHaveCount(0);
    const slicerView = page.getByTestId("slicer-view");
    await expect(slicerView).toBeVisible();
    await expect(page.getByTestId("slicer-no-audio")).toHaveCount(0);
    const markers = async () =>
      ((await slicerView.getAttribute("data-markers")) ?? "")
        .split(",")
        .filter((s) => s !== "")
        .map(Number);
    await expect(page.getByTestId("slice-marker-0")).toBeVisible();
    await shot(page, "12-slicer-imported");
    await expectNoRawError(page);
    await expectIconButtonsLabeled(page);

    // Truth over the wire: the import made a NEW track named Slicer,
    // the Drums track kept its kit, and no raw audio track or clip
    // landed on the playlist — one "Add Slicer" undo step, not an
    // "Import audio" one.
    const ctxAfterImport = (await engine(page, {
      query: "get_context",
      args: {},
    })) as CtxReply;
    const tracksAfterImport = ctxAfterImport.project?.tracks ?? [];
    const drums = tracksAfterImport.find((t) => t.name === "Drums");
    expect(drums, "the Drums track survives untouched").toBeTruthy();
    expect(drums?.kind?.instrument?.type).toBe("sampler");
    expect(drums?.kind?.instrument?.mode?.type).toBe("kit");
    const slicerTrack = tracksAfterImport.find((t) => t.name === "Slicer");
    expect(slicerTrack?.kind?.instrument?.type).toBe("slicer");
    expect(
      tracksAfterImport.filter((t) => t.kind?.type === "audio"),
      "no raw audio track on the playlist",
    ).toHaveLength(0);
    expect(
      tracksAfterImport
        .flatMap((t) => t.clips ?? [])
        .filter((c) => c?.type === "audio_clip"),
      "no raw audio clip on the playlist",
    ).toHaveLength(0);
    const history = (await engine(page, {
      query: "undo_history",
      args: { limit: 3 },
    })) as { undo?: { label?: string }[] };
    expect(history.undo?.[0]?.label).toBe("Add Slicer");
    await page.getByTestId("view-tab-playlist").click();
    await shot(page, "13-playlist-no-raw-clip");
    await expectNoRawError(page);

    // "transients" is the visible default method: one click on
    // Auto-slice writes the onset markers — the fixture's six clean
    // hits must yield at least three slices.
    await expect(page.getByTestId("slicer-method")).toHaveValue("transients");
    await page.getByTestId("slicer-auto-slice").click();
    await expect
      .poll(async () => (await markers()).length, { timeout: 10_000 })
      .toBeGreaterThanOrEqual(3);
    await expect(page.getByTestId("slice-marker-2")).toBeVisible();
    await shot(page, "14-slicer-auto-sliced");
    await expectNoRawError(page);
    const sliceCount = (await markers()).length;

    // Steps: the slicer track's rows are its slices — "Slice 1…N" on
    // keys 36+. Click a cell on each of the first four rows (all of
    // them when the chop found only three).
    await page.getByTestId("view-tab-steps").click();
    const grid = page.getByTestId("step-grid");
    await expect(grid).toBeVisible();
    await expect(page.getByTestId("step-row-36")).toContainText("Slice 1");
    await expect(page.getByTestId("step-row-37")).toContainText("Slice 2");
    await expect(page.getByTestId("step-row-38")).toContainText("Slice 3");
    const clickSteps = [0, 4, 8, 12];
    const played: Array<[number, number]> = [];
    for (let i = 0; i < Math.min(4, sliceCount); i++) {
      const key = 36 + i;
      const step = clickSteps[i]!;
      const cell = page.getByTestId(`step-${key}-${step}`);
      await cell.click();
      await expect(cell).toHaveAttribute("aria-pressed", "true");
      played.push([key, step]);
    }
    await shot(page, "15-steps-slices");
    await expectNoRawError(page);
    await expectIconButtonsLabeled(page);

    // Truth over the wire: the clicked cells sit as notes on the
    // slicer track's own pattern (its slot's active variant).
    const ctx = (await engine(page, {
      query: "get_context",
      args: {},
    })) as CtxReply;
    const slicerTrackId = ctx.project?.tracks?.find(
      (t) => t.kind?.instrument?.type === "slicer",
    )?.id;
    expect(slicerTrackId, "the slicer track in get_context").toBeTruthy();
    const patternId = await trackPatternId(page, slicerTrackId!);
    const pat = (await engine(page, {
      query: "get_pattern",
      args: { pattern: patternId },
    })) as { pattern: { notes: { key: number; start: number }[] } };
    for (const [key, step] of played) {
      expect(
        pat.pattern.notes.some(
          (n) => n.key === key && n.start === step * STEP_TICKS,
        ),
        `no note at key ${key} step ${step}`,
      ).toBe(true);
    }

    // Hear the slices: Mixer → the slicer track's strip → Play (+Loop)
    // → its peak meter leaves the −96 dBFS floor.
    await page.getByTestId("view-tab-mixer").click();
    await expect(page.getByTestId("mixer")).toBeVisible();
    await expect(page.getByTestId(`strip-${slicerTrackId}`)).toBeVisible();
    await page.getByRole("button", { name: "Play", exact: true }).click();
    await expect(page.getByRole("button", { name: "Stop" })).toBeVisible();
    const loop = page.getByRole("button", { name: "Loop" });
    await loop.click();
    await expect(loop).toHaveAttribute("aria-pressed", "true");
    await expect
      .poll(() => peakDb(page, slicerTrackId!), { timeout: 15_000 })
      .toBeGreaterThan(-96);
    await shot(page, "16-mixer-slicer-playing");
    await expectNoRawError(page);
    await expectIconButtonsLabeled(page);

    await page.getByRole("button", { name: "Stop" }).click();
    await expect(
      page.getByRole("button", { name: "Play", exact: true }),
    ).toBeVisible();
    await expectNoRawError(page);
  } finally {
    await cleanup(page);
  }
});

test("first-time story 4: send the drums to Reverb in the Mixer and hear it", async ({
  page,
}) => {
  test.setTimeout(90_000);
  await freshDefaultProject(page);

  try {
    const hint = page.getByTestId("first-run-hint");
    await expect(hint).toBeVisible();
    await page.getByTestId("first-run-hint-dismiss").click();
    await expect(hint).toHaveCount(0);
    await expectNoRawError(page);

    // A basic beat on the seeded Drums kit — the same clicks story 1
    // teaches — so the send has something to carry.
    await page.getByTestId("view-tab-steps").click();
    await expect(page.getByTestId("step-grid")).toBeVisible();
    const kick = await rowKey(page, "kick");
    const snare = await rowKey(page, "snare");
    const hat = await rowKey(page, "hat_closed");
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
    await shot(page, "17-steps-beat");
    await expectNoRawError(page);
    await expectIconButtonsLabeled(page);

    // Mixer: every track strip lists one labeled send slider per
    // return — the Drums strip's "Reverb" row is the control a person
    // finds. The ids come from the engine mirror (read-only).
    const ctx = (await engine(page, {
      query: "get_context",
      args: {},
    })) as CtxReply;
    const drumsId = ctx.project?.tracks?.find((t) => t.name === "Drums")?.id;
    const reverbId = ctx.project?.returns?.find((r) => r.name === "Reverb")?.id;
    expect(drumsId, "Drums track in get_context").toBeTruthy();
    expect(reverbId, '"Reverb" return in get_context').toBeTruthy();

    await page.getByTestId("view-tab-mixer").click();
    await expect(page.getByTestId("mixer")).toBeVisible();
    const drumsStrip = page.getByTestId(`strip-${drumsId}`);
    await expect(drumsStrip).toBeVisible();
    await expect(drumsStrip).toContainText("Reverb");
    const send = page.getByTestId(`send-${drumsId}-${reverbId}`);
    await expect(send).toBeVisible();
    await shot(page, "18-mixer-before-send");
    await expectNoRawError(page);

    // Play (+Loop). The Drums strip's own meter leaving the floor first
    // proves audio is actually flowing, so the floor check below means
    // "send is off", not "nothing plays": with the send still off the
    // Reverb bus gets no signal and its return meter holds the
    // −96 dBFS floor through ~1 s — the control that makes the
    // movement below caused by the send, not by the beat.
    await page.getByRole("button", { name: "Play", exact: true }).click();
    await expect(page.getByRole("button", { name: "Stop" })).toBeVisible();
    const loop = page.getByRole("button", { name: "Loop" });
    await loop.click();
    await expect(loop).toHaveAttribute("aria-pressed", "true");
    await expect
      .poll(() => peakDb(page, drumsId!), { timeout: 15_000 })
      .toBeGreaterThan(-96);
    for (let i = 0; i < 7; i++) {
      expect(
        await peakDb(page, reverbId!),
        "Reverb meter moved while its send was still off",
      ).toBeLessThanOrEqual(-96);
      await page.waitForTimeout(150);
    }

    // Raise the send through the slider — End sets its max and fires
    // `change`, the release a drag ends with: one set_send commits.
    await send.press("End");
    const after = (await engine(page, {
      query: "get_context",
      args: {},
    })) as CtxReply;
    const level = after.project?.tracks?.find((t) => t.id === drumsId)?.strip
      ?.sends?.[reverbId!];
    expect(level, "send level on the wire").toBeGreaterThan(-120);

    // Hear it: the Reverb return's peak meter leaves the floor — the
    // send now feeds the return's wet reverb tail.
    await expect
      .poll(() => peakDb(page, reverbId!), { timeout: 15_000 })
      .toBeGreaterThan(-96);
    await shot(page, "19-mixer-send-raised");
    await expectNoRawError(page);
    await expectIconButtonsLabeled(page);

    await page.getByRole("button", { name: "Stop" }).click();
    await expect(
      page.getByRole("button", { name: "Play", exact: true }),
    ).toBeVisible();
    await expectNoRawError(page);
  } finally {
    await cleanup(page);
  }
});

test("first-time story 5: open every panel and menu", async ({ page }) => {
  test.setTimeout(90_000);
  await freshDefaultProject(page);

  try {
    // Same clean slate: the hint is back, dismiss it like a person.
    const hint = page.getByTestId("first-run-hint");
    await expect(hint).toBeVisible();
    await page.getByTestId("first-run-hint-dismiss").click();
    await expect(hint).toHaveCount(0);
    await expectNoRawError(page);

    // Settings: the gear in the top bar opens the docked side panel;
    // its own close button folds it away again.
    const settingsButton = page.getByRole("button", {
      name: "Settings",
      exact: true,
    });
    await settingsButton.click();
    const settings = page.getByTestId("settings-panel");
    await expect(settings).not.toHaveAttribute("data-collapsed", "");
    await expect(settingsButton).toHaveAttribute("aria-expanded", "true");
    await shot(page, "story5-settings");
    await expectNoRawError(page);
    await page.getByTestId("settings-close").click();
    await expect(settings).toHaveAttribute("data-collapsed", "");

    // Agent: the top-bar Agent button opens the other docked side
    // panel (the two share one dock, so Settings is already shut).
    const agentButton = page.locator('button[aria-controls="agent-panel"]');
    await agentButton.click();
    const agent = page.getByTestId("agent-panel");
    await expect(agent).not.toHaveAttribute("data-collapsed", "");
    await expect(agentButton).toHaveAttribute("aria-expanded", "true");
    await shot(page, "story5-agent");
    await expectNoRawError(page);
    await agentButton.click();
    await expect(agent).toHaveAttribute("data-collapsed", "");

    // History: the docked scrubber sits at the bottom always; one
    // edit — a step click on the Steps grid — puts a moment on it.
    await page.getByTestId("view-tab-steps").click();
    await expect(page.getByTestId("step-grid")).toBeVisible();
    const kick = await rowKey(page, "kick");
    const cell = page.getByTestId(`step-${kick}-0`);
    await cell.click();
    await expect(cell).toHaveAttribute("aria-pressed", "true");
    const history = page.getByTestId("history-panel");
    await expect(history).toBeVisible();
    await expectMenuInViewport(page, history);
    await expect(page.getByTestId("history-status")).toContainText("moment");
    await shot(page, "story5-history");
    await expectNoRawError(page);

    // Browser: right-click a starter-kit row — the anchored menu is
    // portal + position:fixed so no panel can clip or cover it.
    const kitRow = page.locator('[data-testid^="kit-sample-"]').first();
    await expect(kitRow).toBeVisible();
    await kitRow.click({ button: "right" });
    const menu = page.getByTestId("context-menu");
    await expect(menu).toBeVisible();
    await expectMenuInViewport(page, menu);
    await shot(page, "story5-browser-menu");
    await expectNoRawError(page);
    await page.keyboard.press("Escape");
    await expect(menu).toHaveCount(0);

    // Stack popover: double-click the lane to place a clip (its title
    // says so). The clip's stack badge shows on ANY slotted clip — a
    // dice icon for a single alternative, the count for more — so a
    // mouse-only user sees the dice path without knowing Shift+D.
    await page.getByTestId("view-tab-playlist").click();
    await expect(page.getByTestId("playlist")).toBeVisible();
    const ctx = (await engine(page, {
      query: "get_context",
      args: {},
    })) as CtxReply;
    const drumsId = ctx.project?.tracks?.find((t) => t.name === "Drums")?.id;
    expect(drumsId, "Drums track in get_context").toBeTruthy();
    await page
      .getByTestId(`playlist-lane-${drumsId}`)
      .locator(".pl-lane-clips")
      .dblclick({ position: { x: 8, y: 8 } });
    // The clip lands under the pointer, so the same gesture's dblclick
    // can hit it as "edit in Steps" once it materializes — re-open the
    // playlist (a no-op when the clip was slower than the event).
    await page.getByTestId("view-tab-playlist").click();
    await expect(page.getByTestId("playlist")).toBeVisible();
    const clip = page.locator(".pl-clip");
    await expect(clip).toHaveCount(1);
    const clipTestId = await clip.getAttribute("data-testid");
    const clipId = clipTestId!.slice("playlist-clip-".length);
    // The fresh clip holds one alternative — the dice badge is already
    // up before any Shift+D.
    const badge = page.getByTestId(`playlist-clip-${clipId}-stack`);
    await expect(badge).toBeVisible();
    // Shift+D still works too — the hint's path rolls the dice onto
    // the slot's stack, and the badge flips to the count.
    await clip.click();
    await page.keyboard.press("Shift+D");
    await expect(badge).toHaveText("2");
    await badge.click();
    const popover = page.getByTestId("stack-popover");
    await expect(popover).toBeVisible();
    await expectMenuInViewport(page, popover);
    await shot(page, "story5-stack-popover");
    await expectNoRawError(page);
    await page.keyboard.press("Escape");
    await expect(popover).toHaveCount(0);

    // Branch picker: the top-bar button docks its panel downward
    // (anchored, never floating); clicking the toggle again closes.
    await page.getByTestId("branch-toggle").click();
    const branch = page.getByTestId("branch-panel");
    await expect(branch).toBeVisible();
    await expectMenuInViewport(page, branch);
    await shot(page, "story5-branch-panel");
    await expectNoRawError(page);
    await page.getByTestId("branch-toggle").click();
    await expect(branch).toHaveCount(0);

    // Mixer: the "+ Add FX" picker is a native <select> — its dropdown
    // is an OS widget Playwright can't screenshot — so the viewport
    // check runs on the select itself, then a pick loads the effect
    // onto the strip.
    await page.getByTestId("view-tab-mixer").click();
    await expect(page.getByTestId("mixer")).toBeVisible();
    const drumsStrip = page.getByTestId(`strip-${drumsId}`);
    await expect(drumsStrip).toBeVisible();
    const fxAdd = page.getByTestId(`fx-add-${drumsId}`);
    await expect(fxAdd).toBeVisible();
    await expect(fxAdd.locator('option[value="eq"]')).toHaveCount(1);
    await expectMenuInViewport(page, fxAdd);
    await fxAdd.selectOption("eq");
    await expect(drumsStrip.locator(".fx")).toHaveCount(1);
    await shot(page, "story5-mixer-fx");
    await expectNoRawError(page);
  } finally {
    await cleanup(page);
  }
});
