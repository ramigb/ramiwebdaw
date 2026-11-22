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

// M14.5 done-when, stories 1 and 2: a first-time user, starting from the
// default project and using only visible controls (view tabs, step
// cells, the Browser's instrument list, the Instrument panel's sample
// picker, the piano canvas, transport buttons), can (1) make a beat and
// hear it and (2) add a Melodic Sampler, pick a sample, draw notes in
// Piano and hear THAT track play. engine() only reads truth
// (get_context/get_pattern) and cleans up — it never changes project
// state, so every project mutation is a real click or key the UI
// offers. Every view and picker the stories open is screenshotted to
// ui/test-results/screens/M14.5/ for review.

const STEP_TICKS = 240;

interface CtxReply {
  project?: {
    tracks?: { id?: string; name?: string }[];
    patterns?: Record<string, unknown>;
  };
}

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

const peakDb = async (page: Page, stripId: string) =>
  Number(
    (await page
      .getByTestId(`strip-meter-${stripId}`)
      .getAttribute("data-peak-db")) ?? "-96",
  );

test("first-time story 1: make a beat and play it", async ({ page }) => {
  test.setTimeout(90_000);
  await freshDefaultProject(page);

  try {
    // The first-run hint is the visible next step a fresh user gets:
    // read it, then dismiss it through its close button.
    const hint = page.getByTestId("first-run-hint");
    await expect(hint).toBeVisible();
    await expect(hint).toContainText("Click steps to make a beat");
    await expectMenuInViewport(page, hint);
    await expectIconButtonsLabeled(page);
    await shot(page, "01-default");
    await page.getByTestId("first-run-hint-dismiss").click();
    await expect(hint).toHaveCount(0);
    await expectNoRawError(page);

    // The view tabs are the visible counterpart of the F-keys.
    await page.getByTestId("view-tab-steps").click();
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
    // −96 dBFS floor (any strip would do — master covers all sound).
    await page.getByTestId("view-tab-mixer").click();
    await expect(page.getByTestId("mixer")).toBeVisible();
    await expect
      .poll(() => peakDb(page, "master"), { timeout: 15_000 })
      .toBeGreaterThan(-96);
    await shot(page, "03-mixer-playing");
    await expectNoRawError(page);
    await expectIconButtonsLabeled(page);

    // Truth over the wire: the one pattern holds exactly the clicked
    // cells (start = step × 240 ticks).
    const ctx = (await engine(page, {
      query: "get_context",
      args: {},
    })) as CtxReply;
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
      // Scroll the grid to the note's row — what the wheel would do.
      await scroll.evaluate((el, y) => {
        el.scrollTop = Math.max(0, y - el.clientHeight / 2);
      }, geo.canvasY(key));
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
      .poll(() => peakDb(page, trackId!), { timeout: 15_000 })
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
