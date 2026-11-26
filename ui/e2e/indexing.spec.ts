import { expect, test, type Page } from "@playwright/test";
import {
  copyFileSync,
  mkdtempSync,
  readdirSync,
  realpathSync,
  rmSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

// e2e/node.d.ts declares only the fs calls the other specs need; this
// fixture's extra calls are declared structurally here, same approach.
declare module "node:fs" {
  export function copyFileSync(src: string, dest: string): void;
  export function mkdtempSync(prefix: string): string;
  export function readdirSync(path: string): string[];
  export function realpathSync(path: string): string;
  export function rmSync(
    path: string,
    options?: { force?: boolean; recursive?: boolean },
  ): void;
}
declare module "node:path" {
  export function dirname(path: string): string;
}

// M11-7 story (done-when): while rdaw-headless builds the CLAP
// embedding index for a library folder, the UI still answers — a name
// search lands (name mode re-walks the folder, it never waits on the
// index), the view tabs switch, a core round-trip stays fast, and a
// vibe search answers without an error (vibe covers whatever index is
// ready so far). The fixture copies the 12 bundled kit wavs into a
// temp folder 120 times — 1440 files, enough decode+embed work that
// the job outlives the interaction window on a fast machine. Adding
// the folder is a real UI gesture (Browser's path input + Add); the
// engine ws helper only reads ml_status/get_context and does the
// cleanup. The spec needs the CLAP model on disk — it skips with an
// explanatory note when scripts/fetch-models.sh has not run.
//
// The headless ws URL must match playwright.config.ts's VITE_RDAW_WS —
// the app's own transport resolves the same value.
const WS_URL = process.env.RDAW_E2E_WS_URL ?? "ws://127.0.0.1:8766";

/** Copies of each kit wav in the fixture folder (12 × COPIES files). */
const COPIES = 120;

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
  indexing?: unknown;
}

interface IndexingEntry {
  folder: string;
  state: string;
  done: number;
  total: number;
}

function mlStatus(page: Page): Promise<MlStatusReply> {
  return engine(page, { query: "ml_status", args: {} }) as Promise<MlStatusReply>;
}

function indexingEntries(reply: MlStatusReply): IndexingEntry[] {
  const list = Array.isArray(reply.indexing) ? reply.indexing : [];
  return list.flatMap((e) => {
    const x = e as Record<string, unknown> | null;
    if (x === null || typeof x.folder !== "string") return [];
    return [
      {
        folder: x.folder,
        state: typeof x.state === "string" ? x.state : "",
        done: typeof x.done === "number" ? x.done : 0,
        total: typeof x.total === "number" ? x.total : 0,
      },
    ];
  });
}

test(
  "ui stays responsive while indexing a library folder",
  async ({ page }, testInfo) => {
    test.setTimeout(120_000);
    const dir = mkdtempSync(join(tmpdir(), "rdaw-e2e-lib-"));
    // ml_status reports the canonicalized path — match it exactly.
    const realDir = realpathSync(dir);
    try {
      await page.goto("/");
      // All specs share the run's one headless server: close any tx a
      // crashed turn left open and reset to the default project (which
      // also clears the runtime library-folder list).
      await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
      await engine(page, { cmd: "new_project", args: {} });
      await page.goto("/");
      await expect(page.getByTestId("playlist")).toBeVisible();

      // Precondition: indexing only starts once the CLAP model is
      // downloaded and the ONNX runtime loaded — skip otherwise so the
      // missing-model box stays legible in the milestone script.
      const pre = await mlStatus(page);
      const clapReady = (Array.isArray(pre.models) ? pre.models : []).some(
        (m) =>
          (m as { name?: unknown }).name === "clap" &&
          (m as { ready?: unknown }).ready === true,
      );
      test.skip(
        pre.runtime_available === false || !clapReady,
        "clap model not downloaded: run scripts/fetch-models.sh",
      );

      // 12 kit wavs × 120 copies → 1440 files the index worker must
      // decode + CLAP-embed one by one. Names like "kick_0001" so the
      // name-mode "kick" search hits them mid-index.
      const kitDir = join(
        dirname(testInfo.file),
        "..",
        "..",
        "assets",
        "kit",
      );
      const wavs = readdirSync(kitDir).filter((f) =>
        f.toLowerCase().endsWith(".wav"),
      );
      expect(wavs.length, "kit wavs under ../assets/kit").toBeGreaterThan(0);
      for (const wav of wavs) {
        const stem = wav.replace(/\.wav$/i, "");
        for (let i = 0; i < COPIES; i++) {
          copyFileSync(
            join(kitDir, wav),
            join(dir, `${stem}_${String(i).padStart(4, "0")}.wav`),
          );
        }
      }

      // IN THE UI: add the fixture folder through the Browser panel's
      // real control — the same dispatch the user makes. The full-width
      // Add folder button reveals the docked path field in browser
      // mode (there is no native dialog here).
      await page.getByTestId("browser-add-folder").click();
      await page.getByTestId("browser-folder-input").fill(realDir);
      await page.getByTestId("browser-folder-submit").click();

      // The job exists once ml_status reports the folder mid-build
      // (done < total). Poll over ws — the engine's truth, not the
      // mirror.
      await expect
        .poll(
          async () => {
            const entry = indexingEntries(await mlStatus(page)).find(
              (e) => e.folder === realDir,
            );
            return (
              entry !== undefined &&
              entry.state === "indexing" &&
              entry.done < entry.total
            );
          },
          { timeout: 60_000, intervals: [250, 500, 1_000] },
        )
        .toBe(true);
      // The panel's own ~1 s ml_status chain shows the one-line
      // readout while a job runs.
      await expect(
        page.getByRole("status", { name: "Indexing progress" }),
      ).toBeVisible();

      const kitSection = page.getByTestId("browser-kit");
      const foldersSection = page.getByTestId("browser-folders");

      // 1. Name search answers fast: the core re-walks the folder on
      // every query, it never blocks on the index job.
      const tSearch = Date.now();
      await page.getByTestId("browser-search").fill("kick");
      await expect(
        kitSection.locator("li", { hasText: /kick/i }).first(),
      ).toBeVisible({ timeout: 2_000 });
      expect(Date.now() - tSearch, "name search latency").toBeLessThan(2_000);

      // 2. View tabs switch: Steps → Piano → Playlist, each under 1 s.
      // (exact: true — "Playlist" the tab must not hit a "Play"
      // button.)
      for (const [tab, root] of [
        ["Steps", "step-sequencer"],
        ["Piano", "piano-roll"],
        ["Playlist", "playlist"],
      ] as const) {
        const t = Date.now();
        await page.getByRole("button", { name: tab, exact: true }).click();
        await expect(page.getByTestId(root)).toBeVisible({ timeout: 1_000 });
        expect(Date.now() - t, `${tab} tab switch`).toBeLessThan(1_000);
      }

      // 3. A core round-trip stays fast: 5× get_context, each <250 ms.
      for (let i = 0; i < 5; i++) {
        const t = Date.now();
        await engine(page, { query: "get_context", args: {} });
        expect(Date.now() - t, `get_context round-trip ${i}`).toBeLessThan(
          250,
        );
      }

      // 4. Vibe search answers without an error: the reply's
      // vibe_status says "indexing" and results cover the ready
      // indexes (none of ours yet → "No matching folder samples." is a
      // fine landing).
      await page
        .getByRole("radiogroup", { name: "Search mode" })
        .getByRole("radio", { name: "Vibe", exact: true })
        .click();
      await page.getByTestId("browser-search").fill("");
      const tVibe = Date.now();
      await page.getByTestId("browser-search").fill("kick drum");
      // An empty hits list has no height, so accept the "no match" note too.
      await expect(
        foldersSection
          .getByTestId("browser-folder-hits")
          .locator("li")
          .or(foldersSection.getByText("No matching folder samples."))
          .first(),
      ).toBeVisible({ timeout: 3_000 });
      expect(Date.now() - tVibe, "vibe search latency").toBeLessThan(3_000);
      await expect(page.getByTestId("browser-search-error")).toHaveCount(0);

      // Every interaction above happened mid-build: the folder's job
      // is still running when they are done.
      const entry = indexingEntries(await mlStatus(page)).find(
        (e) => e.folder === realDir,
      );
      expect(
        entry?.state,
        `folder should still be indexing: ${JSON.stringify(entry)}`,
      ).toBe("indexing");
      await expect(
        page.getByRole("status", { name: "Indexing progress" }),
      ).toBeVisible();
    } finally {
      // Leave the shared headless as found: removing the folder
      // cancels the index job, then the project resets — before the
      // fixture directory disappears from under the worker.
      await engine(page, {
        cmd: "remove_library_folder",
        args: { path: realDir },
      }).catch(() => {});
      await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
      await engine(page, { cmd: "new_project", args: {} }).catch(() => {});
      rmSync(dir, { force: true, recursive: true });
    }
  },
);
