import { expect, test } from "@playwright/test";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  cleanup,
  engine,
  expectMenuInViewport,
  expectNoRawError,
} from "./firstTime.helpers";

declare module "node:fs" {
  export function mkdtempSync(prefix: string): string;
  export function rmSync(
    path: string,
    options?: { force?: boolean; recursive?: boolean },
  ): void;
}

const BAR = 3840;

interface Ctx {
  project: {
    tracks: {
      id: string;
      name: string;
      kind?: { type?: string };
      clips: { type: string; id: string; start: number }[];
    }[];
  };
}

const getContext = (page: Parameters<typeof engine>[0]) =>
  engine(page, { query: "get_context", args: { full: true } }) as Promise<Ctx>;

/** 0.6 s, 48 kHz mono 16-bit WAV: a single C4 note with 6 decaying harmonics. */
function singleNoteWav(): Uint8Array {
  const sr = 48_000;
  const frames = Math.round(sr * 0.6);
  const f0 = 261.6256;
  const data = frames * 2;
  const buf = new Uint8Array(44 + data);
  const v = new DataView(buf.buffer);
  const w = (o: number, s: string) => {
    for (let i = 0; i < s.length; i++) buf[o + i] = s.charCodeAt(i);
  };
  w(0, "RIFF");
  v.setUint32(4, 36 + data, true);
  w(8, "WAVE");
  w(12, "fmt ");
  v.setUint32(16, 16, true);
  v.setUint16(20, 1, true);
  v.setUint16(22, 1, true);
  v.setUint32(24, sr, true);
  v.setUint32(28, sr * 2, true);
  v.setUint16(32, 2, true);
  v.setUint16(34, 16, true);
  w(36, "data");
  v.setUint32(40, data, true);
  for (let i = 0; i < frames; i++) {
    const t = i / sr;
    let s = 0;
    for (let k = 1; k <= 6; k++) {
      const amp = 0.45 / k;
      const tau = 0.45 / (1 + 0.25 * (k - 1));
      s += amp * Math.exp(-t / tau) * Math.sin(2 * Math.PI * k * f0 * t);
    }
    const clamped = Math.max(-0.95, Math.min(0.95, s));
    v.setInt16(44 + i * 2, Math.round(clamped * 32767), true);
  }
  return buf;
}

test.describe("Sound sculpt: Phase 1 — resynthesize a one-note sample", () => {
  let tmpDir: string;
  let wavPath: string;

  test.beforeAll(() => {
    tmpDir = mkdtempSync(join(tmpdir(), "rdaw-e2e-resynth-"));
    wavPath = join(tmpDir, "piano_c4.wav");
    writeFileSync(wavPath, singleNoteWav());
  });

  test.afterAll(() => {
    rmSync(tmpDir, { recursive: true, force: true });
  });

  test("right-click clip -> Resynthesize note lands a Resynth track in one undo step", async ({
    page,
  }) => {
    await page.goto("/");
    await expect(page.getByTestId("playlist")).toBeVisible({
      timeout: 15_000,
    });

    try {
      // Seed a one-note audio clip on the timeline.
      const imp = (await engine(page, {
        cmd: "import_audio",
        args: { path: wavPath },
      })) as { audio_id: string };
      const tr = (await engine(page, {
        cmd: "add_track",
        args: { kind: "audio", name: "Piano Note" },
      })) as { track_id: string };
      const clip = (await engine(page, {
        cmd: "add_audio_clip",
        args: { track: tr.track_id, audio: imp.audio_id, start: BAR },
      })) as { clip_id: string };

      const clipEl = page.getByTestId(`playlist-clip-${clip.clip_id}`);
      await expect(clipEl).toBeVisible({ timeout: 10_000 });

      // Right-click opens the clip menu; hit-test it so no panel clips it.
      await clipEl.click({ button: "right" });
      const menu = page.getByTestId("clip-menu");
      await expect(menu).toBeVisible();
      await expectMenuInViewport(page, menu);

      const resynthItem = page.getByTestId("clip-menu-resynth");
      await expect(resynthItem).toBeVisible();
      await expectMenuInViewport(page, resynthItem);
      await resynthItem.click();

      // Wait for the new "Resynth: piano_c4" track to appear.
      await expect
        .poll(async () => {
          const ctx = await getContext(page);
          return ctx.project.tracks.some((t) =>
            t.name.startsWith("Resynth: piano_c4"),
          );
        })
        .toBe(true);

      await expectNoRawError(page);

      // Toolbar button is also visible when the clip is selected.
      await expect(page.getByTestId("clip-resynth")).toBeVisible();

      // One undo removes the Resynth track.
      await engine(page, { cmd: "undo", args: {} });
      await expect
        .poll(async () => {
          const ctx = await getContext(page);
          return ctx.project.tracks.some((t) =>
            t.name.startsWith("Resynth: piano_c4"),
          );
        })
        .toBe(false);
    } finally {
      await cleanup(page);
    }
  });

  test("Phase 2: right-click clip -> Play as instrument creates playable Resynth instrument track", async ({
    page,
  }) => {
    await page.goto("/");
    await expect(page.getByTestId("playlist")).toBeVisible({
      timeout: 15_000,
    });

    try {
      const imp = (await engine(page, {
        cmd: "import_audio",
        args: { path: wavPath },
      })) as { audio_id: string };
      const tr = (await engine(page, {
        cmd: "add_track",
        args: { kind: "audio", name: "Piano Note" },
      })) as { track_id: string };
      const clip = (await engine(page, {
        cmd: "add_audio_clip",
        args: { track: tr.track_id, audio: imp.audio_id, start: BAR },
      })) as { clip_id: string };

      const clipEl = page.getByTestId(`playlist-clip-${clip.clip_id}`);
      await expect(clipEl).toBeVisible({ timeout: 10_000 });

      await clipEl.click({ button: "right" });
      const menu = page.getByTestId("clip-menu");
      await expect(menu).toBeVisible();
      await expectMenuInViewport(page, menu);

      const instItem = page.getByTestId("clip-menu-resynth-instrument");
      await expect(instItem).toBeVisible();
      await expectMenuInViewport(page, instItem);
      await instItem.click();

      await expect(page.getByTestId("resynth-panel")).toBeVisible({
        timeout: 10_000,
      });
      await expectNoRawError(page);

      // Verify instrument track exists and one undo removes it.
      await expect
        .poll(async () => {
          const ctx = await getContext(page);
          return ctx.project.tracks.some(
            (t) =>
              t.name.startsWith("Resynth: piano_c4") &&
              t.kind?.type === "instrument",
          );
        })
        .toBe(true);

      await engine(page, { cmd: "undo", args: {} });
      await expect
        .poll(async () => {
          const ctx = await getContext(page);
          return ctx.project.tracks.some(
            (t) =>
              t.name.startsWith("Resynth: piano_c4") &&
              t.kind?.type === "instrument",
          );
        })
        .toBe(false);
    } finally {
      await cleanup(page);
    }
  });

  test("Phase 3: sculpt partials on canvas, adjust brightness/decay/freeze, undo in one step", async ({
    page,
  }) => {
    await page.goto("/");
    await expect(page.getByTestId("playlist")).toBeVisible({
      timeout: 15_000,
    });

    try {
      const imp = (await engine(page, {
        cmd: "import_audio",
        args: { path: wavPath },
      })) as { audio_id: string };
      const built = (await engine(page, {
        cmd: "resynth_instrument",
        args: { audio: imp.audio_id },
      })) as { track_id: string };
      await engine(page, {
        cmd: "show",
        args: { view: "playlist", target: built.track_id },
      });

      const panel = page.getByTestId("resynth-panel");
      await expect(panel).toBeVisible({ timeout: 10_000 });

      // 1. Paint on the partial canvas (drag commits once on pointerup).
      const canvas = page.getByTestId("resynth-partials-canvas");
      await expect(canvas).toBeVisible();
      const box = (await canvas.boundingBox())!;
      await page.mouse.move(box.x + 15, box.y + 8);
      await page.mouse.down();
      await page.mouse.move(box.x + 60, box.y + box.height - 6);
      await page.mouse.up();

      // 2. Adjust brightness slider (fill fires input + change).
      const bright = page.getByTestId("resynth-brightness");
      await bright.fill("6");

      // 3. Toggle freeze on.
      await page.getByTestId("resynth-freeze-toggle").click();
      await expect(page.getByTestId("resynth-freeze-sec")).toBeVisible();

      await expectNoRawError(page);

      // Verify doc reflects brightness = 6 and freeze_sec != null.
      await expect
        .poll(async () => {
          const ctx = (await getContext(page)) as {
            project: {
              tracks: {
                id: string;
                kind?: {
                  instrument?: {
                    model?: { brightness?: number; freeze_sec?: number | null };
                  };
                };
              }[];
            };
          };
          const m = ctx.project.tracks.find((t) => t.id === built.track_id)
            ?.kind?.instrument?.model;
          return m?.brightness === 6 && m?.freeze_sec !== null;
        })
        .toBe(true);

      // Undo unfreezes in one step.
      await engine(page, { cmd: "undo", args: {} });
      await expect(page.getByTestId("resynth-freeze-sec")).toBeHidden();
    } finally {
      await cleanup(page);
    }
  });

  test("Phase 4: match Osmium to a target note from the Instrument panel", async ({
    page,
  }) => {
    await page.goto("/");
    await expect(page.getByTestId("playlist")).toBeVisible({
      timeout: 15_000,
    });

    try {
      const imp = (await engine(page, {
        cmd: "import_audio",
        args: { path: wavPath },
      })) as { audio_id: string };
      const tr = (await engine(page, {
        cmd: "add_track",
        args: {
          kind: "instrument",
          instrument_preset: "osmium",
          name: "Osmium Fit",
        },
      })) as { track_id: string };
      await engine(page, {
        cmd: "show",
        args: { view: "playlist", target: tr.track_id },
      });

      const matchRow = page.getByTestId("osmium-match-row");
      await expect(matchRow).toBeVisible({ timeout: 10_000 });

      await page.getByTestId("osmium-match-target").selectOption(imp.audio_id);
      await page.getByTestId("osmium-match-btn").click();

      const status = page.getByTestId("osmium-match-status");
      await expect(status).toBeVisible({ timeout: 20_000 });
      await expect(status).toContainText("Matched Osmium");
      await expectNoRawError(page);
    } finally {
      await cleanup(page);
    }
  });
});
