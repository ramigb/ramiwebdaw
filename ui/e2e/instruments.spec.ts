import { expect, test, type Page } from "@playwright/test";
import { rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

// Adding instruments from the Browser as a first-time user would: the
// new track is selected, the Instrument panel shows it with a next step,
// it already has a pattern + clip (Piano opens a grid, not an empty
// state), Slicer never surfaces a raw tool error, and clicking a track
// header switches the panel. Must match playwright.config.ts.
const WS_URL = process.env.RDAW_E2E_WS_URL ?? "ws://127.0.0.1:8766";

function engine(
  page: Page,
  req: { cmd?: string; query?: string; args: Record<string, unknown> },
): Promise<unknown> {
  return page.evaluate(
    ({ url, req }) =>
      new Promise<unknown>((resolve, reject) => {
        const ws = new WebSocket(url);
        ws.onopen = () => ws.send(JSON.stringify({ id: 1, ...req }));
        ws.onerror = () => reject(new Error(`websocket to ${url} failed`));
        ws.onmessage = (ev) => {
          const msg = JSON.parse(String(ev.data)) as {
            id?: number;
            ok?: boolean;
            value?: unknown;
            error?: { message?: string };
          };
          if (msg.id !== 1) return;
          ws.close();
          if (msg.ok) resolve(msg.value);
          else reject(new Error(msg.error?.message ?? "engine error"));
        };
      }),
    { url: WS_URL, req },
  );
}

/** A 0.5 s silent 16-bit mono WAV — enough for the Slicer to load. */
function writeSilentWav(file: string): void {
  const frames = 24_000;
  const b = new Uint8Array(44 + frames * 2);
  const dv = new DataView(b.buffer);
  const ascii = (off: number, t: string) => {
    for (let k = 0; k < t.length; k++) b[off + k] = t.charCodeAt(k);
  };
  ascii(0, "RIFF");
  dv.setUint32(4, 36 + frames * 2, true);
  ascii(8, "WAVEfmt ");
  dv.setUint32(16, 16, true);
  dv.setUint16(20, 1, true); // PCM
  dv.setUint16(22, 1, true); // mono
  dv.setUint32(24, 48_000, true);
  dv.setUint32(28, 96_000, true);
  dv.setUint16(32, 2, true);
  dv.setUint16(34, 16, true);
  ascii(36, "data");
  dv.setUint32(40, frames * 2, true);
  writeFileSync(file, b);
}

const selectedText = (page: Page, testId: string) =>
  page
    .getByTestId(testId)
    .evaluate((s: HTMLSelectElement) => s.options[s.selectedIndex]?.text);

test("Browser instruments land ready to use, Slicer guides instead of erroring", async ({
  page,
}) => {
  await page.goto("/");
  await engine(page, { cmd: "new_project", args: {} });
  await page.getByTestId("view-tab-playlist").click();

  // Melodic sampler: selected, explained, already playable.
  await page.getByTestId("browser-instrument-sampler_melodic").click();
  await expect(page.getByTestId("instrument-track")).toHaveText("Sampler");
  await expect(page.getByTestId("instrument-next")).toContainText("Piano (F7)");
  expect(await selectedText(page, "instrument-preset")).toBe("Melodic sampler");
  const ctx = (await engine(page, { query: "get_context", args: {} })) as {
    project: { tracks: { id: string; name: string; clips?: unknown[] }[] };
  };
  const sampler = ctx.project.tracks.find((t) => t.name === "Sampler")!;
  await expect(page.getByTestId(`track-header-${sampler.id}`)).toHaveAttribute(
    "data-selected",
    "",
  );
  expect(sampler.clips?.length).toBe(1);
  await page.getByTestId("view-tab-piano").click();
  await expect(page.getByTestId("piano-empty")).toHaveCount(0);
  await page.getByTestId("view-tab-playlist").click();

  // Slicer with no audio: a calm inline import step under the entry,
  // no error line, no track added.
  const before = ctx.project.tracks.length;
  await page.getByTestId("browser-instrument-slicer").click();
  const slicerRow = page.getByTestId("browser-slicer-row");
  await expect(slicerRow).toContainText("Pick one");
  await expect(slicerRow).not.toContainText("set_instrument");
  await expect(page.getByTestId("browser-track-error")).toHaveCount(0);
  const after = (await engine(page, { query: "get_context", args: {} })) as {
    project: { tracks: unknown[] };
  };
  expect(after.project.tracks.length).toBe(before);

  // Slicer with audio: a Slicer track chopping the latest import.
  const wav = join(tmpdir(), `rdaw-e2e-instruments-${Date.now()}.wav`);
  writeSilentWav(wav);
  try {
    await engine(page, { cmd: "import_audio", args: { path: wav } });
    // A real drop also adds a clip, which refreshes the mirror; this
    // side-channel import doesn't, so reload to see it.
    await page.reload();
    await page.getByTestId("browser-instrument-slicer").click();
    await expect(page.getByTestId("instrument-track")).toHaveText("Slicer");
    await expect(page.getByTestId("slicer-view")).toBeVisible();
    await expect(page.getByTestId("browser-track-error")).toHaveCount(0);
    await expect(page.getByTestId("browser-slicer-row")).toHaveCount(0);
  } finally {
    rmSync(wav, { force: true });
  }

  // A track header click switches the panel.
  const drums = ctx.project.tracks.find((t) => t.name === "Drums")!;
  await page
    .getByTestId(`track-header-${drums.id}`)
    .click({ position: { x: 120, y: 6 } });
  await expect(page.getByTestId("instrument-track")).toHaveText("Drums");
  await expect(page.getByTestId("instrument-next")).toContainText("Steps (F6)");
});
