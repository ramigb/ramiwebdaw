/**
 * The one file/folder picker helper. Inside the Tauri app it opens the
 * native open dialog through `@tauri-apps/plugin-dialog` (dynamic
 * import so the browser bundle never loads the plugin); outside Tauri
 * there is no dialog, so it returns `"no-dialog"` and the caller shows
 * its docked inline path field instead — never a floating window.
 */

/** What to pick: audio files (`wav`/`mp3`, multi) or one folder. */
export type PickKind = "audio" | "folder";

/**
 * Opens the native picker and resolves with the picked paths — `[]`
 * when the user cancels. Outside Tauri resolves `"no-dialog"` so the
 * caller falls back to its inline path field.
 */
export async function pickPaths(
  kind: PickKind,
): Promise<string[] | "no-dialog"> {
  if (typeof window === "undefined" || !("__TAURI_INTERNALS__" in window)) {
    return "no-dialog";
  }
  const { open } = await import("@tauri-apps/plugin-dialog");
  const picked =
    kind === "audio"
      ? await open({
          multiple: true,
          filters: [{ name: "Audio", extensions: ["wav", "mp3"] }],
        })
      : await open({ directory: true });
  if (picked === null) return [];
  return Array.isArray(picked) ? picked : [picked];
}
