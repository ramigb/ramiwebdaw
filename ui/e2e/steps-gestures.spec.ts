import { expect, test } from "@playwright/test";
import {
  cleanup,
  engine,
  expectNoRawError,
  freshDefaultProject,
} from "./firstTime.helpers";

// First-time-user stories for Rami's 2026-11-28 notes, with a real
// mouse on the live engine: drag a Browser sample onto a Steps row
// (pointer drag — HTML5 drops never reach Tauri's Windows webview),
// tap right-click to erase one step, click a step number to move the
// playhead, then box-select and Ctrl+A clips in the Playlist.

test.afterEach(async ({ page }) => cleanup(page));

test("steps: drag a sample onto a row, right-click erases, step numbers seek", async ({
  page,
}) => {
  await freshDefaultProject(page);
  await page.keyboard.press("F6");
  await expect(page.getByTestId("step-grid")).toBeVisible();

  // Drag "crash" from the Browser onto the snare row.
  await page.getByTestId("kit-sample-crash").scrollIntoViewIfNeeded();
  const from = await page.getByTestId("kit-sample-crash").boundingBox();
  const to = await page.getByTestId("step-row-38").boundingBox();
  expect(from && to).toBeTruthy();
  await page.mouse.move(from!.x + from!.width / 2, from!.y + from!.height / 2);
  await page.mouse.down();
  await page.mouse.move(to!.x + 40, to!.y + to!.height / 2, { steps: 12 });
  await expect(page.getByTestId("step-row-38")).toHaveClass(/drop-hover/);
  await page.mouse.up();
  await expect(page.getByTestId("pad-name-38")).toContainText("crash");

  // A right-click tap (no drag) erases the step it lands on.
  const cell = page.getByTestId("step-38-2");
  await cell.click();
  await expect(cell).toHaveAttribute("aria-pressed", "true");
  await cell.click({ button: "right" });
  await expect(cell).toHaveAttribute("aria-pressed", "false");

  // Step number 2 (beat 2 = tick 960) → playhead into the pattern's
  // first Playlist clip.
  const ctx = (await engine(page, { query: "get_context", args: {} })) as {
    project: { tracks: { clips: { type: string; start: number }[] }[] };
  };
  const starts = ctx.project.tracks
    .flatMap((t) => t.clips)
    .filter((c) => c.type === "pattern_clip")
    .map((c) => c.start);
  const first = Math.min(...starts);
  await page.getByTestId("beat-num-2").click();
  await expect
    .poll(async () => {
      const t = (await engine(page, { query: "get_transport", args: {} })) as {
        playhead_ticks: number;
      };
      return t.playhead_ticks;
    })
    .toBe(first + 960);
  await expectNoRawError(page);
});

test("playlist: drag on empty space box-selects clips, Ctrl+A selects all", async ({
  page,
}) => {
  await freshDefaultProject(page);
  const clip = page.locator("[data-clip-id]").first();
  await expect(clip).toBeVisible();
  // Ctrl+A works straight after opening, before any click.
  await page.keyboard.press("Control+a");
  await expect(clip).toHaveAttribute("aria-selected", "true");
  await freshDefaultProject(page);
  await expect(clip).toHaveAttribute("aria-selected", "false");
  const box = (await clip.boundingBox())!;

  // From empty lane space right of the clip, sweep back over it.
  await page.mouse.move(box.x + box.width + 60, box.y + box.height / 2);
  await page.mouse.down();
  await page.mouse.move(box.x + 4, box.y + box.height / 2, { steps: 10 });
  await expect(page.getByTestId("playlist-marquee")).toBeVisible();
  await page.mouse.up();
  await expect(page.getByTestId("playlist-marquee")).toHaveCount(0);
  await expect(clip).toHaveAttribute("aria-selected", "true");

  // A plain click on empty space clears; Ctrl+A selects every clip.
  await page.mouse.click(box.x + box.width + 60, box.y + box.height / 2);
  await expect(clip).toHaveAttribute("aria-selected", "false");
  await page.keyboard.press("Control+a");
  await expect(clip).toHaveAttribute("aria-selected", "true");
  await expectNoRawError(page);
});
