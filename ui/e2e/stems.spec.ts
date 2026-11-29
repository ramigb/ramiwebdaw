import { expect, test, type Page } from "@playwright/test";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

// e2e/node.d.ts declares only the fs calls the other specs need; this
// fixture's extra calls are declared structurally here, same approach
// indexing.spec.ts takes.
declare module "node:fs" {
  export function mkdtempSync(prefix: string): string;
  export function rmSync(
    path: string,
    options?: { force?: boolean; recursive?: boolean },
  ): void;
}

// The M12-8 story (done-when): "background job + progress + cancel —
// split_stems creates linked audio tracks" and "cancel leaves no
// half-made tracks", proven at the UI. A song WAV goes in through the
// same engine command chain the Tauri drop handler sends (setup may
// use the ws helper), then everything else is a real gesture: click
// the clip, click "Split stems", watch the progressbar, read the
// landed tracks and the undo stack over a second ws connection — the
// UI mirror is not proof alone.
//
// The song is a deterministic lookalike of the hero4 fixture built
// inline (synthSongWav): Playwright compiles evals/ as CJS, where
// fixture.ts's import.meta.url won't parse. The bytes are a 16-bit
// stereo 44.1 kHz WAV with a canonical 44-byte header — wavRepeats
// only repeats the data chunk.
//
// Both stories skip when the htdemucs model (or the ONNX runtime)
// is missing — run scripts/fetch-models.sh.
//
// The headless ws URL must match playwright.config.ts's VITE_RDAW_WS —
// the app's own transport resolves the same value.
const WS_URL = process.env.RDAW_E2E_WS_URL ?? "ws://127.0.0.1:8766";

/** The model `split_stems` separates with, per ml_status's models[]. */
const STEM_MODEL = "htdemucs";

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

/** `ml_status` reply, parsed defensively — it is runtime host state. */
interface MlStatusReply {
  runtime_available?: unknown;
  models?: unknown;
}

function mlStatus(page: Page): Promise<MlStatusReply> {
  return engine(page, {
    query: "ml_status",
    args: {},
  }) as Promise<MlStatusReply>;
}

/** True when split_stems would answer model_missing: the ONNX runtime
 * is absent or ml_status reports htdemucs not ready — the same gate
 * indexing.spec.ts applies to clap. */
async function stemModelMissing(page: Page): Promise<boolean> {
  const st = await mlStatus(page);
  const ready = (Array.isArray(st.models) ? st.models : []).some(
    (m) =>
      (m as { name?: unknown }).name === STEM_MODEL &&
      (m as { ready?: unknown }).ready === true,
  );
  return st.runtime_available === false || !ready;
}

// The get_context / undo_history shapes this story asserts on
// (untrusted replies — checked field by field).
interface CtxClip {
  type: string;
  id: string;
  audio?: string;
  start: number;
  len: number;
}
interface CtxTrack {
  id: string;
  name: string;
  kind?: { type?: string };
  clips: CtxClip[];
}
interface CtxAudio {
  derived_from?: { audio?: string; kind?: string } | null;
}
interface Ctx {
  project: {
    tracks: CtxTrack[];
    audio: Record<string, CtxAudio>;
  };
}
interface UndoHistory {
  undo?: Array<{ label?: string }>;
}

const getContext = (page: Page) =>
  engine(page, {
    query: "get_context",
    args: { full: true },
  }) as Promise<Ctx>;

const undoHistory = (page: Page) =>
  engine(page, {
    query: "undo_history",
    args: { limit: 100 },
  }) as Promise<UndoHistory>;

const SONG_SR = 44_100;
const SONG_SEC = 8;

/** Canonical 44-byte-header stereo 16-bit PCM WAV of a mono mix. */
function wavStereo16(mix: ArrayLike<number>): Uint8Array {
  const frames = mix.length;
  const data = frames * 4; // stereo × int16
  const buf = new Uint8Array(44 + data);
  const v = new DataView(buf.buffer);
  const w = (o: number, s: string) => {
    for (let i = 0; i < s.length; i++) buf[o + i] = s.charCodeAt(i);
  };
  w(0, "RIFF");
  v.setUint32(4, 36 + data, true);
  w(8, "WAVE");
  w(12, "fmt ");
  v.setUint32(16, 16, true); // fmt chunk size
  v.setUint16(20, 1, true); // PCM
  v.setUint16(22, 2, true); // stereo
  v.setUint32(24, SONG_SR, true);
  v.setUint32(28, SONG_SR * 4, true); // byte rate
  v.setUint16(32, 4, true); // block align
  v.setUint16(34, 16, true); // bits per sample
  w(36, "data");
  v.setUint32(40, data, true);
  for (let i = 0; i < frames; i++) {
    const s = Math.round(Math.max(-1, Math.min(1, mix[i])) * 32767);
    v.setInt16(44 + i * 4, s, true);
    v.setInt16(46 + i * 4, s, true);
  }
  return buf;
}

/**
 * The song every story splits: a deterministic 8 s stereo mix — drum hits every
 * 0.5 s from 0.25 s on the hero4 hit grid, a saw bass root and a sine
 * pad chord per 2 s bar. Deterministic: an LCG stands in for
 * Math.random so the bytes never vary between runs.
 */
function synthSongWav(): Uint8Array {
  const frames = SONG_SR * SONG_SEC;
  const mix = new Float64Array(frames);
  let rng = 0x1badbeef;
  const noise = () => {
    rng = (rng * 1103515245 + 12345) % 0x80000000;
    return rng / 0x40000000 - 1;
  };
  // Kick thump and noise snare alternating every 0.5 s from 0.25 s.
  for (let h = 0; h < 16; h++) {
    const s0 = Math.round((0.25 + 0.5 * h) * SONG_SR);
    const len = Math.round(0.15 * SONG_SR);
    for (let i = 0; i < len && s0 + i < frames; i++) {
      const env = Math.exp((-30 * i) / SONG_SR);
      mix[s0 + i] +=
        h % 2 === 0
          ? 0.5 * Math.sin((2 * Math.PI * 90 * i) / SONG_SR) * env
          : 0.35 * noise() * env;
    }
  }
  const bar = 2 * SONG_SR;
  // Bass: a saw on A1, F1, C2, G1 — one root per bar.
  [55.0, 43.65, 65.41, 49.0].forEach((f, b) => {
    for (let i = 0; i < bar && b * bar + i < frames; i++) {
      mix[b * bar + i] += 0.15 * (2 * (((i * f) / SONG_SR) % 1) - 1);
    }
  });
  // Pad: a soft 3-note sine chord per bar (Am, F, C, G), 0.3 s attack.
  const chords = [
    [220.0, 261.63, 329.63],
    [174.61, 220.0, 261.63],
    [261.63, 329.63, 392.0],
    [196.0, 246.94, 293.66],
  ];
  chords.forEach((chord, b) => {
    for (let i = 0; i < bar && b * bar + i < frames; i++) {
      const env = Math.min(1, i / (0.3 * SONG_SR));
      let s = 0;
      for (const f of chord) s += Math.sin((2 * Math.PI * f * i) / SONG_SR);
      mix[b * bar + i] += (0.15 * env * s) / chord.length;
    }
  });
  return wavStereo16(mix);
}

/** The 8 s song: Playwright compiles evals/hero4/fixture.ts as CJS,
 * where its `import.meta.url` won't parse, so the spec synthesizes its
 * own lookalike. */
async function songWavBase(): Promise<Uint8Array> {
  return synthSongWav();
}

/** `base` end-to-end `repeats` times — same canonical header with the
 * data chunk repeated (a ~32 s song at repeats = 4, so a split job
 * reliably outlives the Cancel click). */
function wavRepeats(base: Uint8Array, repeats: number): Uint8Array {
  const data = base.subarray(44);
  const buf = new Uint8Array(44 + data.length * repeats);
  buf.set(base.subarray(0, 44));
  const v = new DataView(buf.buffer);
  v.setUint32(4, 36 + data.length * repeats, true);
  v.setUint32(40, data.length * repeats, true);
  for (let i = 0; i < repeats; i++) {
    buf.set(data, 44 + i * data.length);
  }
  return buf;
}

/** Imports `songPath` onto a new audio track through the engine ws
 * helper — the same command chain the Tauri drop handler sends
 * (import → audio track → clip at tick 0, one undo group) — then
 * selects the clip in the Playlist UI so "Split stems" docks. */
async function importSongClip(
  page: Page,
  songPath: string,
): Promise<{ audioId: string; clipId: string }> {
  await engine(page, { cmd: "begin_tx", args: { label: "Drop audio" } });
  const audioId = (
    (await engine(page, {
      cmd: "import_audio",
      args: { path: songPath },
    })) as { audio_id: string }
  ).audio_id;
  const trackId = (
    (await engine(page, {
      cmd: "add_track",
      args: { kind: "audio" },
    })) as { track_id: string }
  ).track_id;
  const clipId = (
    (await engine(page, {
      cmd: "add_audio_clip",
      args: { track: trackId, audio: audioId, start: 0 },
    })) as { clip_id: string }
  ).clip_id;
  await engine(page, { cmd: "end_tx", args: {} });

  // The mirror refetches on the host's doc change — wait for the clip
  // to render, then select it the way the user does.
  const clip = page.getByTestId(`playlist-clip-${clipId}`);
  await expect(clip).toHaveAttribute("data-kind", "audio");
  await clip.click();
  await expect(page.getByTestId("clip-split-stems")).toBeVisible();
  return { audioId, clipId };
}

/** The fixture temp dir of the running test — afterEach removes it. */
let tmpDir: string | undefined;

const STEMS = ["drums", "bass", "other", "vocals"] as const;

// Every spec shares the run's one headless server: if a story left a
// job running, cancel it so the next spec's Split stems isn't refused
// with "a stem split is already running"; then end any tx a crash
// left open, reset to the default project, and delete the temp dir.
test.afterEach(async ({ page }) => {
  await page
    .getByTestId("busy-lock-cancel")
    .click({ timeout: 1_000 })
    .catch(() => {});
  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} }).catch(() => {});
  if (tmpDir !== undefined) {
    rmSync(tmpDir, { force: true, recursive: true });
    tmpDir = undefined;
  }
});

test("split stems from the playlist (live headless)", async ({ page }) => {
  test.setTimeout(120_000);
  tmpDir = mkdtempSync(join(tmpdir(), "rdaw-e2e-stems-"));
  await page.goto("/");
  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} });
  await page.goto("/");
  const playlist = page.getByTestId("playlist");
  await expect(playlist).toBeVisible();

  // The story needs the htdemucs model on disk — skip with an
  // explanatory note when scripts/fetch-models.sh has not run.
  test.skip(
    await stemModelMissing(page),
    "htdemucs model not downloaded — run scripts/fetch-models.sh",
  );

  const songPath = join(tmpDir, "song.wav");
  writeFileSync(songPath, await songWavBase());
  const { audioId } = await importSongClip(page, songPath);

  const lanes = page.locator("[data-testid^='playlist-lane-']");
  const laneCount = await lanes.count();
  const before = await getContext(page);
  const undoBefore = (await undoHistory(page)).undo?.length ?? -1;

  // THE GESTURE: click "Split stems" on the selected clip.
  await page.getByTestId("clip-split-stems").click();

  // The background job shows its progressbar… (a split takes seconds)
  const progress = page.getByRole("progressbar", {
    name: "Stem split progress",
  });
  await expect(progress).toBeVisible();
  // …and the whole DAW is announced as locked until it lands.
  await expect(page.getByTestId("busy-lock-label")).toHaveText("Splitting stems…");
  // …and the row clears when the job lands — "done" is the only quiet
  // exit: a failure docks an error row, a cancel the cancelled note.
  await expect(progress).toBeHidden({ timeout: 60_000 });
  await expect(page.getByTestId("busy-lock")).toHaveCount(0, { timeout: 5_000 });
  await expect(page.getByTestId("stem-split-error")).toHaveCount(0);
  await expect(page.getByTestId("stem-split-cancelled")).toHaveCount(0);
  await expect(lanes).toHaveCount(laneCount + 4);

  // Engine truth over the second ws connection.
  const ctx = await getContext(page);
  console.log(
    "post-split tracks:",
    JSON.stringify(ctx.project.tracks.map((t) => ({ id: t.id, name: t.name }))),
  );

  // +4 audio entries, each derived_from the source as stem:<kind>;
  // the source entry itself is unchanged.
  expect(Object.keys(ctx.project.audio)).toHaveLength(
    Object.keys(before.project.audio).length + 4,
  );
  expect(ctx.project.audio[audioId]).toEqual(before.project.audio[audioId]);
  const derived = new Map<string, string>(); // stem kind → audio id
  for (const [id, a] of Object.entries(ctx.project.audio)) {
    if (
      a.derived_from?.audio === audioId &&
      a.derived_from.kind !== undefined
    ) {
      derived.set(a.derived_from.kind, id);
    }
  }
  expect([...derived.keys()].sort()).toEqual(
    [...STEMS].sort().map((s) => `stem:${s}`),
  );

  // +4 audio tracks named "song <stem>", each new, each with exactly
  // one audio clip whose take plays that stem's derived audio.
  expect(ctx.project.tracks).toHaveLength(before.project.tracks.length + 4);
  for (const stem of STEMS) {
    const track = ctx.project.tracks.find((t) => t.name === `song ${stem}`);
    expect(track, `"song ${stem}" track`).toBeTruthy();
    expect(
      before.project.tracks.some((t) => t.id === track!.id),
      `"song ${stem}" is a new track`,
    ).toBe(false);
    expect(track!.kind?.type, `"song ${stem}" kind`).toBe("audio");
    expect(track!.clips, `"song ${stem}" clips`).toHaveLength(1);
    const clip = track!.clips[0];
    expect(clip.type).toBe("audio_clip");
    expect(clip.audio, `"song ${stem}" clip audio`).toBe(
      derived.get(`stem:${stem}`),
    );
  }

  // The whole landing is ONE undo step labeled "Split stems: …".
  const hist = await undoHistory(page);
  expect(hist.undo?.length).toBe(undoBefore + 1);
  expect(String(hist.undo?.[0]?.label ?? "")).toMatch(/^Split stems/);

  // One undo through the UI takes the four stem tracks back.
  await page.getByTestId("undo-button").click();
  await expect(lanes).toHaveCount(laneCount);
  const post = await getContext(page);
  expect(post.project.tracks.map((t) => t.id)).toEqual(
    before.project.tracks.map((t) => t.id),
  );
  expect(Object.keys(post.project.audio).sort()).toEqual(
    Object.keys(before.project.audio).sort(),
  );
});

test("cancel stem split leaves nothing behind", async ({ page }) => {
  test.setTimeout(120_000);
  tmpDir = mkdtempSync(join(tmpdir(), "rdaw-e2e-stems-"));
  await page.goto("/");
  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} });
  await page.goto("/");
  await expect(page.getByTestId("playlist")).toBeVisible();

  test.skip(
    await stemModelMissing(page),
    "htdemucs model not downloaded — run scripts/fetch-models.sh",
  );

  // ~32 s of song (the fixture 4×): the split runs several demucs
  // chunks, so it reliably outlives the Cancel click even on a fast
  // machine.
  const songPath = join(tmpDir, "song.wav");
  writeFileSync(songPath, wavRepeats(await songWavBase(), 4));
  await importSongClip(page, songPath);

  const before = await getContext(page);
  const undoBefore = (await undoHistory(page)).undo?.length ?? -1;

  await page.getByTestId("clip-split-stems").click();
  const progress = page.getByRole("progressbar", {
    name: "Stem split progress",
  });
  await expect(progress).toBeVisible();

  // As soon as the job is visibly running, cancel it through the lock
  // banner's button (the lock layer covers the rest of the workspace,
  // so this click is also the hit-test) — one cancel_job dispatch.
  await page.getByTestId("busy-lock-cancel").click();
  await expect(page.getByTestId("stem-split-cancelled")).toHaveText(
    "Stem split cancelled",
    { timeout: 30_000 },
  );
  await expect(page.getByTestId("busy-lock")).toHaveCount(0, { timeout: 5_000 });

  // Engine truth: no half-made tracks, no derived audio entries, no
  // undo step — the project is exactly as before the click.
  const after = await getContext(page);
  expect(after.project.tracks.map((t) => t.id)).toEqual(
    before.project.tracks.map((t) => t.id),
  );
  expect(Object.keys(after.project.audio).sort()).toEqual(
    Object.keys(before.project.audio).sort(),
  );
  const stemDerived = Object.values(after.project.audio)
    .map((a) => a.derived_from?.kind)
    .filter((k): k is string => typeof k === "string")
    .filter((k) => k.startsWith("stem:"));
  expect(stemDerived).toHaveLength(0);
  expect((await undoHistory(page)).undo?.length).toBe(undoBefore);
});
