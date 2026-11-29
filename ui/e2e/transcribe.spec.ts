import { expect, test, type Page } from "@playwright/test";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

declare module "node:fs" {
  export function mkdtempSync(prefix: string): string;
  export function rmSync(
    path: string,
    options?: { force?: boolean; recursive?: boolean },
  ): void;
}

// First-time-user story: a song clip sits at bar 2. The user
// right-clicks it, picks "Transcribe to notes" and gets a new piano
// track whose notes start right under the clip — ONE undo step takes
// it all back. Real headless + real Basic Pitch; skips when the model
// (or the ONNX runtime) is missing — run scripts/fetch-models.sh.
const WS_URL = process.env.RDAW_E2E_WS_URL ?? "ws://127.0.0.1:8766";
const BAR = 3840;

interface EngineFrame {
  id?: number;
  ok?: boolean;
  value?: unknown;
  error?: { message?: string };
}

/** One request → one reply over a fresh WebSocket inside the page. */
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
            return;
          }
          if (msg.id !== 1) return;
          clearTimeout(timer);
          ws.close();
          if (msg.ok === true) resolve(msg.value);
          else reject(new Error(msg.error?.message ?? "engine error"));
        };
      }),
    { url: WS_URL, req },
  );
}

interface Ctx {
  project: {
    tracks: {
      id: string;
      kind?: { type?: string };
      clips: { type: string; id: string; start: number; slot?: string }[];
    }[];
  };
}
const getContext = (page: Page) =>
  engine(page, { query: "get_context", args: { full: true } }) as Promise<Ctx>;

/** 4 s, 44.1 kHz stereo 16-bit WAV: a sine triad (A minor) per second
 * over a sine bass root — something Basic Pitch hears as notes. */
function chordsWav(): Uint8Array {
  const sr = 44_100;
  const frames = sr * 4;
  const chords = [
    [45, 57, 60, 64],
    [41, 53, 57, 60],
    [48, 60, 64, 67],
    [43, 55, 59, 62],
  ];
  const data = frames * 4;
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
  v.setUint16(22, 2, true);
  v.setUint32(24, sr, true);
  v.setUint32(28, sr * 4, true);
  v.setUint16(32, 4, true);
  v.setUint16(34, 16, true);
  w(36, "data");
  v.setUint32(40, data, true);
  for (let i = 0; i < frames; i++) {
    const b = Math.floor(i / sr);
    const t = (i % sr) / sr;
    const env = Math.min(1, t / 0.02) * Math.min(1, (1 - t) / 0.1);
    let s = 0;
    for (const m of chords[b]) {
      s += Math.sin((2 * Math.PI * 440 * 2 ** ((m - 69) / 12) * i) / sr);
    }
    const x = Math.round(((0.6 * env * s) / chords[b].length) * 32767);
    v.setInt16(44 + i * 4, x, true);
    v.setInt16(46 + i * 4, x, true);
  }
  return buf;
}

let tmpDir: string | undefined;

test.afterEach(async ({ page }) => {
  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} }).catch(() => {});
  if (tmpDir !== undefined) {
    rmSync(tmpDir, { force: true, recursive: true });
    tmpDir = undefined;
  }
});

test("transcribe an audio clip to notes from the clip menu (live headless)", async ({
  page,
}) => {
  test.setTimeout(120_000);
  tmpDir = mkdtempSync(join(tmpdir(), "rdaw-e2e-transcribe-"));
  await page.goto("/");
  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} });

  const st = (await engine(page, { query: "ml_status", args: {} })) as {
    runtime_available?: unknown;
    models?: { name?: unknown; ready?: unknown }[];
  };
  const ready = (st.models ?? []).some(
    (m) => m.name === "basic-pitch" && m.ready === true,
  );
  test.skip(
    st.runtime_available === false || !ready,
    "basic-pitch model or ONNX runtime missing — run scripts/fetch-models.sh",
  );

  await page.goto("/");
  await expect(page.getByTestId("playlist")).toBeVisible();
  const song = join(tmpDir, "chords.wav");
  writeFileSync(song, chordsWav());
  // Setup like a file drop: import → audio track → clip at bar 2.
  await engine(page, { cmd: "begin_tx", args: { label: "Drop audio" } });
  const audioId = (
    (await engine(page, { cmd: "import_audio", args: { path: song } })) as {
      audio_id: string;
    }
  ).audio_id;
  const trackId = (
    (await engine(page, { cmd: "add_track", args: { kind: "audio" } })) as {
      track_id: string;
    }
  ).track_id;
  const clipId = (
    (await engine(page, {
      cmd: "add_audio_clip",
      args: { track: trackId, audio: audioId, start: BAR },
    })) as { clip_id: string }
  ).clip_id;
  await engine(page, { cmd: "end_tx", args: {} });
  const tracksBefore = (await getContext(page)).project.tracks.length;

  // The user's gesture: right-click the clip, pick the menu item.
  const clip = page.getByTestId(`playlist-clip-${clipId}`);
  await expect(clip).toBeVisible();
  await clip.click({ button: "right" });
  const item = page.getByTestId("clip-menu-transcribe");
  await expect(item).toBeVisible();
  // Not clipped by the panel: the item's centre hit-tests to itself.
  const box = (await item.boundingBox())!;
  const hit = await page.evaluate(
    ({ x, y }) =>
      document.elementFromPoint(x, y)?.closest("[data-testid]")?.getAttribute(
        "data-testid",
      ) ?? null,
    { x: box.x + box.width / 2, y: box.y + box.height / 2 },
  );
  expect(hit).toBe("clip-menu-transcribe");
  await item.click();

  // A new instrument track lands, its pattern clip right under the
  // audio clip (bar 2), with notes in it.
  await expect
    .poll(async () => (await getContext(page)).project.tracks.length, {
      timeout: 60_000,
    })
    .toBe(tracksBefore + 1);
  const ctx = await getContext(page);
  const piano = ctx.project.tracks[ctx.project.tracks.length - 1];
  expect(piano.kind?.type).toBe("instrument");
  expect(piano.clips.map((c) => [c.type, c.start])).toEqual([
    ["pattern_clip", BAR],
  ]);
  const slot = (await engine(page, {
    query: "get_slot",
    args: { slot: piano.clips[0].slot },
  })) as { variants: { pattern_id: string }[]; active: number };
  const pattern = (await engine(page, {
    query: "get_pattern",
    args: { pattern: slot.variants[slot.active].pattern_id },
  })) as { pattern: { notes: unknown[] } };
  expect(pattern.pattern.notes.length).toBeGreaterThan(3);
  await expect(page.locator(".field-error")).toHaveCount(0);

  // ONE undo takes the whole thing back.
  await engine(page, { cmd: "undo", args: {} });
  await expect
    .poll(async () => (await getContext(page)).project.tracks.length)
    .toBe(tracksBefore);
});
