import { expect, test, type Page } from "@playwright/test";
import { rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { TICKS_PER_STEP } from "../src/position";

// M8 hero story (done-when): a slicer track auto-slices a break by
// transients from the Slicer view in the detail strip, and every slice
// plays from its step row. Setup (import, track, pattern, opening
// Steps) goes through the engine ws helper — the real user gestures
// start at the Auto-slice button. Truth is re-read over a second ws
// connection (get_pattern markers + rendered onsets), never from the
// UI mirror alone.
//
// The headless ws URL must match playwright.config.ts's VITE_RDAW_WS —
// the app's own transport resolves the same value.
const WS_URL = process.env.RDAW_E2E_WS_URL ?? "ws://127.0.0.1:8766";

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

/** The four burst times the fixture WAV plants, in seconds. */
const CLICK_SECS = [0.2, 0.7, 1.2, 1.7];

/**
 * A 16-bit PCM mono 48 kHz WAV, 2.0 s: exponentially decaying noise
 * bursts (5 ms, 1.5 ms decay) at CLICK_SECS over a −70 dBFS hash-noise
 * floor — the fixture crates/core/tests/slicer.rs
 * `auto_slice_transients_within_5ms` proves lands exactly one onset per
 * hit within ~1 ms. (Steady bursts double-count: a constant-amplitude
 * gate-off splashes the spectrum into a second fake onset, and a slow
 * decay keeps feeding the flux.)
 */
function writeClicksWav(file: string): void {
  const rate = 48_000;
  const frames = rate * 2; // 2.0 s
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
  dv.setUint32(16, 16, true);
  dv.setUint16(20, 1, true);
  dv.setUint16(22, 1, true);
  dv.setUint32(24, rate, true);
  dv.setUint32(28, rate * 2, true);
  dv.setUint16(32, 2, true);
  dv.setUint16(34, 16, true);
  ascii(36, "data");
  dv.setUint32(40, dataLen, true);
  // −70 dBFS floor, then the clicks on top — same hashing as
  // write_hits_wav in crates/core/tests/slicer.rs.
  const pcm = new Float64Array(frames);
  for (let i = 0; i < frames; i++) {
    const h = Math.imul(i >>> 0, 2654435761) >>> 0;
    pcm[i] = 3.16e-4 * ((h >>> 8) / 8388608 - 1);
  }
  const amps = [0.8, 0.6, 0.7, 0.5];
  const burst = Math.round(rate * 0.005); // 5 ms
  for (const [k, t] of CLICK_SECS.entries()) {
    const s0 = Math.round(t * rate);
    for (let i = 0; i < burst && s0 + i < frames; i++) {
      const h = (Math.imul(i >>> 0, 747796405) + k) >>> 0;
      const n = (h >>> 8) / 8388608 - 1;
      pcm[s0 + i] += amps[k] * n * Math.exp(-i / 72);
    }
  }
  for (let i = 0; i < frames; i++) {
    const s = Math.max(-1, Math.min(1, pcm[i]));
    dv.setInt16(44 + i * 2, Math.round(s * 32_767), true);
  }
  writeFileSync(file, b);
}

interface CtxNote {
  key: number;
  start: number;
}
interface PatternReply {
  pattern: { id: string; notes?: CtxNote[] };
}
interface CtxReply {
  project: { tempo_bpm: number };
}

test("slicer auto-slice plays from steps", async ({ page }) => {
  const wavPath = join(tmpdir(), `rdaw-e2e-slicer-${Date.now()}.wav`);
  writeClicksWav(wavPath);
  try {
    await page.goto("/");

    // All specs share the run's one headless server: close any tx a
    // crashed turn left open and reset to the default project.
    await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
    await engine(page, { cmd: "new_project", args: {} });
    await page.goto("/");
    await expect(page.getByTestId("playlist")).toBeVisible();

    // Setup over the ws helper: import the break, one instrument
    // track, a 1-bar pattern placed at 0, Steps opened on the pattern.
    // The slicer swap itself is a user gesture: pick the Slicer
    // preset in the strip, then the file in its Source select — that
    // pick dispatches the one set_instrument.
    const audioId = (
      (await engine(page, {
        cmd: "import_audio",
        args: { path: wavPath },
      })) as { audio_id: string }
    ).audio_id;
    const trackId = (
      (await engine(page, {
        cmd: "add_track",
        args: { kind: "instrument" },
      })) as { track_id: string }
    ).track_id;
    const patternId = (
      (await engine(page, {
        cmd: "create_pattern",
        args: { track: trackId },
      })) as { pattern_id: string }
    ).pattern_id;
    await engine(page, {
      cmd: "add_pattern_clip",
      args: { track: trackId, pattern: patternId, start: 0 },
    });
    await engine(page, {
      cmd: "show",
      args: { view: "steps", target: patternId },
    });

    // IN THE UI: Slicer preset, then the imported file as Source.
    // Wait for Steps first — it proves the mirror applied `show`, so
    // the strip targets the new track and not the default project's
    // first instrument track.
    await expect(page.getByTestId("step-sequencer")).toBeVisible();
    await page.getByTestId("instrument-preset").selectOption("slicer");
    await page.getByTestId("slicer-audio-pick").selectOption(audioId);

    // The detail strip swaps in the Slicer view for the open
    // pattern's track.
    const view = page.getByTestId("slicer-view");
    await expect(view).toBeVisible();

    // IN THE UI: pick transients and click Auto-slice — one
    // auto_slice command writes the four onset markers.
    await page.getByTestId("slicer-method").selectOption("transients");
    await page.getByTestId("slicer-auto-slice").click();

    // data-markers is the mirror of markers_sec: four markers, each
    // within ±5 ms of a burst time.
    const markers = async () =>
      ((await view.getAttribute("data-markers")) ?? "")
        .split(",")
        .filter((s) => s !== "")
        .map(Number);
    await expect.poll(markers).toHaveLength(CLICK_SECS.length);
    const got = await markers();
    for (let i = 0; i < CLICK_SECS.length; i++) {
      expect(
        Math.abs(got[i] - CLICK_SECS[i]),
        `marker ${i} should be within 5 ms of ${CLICK_SECS[i]}s`,
      ).toBeLessThanOrEqual(0.005);
    }

    // C-173: a clicked marker takes keyboard focus, so a Delete
    // keypress removes it — one set_slice_markers without it.
    await page.getByTestId("slice-marker-0").click();
    await expect(page.getByTestId("slice-marker-0")).toBeFocused();
    await page.keyboard.press("Delete");
    await expect.poll(markers).toHaveLength(CLICK_SECS.length - 1);

    // The step rows below need all four slices: undo through the UI
    // puts the deleted marker back.
    await page.getByTestId("undo-button").click();
    await expect.poll(markers).toHaveLength(CLICK_SECS.length);

    // Steps shows one row per slice (root key 36 + i). Toggle a step
    // on each of the four slice rows — none at step 0: onset
    // detection can't call a transient at t=0 (no quiet baseline
    // before it, so the adaptive threshold swallows the peak).
    const STEPS = [4, 8, 12, 15];
    const stepOf = (i: number) => STEPS[i];
    for (let i = 0; i < CLICK_SECS.length; i++) {
      await page.getByTestId(`step-${36 + i}-${stepOf(i)}`).click();
    }

    // Truth over the wire: the pattern now holds notes at keys
    // root..root+3 — every slice triggers from its row.
    const pattern = (await engine(page, {
      query: "get_pattern",
      args: { pattern: patternId },
    })) as PatternReply;
    const notes = pattern.pattern.notes ?? [];
    for (let i = 0; i < CLICK_SECS.length; i++) {
      expect(
        notes.some(
          (n) => n.key === 36 + i && n.start === stepOf(i) * TICKS_PER_STEP,
        ),
        `no note at key ${36 + i} step ${stepOf(i)}`,
      ).toBe(true);
    }

    // …and they sound: an offline render of the track has level and
    // an onset at each played step (the slice's click).
    const tempo = (
      (await engine(page, { query: "get_context", args: {} })) as CtxReply
    ).project.tempo_bpm;
    const stepSec = (TICKS_PER_STEP / 960) * (60 / tempo);
    const rendered = (await engine(page, {
      query: "render_and_analyze",
      args: {
        features: ["peak_db", "duration", "onsets"],
        tracks: [trackId],
      },
    })) as { peak_db?: unknown; onsets?: unknown };
    expect(
      typeof rendered.peak_db === "number" && Number.isFinite(rendered.peak_db),
      `render has a level: ${JSON.stringify(rendered)}`,
    ).toBe(true);
    const onsets = Array.isArray(rendered.onsets)
      ? (rendered.onsets as number[])
      : [];
    for (let i = 0; i < CLICK_SECS.length; i++) {
      const t = stepOf(i) * stepSec;
      expect(
        onsets.some((o) => Math.abs(o - t) <= 0.005),
        `no rendered onset within 5 ms of step time ${t}s in ${JSON.stringify(onsets)}`,
      ).toBe(true);
    }

    // Leave the shared engine as found — fresh default project — so
    // later specs see their clean slate.
    await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
    await engine(page, { cmd: "new_project", args: {} });
  } finally {
    rmSync(wavPath, { force: true });
  }
});

// M14.5 layout story (C-313): at 1280x720 the docked Slicer panel is a
// two-row layout — every control on one row (Source, Import…, Slice
// mode, sensitivity, Auto-slice, Convert to kit), the marker waveform
// full-width below — so "Convert to kit" is fully on screen and
// clickable, and no Hum button shows on a Slicer.
test("slicer panel fits: Convert to kit and Auto-slice fully in view at 1280x720", async ({
  page,
}) => {
  const wavPath = join(tmpdir(), `rdaw-e2e-slicer-fit-${Date.now()}.wav`);
  writeClicksWav(wavPath);
  try {
    await page.setViewportSize({ width: 1280, height: 720 });
    await page.goto("/");

    // All specs share the run's one headless server: close any tx a
    // crashed turn left open and reset to the default project.
    await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
    await engine(page, { cmd: "new_project", args: {} });
    await page.goto("/");
    await expect(page.getByTestId("playlist")).toBeVisible();

    // Setup over the ws helper, same as the auto-slice story; the
    // slicer swap itself goes through the preset + Source picks.
    const audioId = (
      (await engine(page, {
        cmd: "import_audio",
        args: { path: wavPath },
      })) as { audio_id: string }
    ).audio_id;
    const trackId = (
      (await engine(page, {
        cmd: "add_track",
        args: { kind: "instrument" },
      })) as { track_id: string }
    ).track_id;
    const patternId = (
      (await engine(page, {
        cmd: "create_pattern",
        args: { track: trackId },
      })) as { pattern_id: string }
    ).pattern_id;
    await engine(page, {
      cmd: "add_pattern_clip",
      args: { track: trackId, pattern: patternId, start: 0 },
    });
    await engine(page, {
      cmd: "show",
      args: { view: "steps", target: patternId },
    });

    await expect(page.getByTestId("step-sequencer")).toBeVisible();
    await page.getByTestId("instrument-preset").selectOption("slicer");
    await page.getByTestId("slicer-audio-pick").selectOption(audioId);
    await expect(page.getByTestId("slicer-view")).toBeVisible();

    // Every named control's box is fully inside the viewport.
    const boxInside = async (testid: string) => {
      const box = await page.getByTestId(testid).boundingBox();
      expect(box, `${testid} has no layout box`).not.toBeNull();
      expect(
        box!.x,
        `${testid} clipped at the left edge`,
      ).toBeGreaterThanOrEqual(0);
      expect(
        box!.x + box!.width,
        `${testid} clipped at the right edge`,
      ).toBeLessThanOrEqual(1280);
      expect(
        box!.y + box!.height,
        `${testid} clipped at the bottom edge`,
      ).toBeLessThanOrEqual(720);
      return box!;
    };
    await boxInside("slicer-audio-pick");
    await boxInside("slicer-audio-import");
    await boxInside("slicer-method");
    const autoSlice = await boxInside("slicer-auto-slice");
    const toKit = await boxInside("slicer-to-kit");

    // One line tall each — the button labels never wrap.
    expect(
      autoSlice.height,
      "Auto-slice wrapped to 2 lines",
    ).toBeLessThanOrEqual(32);
    expect(
      toKit.height,
      "Convert to kit wrapped to 2 lines",
    ).toBeLessThanOrEqual(32);

    // The waveform is the wide row under the controls.
    const wave = await boxInside("slicer-wave");
    expect(wave.width, "waveform is narrow").toBeGreaterThanOrEqual(600);

    // A Slicer offers no Hum capture block.
    await expect(page.getByTestId("capture-hum")).toHaveCount(0);

    // Convert to kit is really reachable: click it and the track
    // becomes a kit sampler on the same keys.
    await page.getByTestId("slicer-to-kit").click();
    await expect
      .poll(async () => {
        const ctx = (await engine(page, {
          query: "get_context",
          args: {},
        })) as {
          project?: {
            tracks?: {
              id?: string;
              kind?: {
                instrument?: {
                  type?: string;
                  mode?: { type?: string };
                };
              };
            }[];
          };
        };
        const t = ctx.project?.tracks?.find((tr) => tr.id === trackId);
        return `${t?.kind?.instrument?.type ?? ""}/${t?.kind?.instrument?.mode?.type ?? ""}`;
      })
      .toBe("sampler/kit");
    await expect(page.getByTestId("slicer-view")).toHaveCount(0);
    await expect(page.getByTestId("instrument-preset")).toContainText(
      "Kit sampler",
    );

    // Leave the shared engine as found — fresh default project.
    await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
    await engine(page, { cmd: "new_project", args: {} });
  } finally {
    rmSync(wavPath, { force: true });
  }
});
