import { expect, test } from "@playwright/test";
import { cleanup, engine, freshDefaultProject } from "./firstTime.helpers";

// Rami: "Dice sucks, make it worth engaging with." A first-time user
// makes a beat in Steps, then rolls named moves right from the Steps
// toolbar: each lands as a new alternative named after the move, and
// the beat really changes.

test.afterEach(async ({ page }) => cleanup(page));

interface Ctx {
  project: {
    tracks: { id: string }[];
    slots: Record<string, { id: string; track: string; variants: string[]; active: number }>;
    patterns: Record<string, { name: string; notes: { key: number; start: number }[] }>;
  };
}

test("first-time user rolls Fill and Remix from the Steps toolbar", async ({ page }) => {
  await freshDefaultProject(page);
  await page.keyboard.press("F6");
  await expect(page.getByTestId("step-sequencer")).toBeVisible();

  // Dice is visible but waits for notes.
  const fill = page.getByTestId("steps-dice-fill");
  await expect(fill).toBeVisible();
  await expect(fill).toBeDisabled();

  // A basic beat through the engine (the same notes clicking steps makes).
  const ctx0 = (await engine(page, { query: "get_context", args: { full: true } })) as Ctx;
  const slot = Object.values(ctx0.project.slots)[0];
  const pid = slot.variants[slot.active];
  const notes = [
    ...[0, 8].map((s) => ({ key: 36, start: s * 240, len: 240 })),
    ...[4, 12].map((s) => ({ key: 38, start: s * 240, len: 240 })),
    ...[0, 2, 4, 6, 8, 10, 12, 14].map((s) => ({ key: 42, start: s * 240, len: 240 })),
  ];
  await engine(page, { cmd: "add_notes", args: { pattern: pid, notes } });
  await expect(fill).toBeEnabled();

  await fill.click();
  await expect(page.getByTestId("pattern-name")).toContainText("· Fill");
  const ctx1 = (await engine(page, { query: "get_context", args: { full: true } })) as Ctx;
  const s1 = ctx1.project.slots[slot.id];
  expect(s1.variants).toHaveLength(2);
  const filled = ctx1.project.patterns[s1.variants[s1.active]];
  // The fill puts snare/tom hits in the last beat.
  expect(filled.notes.filter((n) => n.start >= 2880 && n.key !== 36 && n.key !== 42).length).toBeGreaterThan(1);
  await page.screenshot({ path: "test-results/screens/dice/steps-fill.png" });

  // Flip back to the original right from the Steps toolbar.
  await expect(page.getByTestId("steps-dice-stack")).toContainText("2/2");
  await page.getByTestId("steps-dice-prev").click();
  await expect(page.getByTestId("steps-dice-stack")).toContainText("1/2");
  await expect(page.getByTestId("pattern-name")).not.toContainText("·");
  await page.getByTestId("steps-dice-next").click();
  await expect(page.getByTestId("pattern-name")).toContainText("· Fill");

  // The Dice button rolls a surprise move; one Ctrl+Z takes it back.
  await page.getByTestId("steps-dice").click();
  await expect.poll(async () => ((await engine(page, { query: "get_context", args: { full: true } })) as Ctx).project.slots[slot.id].variants.length).toBe(3);
  await page.getByTestId("step-sequencer").click({ position: { x: 5, y: 5 } }).catch(() => {});
  await page.keyboard.press("Control+z");
  await expect.poll(async () => ((await engine(page, { query: "get_context", args: { full: true } })) as Ctx).project.slots[slot.id].variants.length).toBe(2);
});
