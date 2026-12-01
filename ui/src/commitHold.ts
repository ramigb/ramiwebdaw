/** Shared commit-on-release overlay reconciliation for continuous controls.
 *
 * The mirror still holds the pre-gesture value when pointerup fires. If the
 * local draft is dropped immediately, the control visibly jumps back for one
 * command round-trip before jumping forward again. This helper keeps the
 * release value on screen until the mirrored value proves the commit landed,
 * with a short timeout as the error/remote-edit fallback.
 *
 * `pending` is the newest commit believed to be in flight. Keeping it separate
 * from the visible hold also makes a fast second gesture behave correctly when
 * it returns to the first gesture's not-yet-mirrored value: no duplicate
 * command is needed, but the overlay still waits for that first commit.
 */
import { createEffect, createSignal, onCleanup } from "solid-js";

export interface CommitHold {
  /** The gesture/commit overlay, or null when the mirror should render. */
  draft: () => number | null;
  /** Start/continue a gesture. This supersedes any older visible hold. */
  preview: (v: number) => void;
  /**
   * Finish a gesture. Returns true exactly once for a value that needs a new
   * setter dispatch. The overlay is retained until `readValue()` catches up.
   */
  commit: (v: number) => boolean;
  /** Hold a reset/remove value whose commit is dispatched by the caller. */
  hold: (v: number) => void;
  /** Drop the active/visible overlay without committing (pointercancel). */
  cancel: () => void;
}

export function createCommitHold(
  readValue: () => number,
  timeoutMs = 1200,
): CommitHold {
  const [draft, setDraft] = createSignal<number | null>(null);
  let committed = Number.NaN;
  let visibleHold: { value: number; token: number } | null = null;
  let pendingValue: number | null = null;
  let nextToken = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;

  const clearTimer = () => {
    if (timer !== undefined) {
      clearTimeout(timer);
      timer = undefined;
    }
  };

  const dropVisible = () => {
    visibleHold = null;
    setDraft(null);
  };

  const expire = (token: number) => {
    if (token !== nextToken) return;
    pendingValue = null;
    if (visibleHold?.token === token) dropVisible();
  };

  const arm = (v: number, markPending: boolean) => {
    const token = ++nextToken;
    visibleHold = { value: v, token };
    if (markPending) pendingValue = v;
    clearTimer();
    timer = setTimeout(() => expire(token), timeoutMs);
    setDraft(v);
  };

  // The only successful-exit condition: the mirrored project value now
  // exactly equals the newest commit in flight. Intermediate mirrors of an
  // older gesture deliberately do not clear a newer hold.
  createEffect(() => {
    const mirrored = readValue();
    if (pendingValue === null || mirrored !== pendingValue) return;
    pendingValue = null;
    clearTimer();
    if (visibleHold?.value === mirrored) dropVisible();
  });

  onCleanup(clearTimer);

  return {
    draft,
    preview: (v) => {
      if (!Number.isFinite(v)) return;
      // The new gesture owns the pixels, but the older commit is still
      // pending metadata: it is the correct baseline if this gesture ends
      // back on that value.
      visibleHold = null;
      committed = Number.NaN;
      setDraft(v);
    },
    commit: (v) => {
      if (!Number.isFinite(v)) {
        committed = Number.NaN;
        dropVisible();
        return false;
      }
      // pointerup + change often end the same gesture. The first commit arms
      // the hold; the duplicate must neither dispatch nor replace it.
      if (v === committed) return false;
      committed = v;

      const mirrored = readValue();
      const baseline = pendingValue ?? mirrored;
      if (v === baseline) {
        if (v === mirrored && pendingValue === null) {
          // Released exactly where the mirror already is: nothing to commit
          // or wait for. (The runtime preview returns there through the
          // throttled preview stream.)
          dropVisible();
        } else {
          // A fast gesture returned to a commit that is still in flight.
          // No duplicate setter is needed, but the pixels still wait for it.
          arm(v, false);
        }
        return false;
      }

      arm(v, true);
      return true;
    },
    hold: (v) => {
      if (!Number.isFinite(v)) {
        dropVisible();
        return;
      }
      committed = v;
      if (v === readValue() && pendingValue === null) {
        dropVisible();
        return;
      }
      arm(v, true);
    },
    cancel: () => {
      committed = Number.NaN;
      dropVisible();
    },
  };
}
