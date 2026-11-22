/**
 * `latestAudioId` mirrors `model::latest_audio`: "latest imported
 * audio" is the `project.audio` entry with the highest `order` —
 * import order, not map key order — with ties (and all-`0` orders from
 * an older project or a bad remote value) broken on the highest id,
 * compared with plain `<`/`>` like Rust's string ordering. Entries
 * without a string `id` are untrusted and ignored.
 */
import type { ProjectContext } from "./store";

export function latestAudioId(
  project: ProjectContext["project"] | undefined | null,
): string | undefined {
  let best: { id: string; order: number } | undefined;
  for (const raw of Object.values(project?.audio ?? {})) {
    const a = raw as { id?: unknown; order?: unknown } | null;
    if (a === null || typeof a !== "object" || typeof a.id !== "string") {
      continue;
    }
    const order =
      typeof a.order === "number" && Number.isFinite(a.order) ? a.order : 0;
    if (
      best === undefined ||
      order > best.order ||
      (order === best.order && a.id > best.id)
    ) {
      best = { id: a.id, order };
    }
  }
  return best?.id;
}
