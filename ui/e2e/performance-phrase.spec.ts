import { expect, test } from "@playwright/test";
import {
  cleanup,
  engine,
  expectNoRawError,
  freshDefaultProject,
  shot,
} from "./firstTime.helpers";

// First-time story: a melody is written. In the piano roll's Performance
// lane the user clicks "Fall off" and "Lay back": the last note of each
// phrase now drops off and every note sits behind the beat, without
// drawing a single curve. One Ctrl+Z takes the lay-back away again.
// "Slur" then joins each phrase into one breath, and "Play like…" applies
// a whole player's style.

test.afterEach(async ({ page }) => cleanup(page));

test("phrase buttons perform a whole melody at once", async ({ page }) => {
  await freshDefaultProject(page);
  const track = (await engine(page, {
    cmd: "add_track",
    args: { kind: "instrument", instrument_preset: "gm_056" },
  })) as { track_id: string };
  const { pattern_id: pid } = (await engine(page, {
    cmd: "create_pattern",
    args: { track: track.track_id },
  })) as { pattern_id: string };
  // Two phrases: 0, 480 | rest | 1920, 2400.
  const added = (await engine(page, {
    cmd: "add_notes",
    args: {
      pattern: pid,
      notes: [0, 480, 1920, 2400].map((start, i) => ({
        key: 64 + i,
        start,
        len: 480,
      })),
    },
  })) as { note_ids: string[] };
  const perf = async () =>
    (
      (await engine(page, {
        query: "get_pattern",
        args: { pattern: pid },
      })) as {
        pattern: {
          performance: {
            notes: Record<string, { shift_ms?: number; bend?: number[][]; slur?: boolean }>;
          };
        };
      }
    ).pattern.performance.notes;

  await engine(page, { cmd: "show", args: { view: "piano", target: pid } });
  await expect(page.getByTestId("piano-canvas")).toBeVisible();
  await page.getByTestId("piano-lane-switch").click();
  await expect(page.getByTestId("piano-lane-switch")).toHaveText("Performance");

  const fall = page.getByTestId("piano-phrase-fall");
  await expect(fall).toBeVisible();
  // Not clipped by the panel: the button itself receives the click.
  const box = (await fall.boundingBox())!;
  const hit = await page.evaluate(
    ([x, y]) => document.elementFromPoint(x, y)?.getAttribute("data-testid"),
    [box.x + box.width / 2, box.y + box.height / 2],
  );
  expect(hit).toBe("piano-phrase-fall");
  await fall.click();
  await expect
    .poll(async () => Object.keys(await perf()).sort())
    .toEqual([added.note_ids[1], added.note_ids[3]].sort());

  await page.getByTestId("piano-phrase-layback").click();
  await expect
    .poll(async () => (await perf())[added.note_ids[0]]?.shift_ms)
    .toBe(20);
  expect((await perf())[added.note_ids[3]].bend?.length).toBe(2);
  await shot(page, "performance-phrase-buttons");

  // With the Agent panel open the row is narrower; Push must stay clickable.
  await page.getByTestId("agent-buddy").click();
  const push = page.getByTestId("piano-phrase-push");
  const pbox = (await push.boundingBox())!;
  const pushHit = await page.evaluate(
    ([x, y]) => document.elementFromPoint(x, y)?.getAttribute("data-testid"),
    [pbox.x + pbox.width / 2, pbox.y + pbox.height / 2],
  );
  const slurBox = (await page.getByTestId("piano-phrase-slur").boundingBox())!;
  const slurHit = await page.evaluate(
    ([x, y]) => document.elementFromPoint(x, y)?.getAttribute("data-testid"),
    [slurBox.x + slurBox.width / 2, slurBox.y + slurBox.height / 2],
  );
  await shot(page, "performance-phrase-buttons-agent-open");
  expect(pushHit).toBe("piano-phrase-push");
  expect(slurHit).toBe("piano-phrase-slur");
  await page.getByTestId("agent-buddy").click();

  await page.keyboard.press("Control+z");
  await expect
    .poll(async () => (await perf())[added.note_ids[0]]?.shift_ms)
    .toBeUndefined();

  // Slur joins each phrase's notes; a phrase's first note keeps its attack.
  await page.getByTestId("piano-phrase-slur").click();
  await expect
    .poll(async () => (await perf())[added.note_ids[1]]?.slur)
    .toBe(true);
  expect((await perf())[added.note_ids[3]]?.slur).toBe(true);
  expect((await perf())[added.note_ids[0]]?.slur).toBeUndefined();

  // "Play like… Balkan clarinet" adds that player's vibrato to every note.
  await page.getByTestId("piano-phrase-style").selectOption("balkan_clarinet");
  await expect
    .poll(async () => (await perf())[added.note_ids[0]] as { vibrato?: { rate_hz: number } })
    .toMatchObject({ vibrato: { rate_hz: 6.5 } });
  await expect(page.getByTestId("piano-phrase-style")).toHaveValue("");
  await expectNoRawError(page);
});
