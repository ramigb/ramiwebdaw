import { expect, test, type Page } from "@playwright/test";
import { engine } from "./firstTime.helpers";

// First-time-user story: a melody written on a Piano track should play on
// the Guitar instead. Drag the clip down onto the Guitar lane — it lands
// there and stays put (no bounce back to the Piano on release) — then
// Copy it, click the Piano lane and Paste so both tracks play it.

interface Ctx {
  project: {
    tracks: { id: string; name: string; clips: { id: string; slot?: string; start: number }[] }[];
    slots: Record<string, { track: string; variants: string[]; active: number }>;
    patterns: Record<string, { notes: unknown[] }>;
  };
}

const ctx = (page: Page) =>
  engine(page, { query: "get_context", args: { full: true } }) as Promise<Ctx>;

/** The button is on screen and nothing covers its center. */
async function hitTest(page: Page, testid: string) {
  const box = (await page.getByTestId(testid).boundingBox())!;
  const hit = await page.evaluate(
    ({ x, y, id }) =>
      document.elementFromPoint(x, y)?.closest(`[data-testid="${id}"]`) !== null,
    { x: box.x + box.width / 2, y: box.y + box.height / 2, id: testid },
  );
  expect(hit, `${testid} is clickable`).toBe(true);
}

test("move notes from piano to guitar by drag, then copy/paste back", async ({ page }) => {
  await page.goto("/");
  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} });
  const add = async (name: string) =>
    ((await engine(page, { cmd: "add_track", args: { kind: "instrument", name } })) as {
      track_id: string;
    }).track_id;
  const piano = await add("Piano");
  const guitar = await add("Guitar");
  const { pattern_id } = (await engine(page, {
    cmd: "create_pattern",
    args: { track: piano, name: "Melody" },
  })) as { pattern_id: string };
  await engine(page, {
    cmd: "add_notes",
    args: { pattern: pattern_id, notes: [{ key: 60, start: 0, len: 480 }, { key: 64, start: 960, len: 480 }] },
  });
  const { clip_id: clip } = (await engine(page, {
    cmd: "add_pattern_clip",
    args: { track: piano, pattern: pattern_id, start: 0 },
  })) as { clip_id: string };
  await page.goto("/");

  const laneOf = (track: string) =>
    page.locator(`[data-testid="playlist-lane-${track}"] .pl-lane-clips`);
  const body = page.locator(`[data-clip-id="${clip}"]`);
  await expect(body).toBeVisible();

  // Drag the clip from the Piano lane down onto the Guitar lane.
  const from = (await body.boundingBox())!;
  const to = (await laneOf(guitar).boundingBox())!;
  await page.mouse.move(from.x + 20, from.y + from.height / 2);
  await page.mouse.down();
  await page.mouse.move(from.x + 22, to.y + to.height / 2, { steps: 8 });
  await page.mouse.up();
  // Right after release the clip already sits in the Guitar lane.
  const after = (await body.boundingBox())!;
  expect(after.y).toBeGreaterThanOrEqual(to.y - 2);
  await expect(laneOf(guitar).locator(`[data-clip-id="${clip}"]`)).toBeVisible();

  let c = await ctx(page);
  const g = c.project.tracks.find((t) => t.id === guitar)!;
  expect(g.clips.map((x) => x.id)).toEqual([clip]);
  expect(c.project.tracks.find((t) => t.id === piano)!.clips).toHaveLength(0);
  const slot = c.project.slots[g.clips[0].slot!];
  expect(slot.track).toBe(guitar);
  expect(c.project.patterns[slot.variants[slot.active]].notes).toHaveLength(2);

  // Copy it, click the empty Piano lane, Paste: lands at the playhead (0).
  await body.click();
  await hitTest(page, "clip-copy");
  await page.getByTestId("clip-copy").click();
  const pl = (await laneOf(piano).boundingBox())!;
  await page.mouse.click(pl.x + 400, pl.y + pl.height / 2);
  await hitTest(page, "clip-paste");
  await page.getByTestId("clip-paste").click();
  await expect(laneOf(piano).locator(".pl-clip")).toHaveCount(1);
  c = await ctx(page);
  const pc = c.project.tracks.find((t) => t.id === piano)!.clips;
  expect(pc).toHaveLength(1);
  expect(pc[0].start).toBe(0);
  expect(c.project.slots[pc[0].slot!].track).toBe(piano);
  await expect(page.getByTestId("playlist").locator(".field-error")).toHaveCount(0);
});
