/**
 * Which kit pad the Instrument panel's per-pad strip edits — pure view
 * state, never a dispatch. Steps' pad-name buttons write the pick;
 * both readers resolve it against the live mirror via `effectivePad`,
 * so a stale pick (pad removed, another track opened) falls back to
 * the kit's first pad instead of pointing at a dead id.
 */
import { createSignal } from "solid-js";

export interface PadPick {
  /** Kit track the pick was made on. */
  track: string;
  /** Pad id on that track's kit. */
  pad: string;
}

const [padPick, setPadPick] = createSignal<PadPick | null>(null);
export { padPick, setPadPick };

/** Tests reset the module-level pick between renders (the fake mints
 * the same ids per transport, so a leaked pick would still resolve). */
export const clearPadPick = () => setPadPick(null);

/** The pad `track`'s strip edits: the pick when it still names a pad
 * on this kit, else the kit's first pad — there is always a selected
 * pad a first-time user can see. */
export function effectivePad<T extends { id: string }>(
  track: string | undefined,
  pads: T[],
): T | null {
  if (track === undefined || pads.length === 0) return null;
  const pick = padPick();
  if (pick !== null && pick.track === track) {
    const found = pads.find((p) => p.id === pick.pad);
    if (found !== undefined) return found;
  }
  return pads[0];
}

/** `kit:<name>` sample refs label their pad `<name>`; an imported
 * audio id shows its file name (from `project.audio`) without the
 * extension; anything else shows as "pad" (shared by Steps rows and
 * the strip's pad picker). */
export const padLabel = (
  sample: unknown,
  audio?: Record<string, { name?: unknown }>,
): string => {
  if (typeof sample !== "string" || sample === "") return "pad";
  const file = audio?.[sample]?.name;
  if (typeof file === "string" && file !== "") {
    return file.replace(/\.(wav|mp3)$/i, "");
  }
  return sample.replace(/^kit:/, "");
};
