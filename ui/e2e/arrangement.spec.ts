import { expect, test, type Locator, type Page } from "@playwright/test";
import { rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { TICKS_PER_BAR } from "../src/position";

// The M5 gate story (done-when): an 8-bar arrangement with 2 patterns
// + 1 WAV + 2 sections, built on the real headless engine. The two
// patterns and the sections go in through real mouse gestures on the
// Playlist; the WAV arrives through the exact command sequence the
// Tauri drop handler sends (a browser can never hand the UI a real
// file path), then everything is proven by `get_context`/`get_transport`
// over a second ws connection — the UI mirror is not proof alone.
//
// Card C-108. The headless ws URL must match playwright.config.ts's
// VITE_RDAW_WS — the app's own transport resolves the same value.
const WS_URL = process.env.RDAW_E2E_WS_URL ?? "ws://127.0.0.1:8766";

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

/**
 * A 16-bit PCM mono 48 kHz WAV — RIFF header written by hand into a
 * Uint8Array, no deps. The tone is a 2.0 s 440 Hz sine at −6 dBFS; the
 * headless engine runs on this machine, so the temp path is a real
 * path it can import_audio.
 */
function writeSineWav(file: string): void {
  const rate = 48_000;
  const frames = rate * 2; // 2.0 s
  const amp = Math.round(32_767 * 10 ** (-6 / 20)); // −6 dBFS
  const dataLen = frames * 2;
  const b = new Uint8Array(44 + dataLen);
  const dv = new DataView(b.buffer);
  const ascii = (off: number, s: string) => {
    for (let i = 0; i < s.length; i++) b[off + i] = s.charCodeAt(i);
  };
  ascii(0, "RIFF");
  dv.setUint32(4, 36 + dataLen, true);
  ascii(8, "WAVE");
  ascii(12, "fmt ");
  dv.setUint32(16, 16, true); // fmt chunk size
  dv.setUint16(20, 1, true); // PCM
  dv.setUint16(22, 1, true); // mono
  dv.setUint32(24, rate, true);
  dv.setUint32(28, rate * 2, true); // byte rate
  dv.setUint16(32, 2, true); // block align
  dv.setUint16(34, 16, true); // bits per sample
  ascii(36, "data");
  dv.setUint32(40, dataLen, true);
  for (let i = 0; i < frames; i++) {
    const s = Math.round(amp * Math.sin((2 * Math.PI * 440 * i) / rate));
    dv.setInt16(44 + i * 2, Math.max(-32_768, Math.min(32_767, s)), true);
  }
  writeFileSync(file, b);
}

// The get_context/get_transport shapes this story asserts on
// (untrusted replies — checked field by field).
interface CtxClip {
  type: string;
  id: string;
  slot: string;
  audio?: string;
  start: number;
  len: number;
}
interface CtxTrack {
  id: string;
  name: string;
  clips: CtxClip[];
}
interface CtxSection {
  id: string;
  name: string;
  start: number;
  end: number;
}
interface Ctx {
  project: {
    tracks: CtxTrack[];
    slots: Record<
      string,
      { track?: string; variants?: string[]; active?: number }
    >;
    patterns: Record<string, { name?: string; length_ticks?: number }>;
    sections: CtxSection[];
    loop_region: { start: number; end: number } | null;
  };
}

test("arrangement 8 bars 2 patterns 1 wav 2 sections", async ({ page }) => {
  const wavPath = join(tmpdir(), `rdaw-e2e-${Date.now()}.wav`);
  writeSineWav(wavPath);
  try {
    await page.goto("/");

    // All specs share the run's one headless server: close any tx a
    // crashed turn left open, reset to the default project, and reload
    // so the mirror re-reads it.
    await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
    await engine(page, { cmd: "new_project", args: {} });
    await page.goto("/");

    const playlist = page.getByTestId("playlist");
    await expect(playlist).toBeVisible();
    const ticksPerPx = Number(await playlist.getAttribute("data-ticks-per-px"));
    expect(ticksPerPx).toBeGreaterThan(0);
    const px = (ticks: number) => ticks / ticksPerPx;

    const lanes = page.locator("[data-testid^='playlist-lane-']");
    await expect(lanes).toHaveCount(1);
    // Clip bodies only — the edge/link spans share the testid prefix
    // but carry no data-start.
    const clipsIn = (lane: Locator) =>
      lane.locator(
        ".pl-lane-clips [data-testid^='playlist-clip-'][data-start]",
      );

    // Setup gesture: the default project plants a clip at bar 1 —
    // remove it with a real gesture so the arrangement is only this
    // story's clips.
    const drumsLane = lanes.first();
    const drumsArea = drumsLane.locator(".pl-lane-clips");
    const drumsClips = clipsIn(drumsLane);
    await drumsClips.first().click();
    await page.keyboard.press("Delete");
    await expect(drumsClips).toHaveCount(0);

    // Pattern 1: double-click the empty Drums lane at bar 1 → a 1-bar
    // clip on the track's existing pattern (bar snap → tick 0).
    const drumsBox = (await drumsArea.boundingBox())!;
    await page.mouse.dblclick(
      drumsBox.x + px(TICKS_PER_BAR / 2),
      drumsBox.y + 24,
    );
    await expect(drumsClips).toHaveCount(1);
    const clipA = drumsClips.first();
    await expect(clipA).toHaveAttribute("data-start", "0");
    await expect(clipA).toHaveAttribute("data-len", String(TICKS_PER_BAR));

    // Pattern 2: the Browser's Instruments list adds a Synth track
    // that comes with a pattern and a bar-1 clip; that clip is removed
    // and a lane double-click at bar 5 places the pattern as clip B.
    await page.getByTestId("browser-instrument-synth_basic").click();
    await expect(lanes).toHaveCount(2);
    const lane2 = lanes.nth(1);
    const lane2Clips = clipsIn(lane2);
    await expect(lane2Clips).toHaveCount(1);
    await lane2Clips.first().click();
    await page.keyboard.press("Delete");
    await expect(lane2Clips).toHaveCount(0);
    const box2 = (await lane2.locator(".pl-lane-clips").boundingBox())!;
    await page.mouse.dblclick(
      box2.x + px(4 * TICKS_PER_BAR + TICKS_PER_BAR / 2),
      box2.y + 24,
    );
    const clipB = lane2Clips.first();
    await expect(clipB).toHaveAttribute(
      "data-start",
      String(4 * TICKS_PER_BAR),
    );
    const clipBId = (await clipB.getAttribute("data-testid"))!.slice(
      "playlist-clip-".length,
    );

    // Stretch clip B to four bars — its end lands at 8 bars
    // (30 720 ticks), the arrangement's last tick. One trim_clip.
    const edgeR = page.getByTestId(`playlist-clip-${clipBId}-edge-r`);
    const eb = (await edgeR.boundingBox())!;
    await page.mouse.move(eb.x + eb.width / 2, eb.y + eb.height / 2);
    await page.mouse.down();
    await page.mouse.move(
      eb.x + eb.width / 2 + px(3 * TICKS_PER_BAR),
      eb.y + eb.height / 2,
      { steps: 10 },
    );
    await page.mouse.up();
    await expect(clipB).toHaveAttribute("data-len", String(4 * TICKS_PER_BAR));

    // The WAV: a browser drop event never carries a real file path,
    // so the test sends the same command sequence the Tauri drop
    // handler dispatches (audioDrop.ts): import → one new audio track
    // → clip at bar 5, inside one undo group.
    await engine(page, {
      cmd: "begin_tx",
      args: { label: "Drop audio" },
    });
    const audioId = (
      (await engine(page, {
        cmd: "import_audio",
        args: { path: wavPath },
      })) as { audio_id: string }
    ).audio_id;
    const audioTrackId = (
      (await engine(page, {
        cmd: "add_track",
        args: { kind: "audio" },
      })) as { track_id: string }
    ).track_id;
    const audioClipId = (
      (await engine(page, {
        cmd: "add_audio_clip",
        args: {
          track: audioTrackId,
          audio: audioId,
          start: 4 * TICKS_PER_BAR,
        },
      })) as { clip_id: string }
    ).clip_id;
    await engine(page, { cmd: "end_tx", args: {} });

    // The imported clip renders on the new lane as an audio clip with
    // its waveform (audio_peaks decoded the file).
    await expect(lanes).toHaveCount(3);
    const audioClipEl = page.getByTestId(`playlist-clip-${audioClipId}`);
    await expect(audioClipEl).toHaveAttribute("data-kind", "audio");
    await expect(audioClipEl).toHaveAttribute(
      "data-start",
      String(4 * TICKS_PER_BAR),
    );
    await expect(page.getByTestId(`playlist-wave-${audioClipId}`)).toHaveCount(
      1,
    );

    // Sections through the UI: "+ Section" covers the loop region, so
    // drag the ruler to [0, 4 bars) → + Section → "Intro", then
    // [4 bars, 8 bars) → + Section → "Drop".
    const ruler = page.getByTestId("playlist-ruler");
    const rulerBox = (await ruler.boundingBox())!;
    const dragRuler = async (fromTick: number, toTick: number) => {
      const y = rulerBox.y + rulerBox.height / 2;
      await page.mouse.move(rulerBox.x + px(fromTick), y);
      await page.mouse.down();
      await page.mouse.move(rulerBox.x + px(toTick), y, { steps: 8 });
      await page.mouse.up();
      // "+ Section" reads the UI mirror's loop: wait until the loop
      // element shows the new range before clicking it.
      await expect
        .poll(async () => {
          const b = await page.getByTestId("playlist-loop").boundingBox();
          return b === null ? null : Math.round(b.x - rulerBox.x - px(fromTick));
        })
        .toBe(0);
    };
    const sectionEls = page.locator(
      "[data-testid^='playlist-section-'][data-start]",
    );
    const renameSection = async (section: Locator, name: string) => {
      await section.locator(".pl-section-name").dblclick();
      const input = section.locator("input.pl-section-input");
      await input.fill(name);
      await input.press("Enter");
      await expect(section.locator(".pl-section-name")).toHaveText(name);
    };

    await dragRuler(0, 4 * TICKS_PER_BAR);
    await expect(page.getByTestId("playlist-loop")).toBeVisible();
    await page.getByTestId("playlist-add-section").click();
    await expect(sectionEls).toHaveCount(1);

    await dragRuler(4 * TICKS_PER_BAR, 8 * TICKS_PER_BAR);
    await page.getByTestId("playlist-add-section").click();
    await expect(sectionEls).toHaveCount(2);

    const intro = sectionEls.nth(0);
    const drop = sectionEls.nth(1);
    await expect(intro).toHaveAttribute("data-start", "0");
    await expect(intro).toHaveAttribute("data-end", String(4 * TICKS_PER_BAR));
    await expect(drop).toHaveAttribute("data-start", String(4 * TICKS_PER_BAR));
    await expect(drop).toHaveAttribute("data-end", String(8 * TICKS_PER_BAR));
    await renameSection(intro, "Intro");
    await renameSection(drop, "Drop");

    // Clicking a section loops its range — proven on the engine's
    // transport, not the mirror.
    await intro.click();
    const tr = (await engine(page, {
      query: "get_transport",
      args: {},
    })) as { loop_region: { start: number; end: number } | null };
    expect(tr.loop_region).toEqual({ start: 0, end: 4 * TICKS_PER_BAR });

    // Engine truth over a second ws connection (`full` keeps the
    // reply from being size-capped).
    const ctx = (await engine(page, {
      query: "get_context",
      args: { full: true },
    })) as Ctx;
    const tracks = ctx.project.tracks;
    console.log(
      "get_context tracks:",
      JSON.stringify(
        tracks.map((t) => ({ id: t.id, name: t.name, clips: t.clips })),
      ),
    );
    expect(tracks).toHaveLength(3);

    const allClips = tracks.flatMap((t) => t.clips);
    const patternClips = allClips.filter((c) => c.type === "pattern_clip");
    const audioClips = allClips.filter((c) => c.type === "audio_clip");

    // Exactly 2 distinct patterns used by the arrangement's pattern
    // clips (each clip's slot resolves to a pattern id).
    const patternOf = (c: CtxClip) => {
      const slot = ctx.project.slots[c.slot];
      return slot?.variants?.[slot.active ?? 0];
    };
    expect(patternClips.length).toBeGreaterThan(0);
    expect(new Set(patternClips.map(patternOf)).size).toBe(2);
    expect(Object.keys(ctx.project.patterns)).toHaveLength(2);

    // Exactly 1 audio clip, and its active take plays the imported id.
    expect(audioClips).toHaveLength(1);
    expect(audioClips[0].id).toBe(audioClipId);
    expect(audioClips[0].audio).toBe(audioId);

    // Exactly 2 sections: "Intro" [0, 4 bars) and "Drop" [4, 8 bars).
    const secs = [...ctx.project.sections].sort((a, b) => a.start - b.start);
    expect(secs).toHaveLength(2);
    expect(secs[0].name).toBe("Intro");
    expect(secs[0].start).toBe(0);
    expect(secs[0].end).toBe(4 * TICKS_PER_BAR);
    expect(secs[1].name).toBe("Drop");
    expect(secs[1].start).toBe(4 * TICKS_PER_BAR);
    expect(secs[1].end).toBe(8 * TICKS_PER_BAR);

    // The arrangement covers exactly 8 bars.
    expect(Math.max(...allClips.map((c) => c.start + c.len))).toBe(
      8 * TICKS_PER_BAR,
    );

    // Leave the shared engine as found — fresh default project — so
    // later specs see their clean slate.
    await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
    await engine(page, { cmd: "new_project", args: {} });
  } finally {
    rmSync(wavPath, { force: true });
  }
});
