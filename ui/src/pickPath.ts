/**
 * The one file/folder picker helper. Inside the Tauri app it opens the
 * native open dialog through `@tauri-apps/plugin-dialog` (dynamic
 * import so the browser bundle never loads the plugin); outside Tauri
 * there is no dialog, so it returns `"no-dialog"` and the caller shows
 * its docked inline path field instead — never a floating window.
 */

/** What to pick: audio files (`wav`/`mp3`, multi), one folder, or one
 * `.taste` profile file. */
export type PickKind = "audio" | "folder" | "taste";

const TASTE_FILTER = { name: "Taste profile", extensions: ["taste"] };

const inTauri = () =>
  typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

/**
 * Opens the native picker and resolves with the picked paths — `[]`
 * when the user cancels. Outside Tauri resolves `"no-dialog"` so the
 * caller falls back to its inline path field.
 */
export async function pickPaths(
  kind: PickKind,
): Promise<string[] | "no-dialog"> {
  if (!inTauri()) {
    return "no-dialog";
  }
  const { open } = await import("@tauri-apps/plugin-dialog");
  const picked =
    kind === "audio"
      ? await open({
          multiple: true,
          filters: [{ name: "Audio", extensions: ["wav", "mp3"] }],
        })
      : kind === "taste"
        ? await open({ filters: [TASTE_FILTER] })
        : await open({ directory: true });
  if (picked === null) return [];
  return Array.isArray(picked) ? picked : [picked];
}

/**
 * Opens the native save dialog seeded with `defaultName` (the .taste
 * filter applied) and resolves with the chosen path — `null` when the
 * user cancels. Outside Tauri resolves `"no-dialog"` so the caller
 * falls back to its inline path field.
 */
export async function pickSavePath(
  defaultName: string,
): Promise<string | null | "no-dialog"> {
  if (!inTauri()) {
    return "no-dialog";
  }
  const { save } = await import("@tauri-apps/plugin-dialog");
  return save({ defaultPath: defaultName, filters: [TASTE_FILTER] });
}
