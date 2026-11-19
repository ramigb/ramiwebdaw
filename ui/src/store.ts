/**
 * The read-only mirror of core state. It is only ever populated by
 * `get_context` replies — the UI never edits it locally. Gesture previews
 * (a tempo field being typed in, a knob mid-drag) live in component-local
 * signals and commit through `dispatch` once, on release.
 *
 * Must be called under a component so onMount/onCleanup apply: the mirror
 * queries once on mount, then re-queries on every transport `onChange`.
 */
import { createSignal, onCleanup, onMount, type Accessor } from "solid-js";
import type { Transport } from "./transport";

/** Shape of the `get_context` reply (crates/core/src/core.rs `context()`). */
export interface ProjectContext {
  project: {
    name: string;
    tempo_bpm: number;
    schema_version: number;
  };
  can_undo: boolean;
  can_redo: boolean;
  project_path: string | null;
  open_tx_label: string | null;
  warnings: unknown[];
}

export function createMirror(
  transport: Transport,
): Accessor<ProjectContext | undefined> {
  const [context, setContext] = createSignal<ProjectContext>();

  // A stale reply (overtaken by a newer query) must not overwrite fresher state.
  let seq = 0;
  const refresh = () => {
    const mine = ++seq;
    transport.query({ query: "get_context", args: {} }).then(
      (value) => {
        if (mine === seq) setContext(value as ProjectContext);
      },
      () => {
        // Keep the last good mirror on transport failure.
      },
    );
  };

  onMount(refresh);
  onCleanup(transport.onChange(refresh));

  return context;
}
