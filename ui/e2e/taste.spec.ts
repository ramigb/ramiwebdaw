import { expect, test, type Page } from "@playwright/test";
import { existsSync, readFileSync, rmSync } from "node:fs";

// e2e/node.d.ts declares only the fs calls the other specs need; this
// story's extra calls are declared structurally here, same approach.
// e2e specs run as ESM (package.json "type": "module") — `__dirname`
// does not exist, so paths resolve from import.meta.url instead.
declare module "node:fs" {
  export function existsSync(path: string): boolean;
  export function readFileSync(path: string, encoding: "utf8"): string;
}

// The M14 story (done-when): "Import → active → the agent's get_taste
// returns it." — the UI half, on the real app against the shared live
// headless. A unique note goes onto the active profile through
// Settings → Taste, the profile is exported to a real .taste file
// under target/ (the headless cwd is the repo root), imported back as
// a second profile, made active through the profile select — and the
// note must come back over a second ws get_taste, not just the UI
// mirror. The exported file is also spot-checked for the M14 no-leak
// gate: no path inside it, not even the one it was written to.
//
// Card C-271. The headless ws URL must match playwright.config.ts's
// VITE_RDAW_WS — the app's own transport resolves the same value.
const WS_URL = process.env.RDAW_E2E_WS_URL ?? "ws://127.0.0.1:8766";

// The .taste must live under the repo's target/ so the run's scratch
// stays out of the tree; absolute, because the headless resolves it.
const EXPORT_PATH = decodeURIComponent(
  new URL(
    `../../target/e2e-taste-export${process.env.RDAW_E2E_SCRATCH_SUFFIX ?? ""}.taste`,
    import.meta.url,
  ).pathname,
);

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

// ── untrusted reply slices ─────────────────────────────────────────
interface TasteReply {
  active?: { id?: string; notes?: unknown };
  profiles?: { id?: string; name?: string }[];
}

const getTaste = (page: Page) =>
  engine(page, { query: "get_taste", args: {} }) as Promise<TasteReply>;

/** `active.notes`, keeping only well-formed strings. */
const activeNotes = (t: TasteReply | null): string[] =>
  Array.isArray(t?.active?.notes)
    ? t.active.notes.filter((n): n is string => typeof n === "string")
    : [];

test("taste note round trip: export, import, set active, get_taste returns it", async ({
  page,
}) => {
  // No '/' or '.ext' tokens — export_json redacts those, and the note
  // must survive verbatim to prove the round trip.
  const note = `e2e taste note ${Date.now()}`;
  let originalId: string | null = null;
  try {
    await page.goto("/");
    await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
    await engine(page, { cmd: "new_project", args: {} });
    await expect(page.getByTestId("playlist")).toBeVisible();

    // Settings → Taste. `exact` because the panel's close button is
    // "Close settings" — a substring match would hit it too.
    await page.getByRole("button", { name: "Settings", exact: true }).click();
    await expect(page.getByTestId("taste-section")).toBeVisible();

    // Remember which profile was active on entry — restored in finally.
    const before = await getTaste(page);
    originalId =
      typeof before.active?.id === "string" ? before.active.id : null;
    const idsBefore = new Set(
      (before.profiles ?? []).flatMap((p) =>
        typeof p.id === "string" ? [p.id] : [],
      ),
    );

    // THE GESTURE: type a note, click Add — it lands on the active
    // profile and is listed (UI and engine agree).
    await page.getByTestId("taste-note-input").fill(`${note} tpyo`);
    await page.getByTestId("taste-note-add").click();
    await expect(page.getByTestId("taste-section")).toContainText(
      `${note} tpyo`,
    );

    // Fix the typo in place: Edit, retype, Enter (C-289).
    const row = page.locator(".taste-notes li", { hasText: `${note} tpyo` });
    const n = (await row
      .getByRole("button", { name: /^Edit note / })
      .getAttribute("aria-label"))!.replace("Edit note ", "");
    await row
      .getByRole("button", { name: `Edit note ${n}`, exact: true })
      .click();
    const field = page.getByLabel(`Note ${n} text`);
    await expect(field).toBeFocused();
    await field.fill(note);
    await page.screenshot({
      path: "test-results/screens/M14/taste-note-edit.png",
    });
    await field.press("Enter");
    await expect(field).toHaveCount(0);
    await expect(page.getByTestId("taste-section")).not.toContainText("tpyo");
    await expect(page.getByTestId("taste-section")).toContainText(note);
    expect(activeNotes(await getTaste(page))).toContain(note);

    // Export the active profile to a real .taste under target/. The
    // native save dialog only exists in the Tauri app — here Export…
    // reveals the docked inline path row instead.
    await page.getByTestId("taste-export-pick").click();
    await page.getByTestId("taste-export-path").fill(EXPORT_PATH);
    await page.getByTestId("taste-export").click();
    await expect(page.getByTestId("taste-export-status")).toHaveText(
      "Exported",
    );

    // The file carries the note — and leaks no path (M14 no-leak gate).
    expect(existsSync(EXPORT_PATH)).toBe(true);
    const exported = readFileSync(EXPORT_PATH, "utf8");
    expect(exported).toContain(note);
    expect(exported).not.toContain(EXPORT_PATH);
    expect(exported).not.toContain("target/");

    // Import it back the same way: Import… reveals the inline row,
    // and import_taste adds a profile without activating.
    await page.getByTestId("taste-import-pick").click();
    await page.getByTestId("taste-import-path").fill(EXPORT_PATH);
    await page.getByTestId("taste-import").click();
    await expect(page.getByTestId("taste-import-status")).toContainText(
      "Imported",
    );

    // The new profile is the one id the store did not know before.
    const afterImport = await getTaste(page);
    const imported = (afterImport.profiles ?? []).find(
      (p) => typeof p.id === "string" && !idsBefore.has(p.id),
    );
    expect(typeof imported?.id).toBe("string");
    const importedId = imported?.id as string;

    // Make it active the way a user does — the profile select — then
    // the UI mirrors the imported profile (select value + the note).
    await page.getByTestId("taste-profile-select").selectOption(importedId);
    await expect(page.getByTestId("taste-profile-select")).toHaveValue(
      importedId,
    );
    await expect(page.getByTestId("taste-section")).toContainText(note);

    // The milestone gate, read back over ws — never the mirror alone:
    // the imported profile is active and get_taste returns the note.
    const final = await getTaste(page);
    expect(final.active?.id).toBe(importedId);
    expect(activeNotes(final)).toContain(note);
    await expect(page.getByTestId("taste-error")).toHaveCount(0);
  } finally {
    // Leave the shared headless as found: restore the entry profile,
    // take the note back off it (the imported copy keeps its own —
    // there is no remove-profile command — but nothing points at it),
    // close any open tx, reset the project, delete the export.
    if (originalId !== null) {
      await engine(page, {
        cmd: "set_active_taste",
        args: { profile_id: originalId },
      }).catch(() => {});
      const idx = activeNotes(await getTaste(page).catch(() => null)).findIndex(
        (t) => t.startsWith(note),
      );
      if (idx >= 0) {
        await engine(page, {
          cmd: "remove_taste_note",
          args: { index: idx },
        }).catch(() => {});
      }
    }
    await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
    await engine(page, { cmd: "new_project", args: {} }).catch(() => {});
    rmSync(EXPORT_PATH, { force: true });
  }
});
