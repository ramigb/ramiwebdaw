/**
 * The read-only mirror of core state. It is only ever populated by
 * `get_context` replies — the UI never edits it locally. Gesture previews
 * (a tempo field being typed in, a knob mid-drag) live in component-local
 * signals and commit through `dispatch` once, on release.
 *
 * Must be called under a component so onMount/onCleanup apply: the mirror
 * queries once on mount, then re-queries on every transport `onChange`.
 */
import {
  createEffect,
  createSignal,
  onCleanup,
  onMount,
  type Accessor,
} from "solid-js";
import type { Transport } from "./transport";

/** A note inside a `get_context` pattern (same shape as `get_pattern`). */
export interface ContextNote {
  id: string;
  key: number;
  start: number;
  len: number;
  vel: number;
  detune: number;
}

/** A `get_context` pattern entry, keyed by id under `project.patterns`. */
export interface ContextPattern {
  id: string;
  name: string;
  length_ticks: number;
  swing: number;
  row_lengths?: Record<string, number>;
  notes?: ContextNote[];
}

/** A `get_context` slot: a stack of pattern alternatives on one track. */
export interface ContextSlot {
  id: string;
  track: string;
  variants: string[];
  active: number;
  keeper: number | null;
}

/**
 * A `get_context` track; kit pads live at `kind.instrument.mode.pads`,
 * melodic samplers at `mode.sample`/`mode.root`, synth params at
 * `instrument.params` (materialized — every registered id is present).
 */
export interface ContextTrack {
  id: string;
  name: string;
  kind?: {
    type?: string;
    instrument?: {
      type?: string;
      params?: Record<string, number>;
      mode?: {
        type?: string;
        pads?: unknown[];
        sample?: string;
        root?: number;
      };
    };
  };
}

/** Shape of the `get_context` reply (crates/core/src/core.rs `context()`). */
export interface ProjectContext {
  project: {
    name: string;
    tempo_bpm: number;
    schema_version: number;
    tracks?: ContextTrack[];
    patterns?: Record<string, ContextPattern>;
    slots?: Record<string, ContextSlot>;
    loop_region?: { start: number; end: number } | null;
    metronome?: { enabled: boolean };
  };
  /** Runtime view state `show`/`select` set in core (`ViewState`). */
  view?: {
    view?: string;
    target?: string | null;
    range?: { start: number; end: number } | null;
    selection?: string[];
  } | null;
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
    transport.query({ query: "get_context", args: { full: true } }).then(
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

/** Shape of the `get_transport` reply (crates/core/src/core.rs). */
export interface TransportView {
  playing: boolean;
  playhead_ticks: number;
  loop_region: { start: number; end: number } | null;
  metronome: { enabled: boolean };
  audio_device: string | null;
}

// jsdom in tests may lack rAF; a ~60 fps timeout keeps the same polling pace.
const scheduleFrame: (cb: () => void) => number =
  typeof requestAnimationFrame === "function"
    ? (cb) => requestAnimationFrame(cb)
    : (cb) => setTimeout(cb, 16) as unknown as number;
const cancelFrame: (id: number) => void =
  typeof cancelAnimationFrame === "function"
    ? (id) => cancelAnimationFrame(id)
    : (id) => clearTimeout(id);

/**
 * Mirror of the runtime transport state (`get_transport`): playing flag,
 * playhead, loop region, metronome, selected audio device. Playing and the
 * playhead are runtime-only — they never appear in `get_context` and a
 * `play`/`stop`/`set_playhead` dispatch returns `changed:false`, so callers
 * must run `refresh()` after those commands.
 *
 * While `playing` is true the mirror re-queries once per animation frame so
 * the position readout and playhead track the engine.
 */
export function createTransportMirror(transport: Transport): {
  state: Accessor<TransportView | undefined>;
  refresh: () => void;
} {
  const [state, setState] = createSignal<TransportView>();
  let seq = 0;
  let disposed = false;

  const refresh = () => {
    const mine = ++seq;
    transport.query({ query: "get_transport", args: {} }).then(
      (value) => {
        if (!disposed && mine === seq) setState(value as TransportView);
      },
      () => {
        // Keep the last good state on transport failure.
      },
    );
  };

  // shortcut: rAF polling of get_transport; upgrade to an engine position event if it costs CPU
  createEffect(() => {
    if (!state()?.playing) return;
    const id = scheduleFrame(refresh);
    onCleanup(() => cancelFrame(id));
  });

  onMount(refresh);
  onCleanup(transport.onChange(refresh));
  onCleanup(() => {
    disposed = true;
  });

  return { state, refresh };
}
