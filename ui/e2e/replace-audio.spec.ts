import { expect, test, type Page } from "@playwright/test";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const WS_URL = process.env.RDAW_E2E_WS_URL ?? "ws://127.0.0.1:8766";

interface EngineFrame {
  id?: number;
  ok?: boolean;
  value?: unknown;
  error?: { message?: string };
}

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

/** Write a valid mono 16-bit PCM WAV with a constant amplitude. */
function writeTestWav(
  filePath: string,
  sampleRate: number,
  frames: number,
  amp: number,
): void {
  const dataSize = frames * 2;
  const bytes = new Uint8Array(44 + dataSize);
  const view = new DataView(bytes.buffer);
  const writeAscii = (off: number, s: string) => {
    for (let i = 0; i < s.length; i++) bytes[off + i] = s.charCodeAt(i);
  };
  writeAscii(0, "RIFF");
  view.setUint32(4, 36 + dataSize, true);
  writeAscii(8, "WAVE");
  writeAscii(12, "fmt ");
  view.setUint32(16, 16, true);
  view.setUint16(20, 1, true); // PCM
  view.setUint16(22, 1, true); // mono
  view.setUint32(24, sampleRate, true);
  view.setUint32(28, sampleRate * 2, true);
  view.setUint16(32, 2, true);
  view.setUint16(34, 16, true);
  writeAscii(36, "data");
  view.setUint32(40, dataSize, true);
  const sample = Math.max(-32767, Math.min(32767, Math.round(amp * 32767)));
  for (let i = 0; i < frames; i++) {
    view.setInt16(44 + i * 2, sample, true);
  }
  fs.writeFileSync(filePath, bytes);
}

interface Ctx {
  project: {
    audio: Record<string, { id: string; hash: string; name: string; frames: number }>;
    tracks: Array<{
      id: string;
      clips: Array<{ id: string; type: string; audio?: string; start: number; len: number }>;
    }>;
  };
}

test("first-time user: import audio, select clip, replace file keeps clip and updates waveform", async ({
  page,
}) => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "rdaw-replace-e2e-"));
  const wavV1 = path.join(tmp, "take_v1.wav");
  const wavV2 = path.join(tmp, "take_v2.wav");
  writeTestWav(wavV1, 48_000, 48_000, 0.25);
  writeTestWav(wavV2, 48_000, 24_000, 0.8);

  try {
    await page.goto("/");
    await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
    await engine(page, { cmd: "new_project", args: {} });
    await page.goto("/");

    // Import take_v1.wav via the visible Browser "Import Audio File" control.
    await page.getByTestId("browser-import-audio").click();
    await page.getByTestId("browser-import-input").fill(wavV1);
    await page.getByTestId("browser-import-submit").click();

    // Wait for the audio clip to appear on the Playlist.
    let clipId = "";
    let audioId = "";
    let hashV1 = "";
    let origStart = 0;
    let origLen = 0;
    await expect
      .poll(async () => {
        const ctx = (await engine(page, { query: "get_context", args: {} })) as Ctx;
        for (const t of ctx.project.tracks) {
          for (const c of t.clips) {
            if (c.type === "audio_clip" && c.audio) {
              clipId = c.id;
              audioId = c.audio;
              origStart = c.start;
              origLen = c.len;
              hashV1 = ctx.project.audio[c.audio]?.hash ?? "";
              return ctx.project.audio[c.audio]?.name ?? "";
            }
          }
        }
        return "";
      })
      .toBe("take_v1.wav");

    // Click the audio clip to select it, then use the visible "Replace file…" button.
    const clipEl = page.getByTestId(`playlist-clip-${clipId}`);
    await expect(clipEl).toBeVisible();
    await clipEl.click();

    const replaceBtn = page.getByTestId("clip-replace-audio");
    await expect(replaceBtn).toBeVisible();
    await replaceBtn.click();

    await page.getByTestId("clip-replace-input").fill(wavV2);
    await page.getByTestId("clip-replace-submit").click();

    // Verify no error, clip stayed in place with the same id, and audio metadata updated.
    await expect(page.getByTestId("playlist-error")).toHaveCount(0);
    await expect
      .poll(async () => {
        const ctx = (await engine(page, { query: "get_context", args: {} })) as Ctx;
        return ctx.project.audio[audioId]?.name ?? "";
      })
      .toBe("take_v2.wav");

    const ctxAfter = (await engine(page, { query: "get_context", args: {} })) as Ctx;
    expect(ctxAfter.project.audio[audioId]!.hash).not.toBe(hashV1);
    expect(ctxAfter.project.audio[audioId]!.frames).toBe(24_000);

    const clipAfter = ctxAfter.project.tracks
      .flatMap((t) => t.clips)
      .find((c) => c.id === clipId);
    expect(clipAfter).toBeDefined();
    expect(clipAfter!.start).toBe(origStart);
    expect(clipAfter!.len).toBe(origLen);

    // Clip label and waveform canvas reflect the replaced file.
    await expect(clipEl).toContainText("take_v2.wav");
    await expect(page.getByTestId(`playlist-wave-${clipId}`)).toBeVisible();
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});
