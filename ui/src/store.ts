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

/** A `get_context` section: a named range on the playlist ruler. */
export interface ContextSection {
  id: string;
  name: string;
  start: number;
  end: number;
}

/** A `get_context` energy breakpoint (`project.energy[]`): energy 0–1
 * at `tick`, like `EnergyPoint` in gen/types. */
export interface ContextEnergyPoint {
  tick: number;
  value: number;
}

/**
 * A `get_context` audio file entry, keyed by id under `project.audio`
 * (`import_audio` metadata; the bytes never enter the doc). `seconds`
 * is the duration the core derives at read time.
 */
export interface ContextAudioFile {
  id: string;
  hash: string;
  name: string;
  sample_rate: number;
  channels: number;
  frames: number;
  seconds?: number;
  /** Import order, 1 = first; the latest import has the highest
   * order; 0 = unknown (older project or a bad remote value). */
  order?: number;
}

/** One take of an audio clip: which imported file plays and where in
 * it playback starts. */
export interface ContextTake {
  audio: string;
  src_offset_sec?: number;
}

/** A `pattern_clip` inside `tracks[].clips`: plays a slot's active
 * pattern for `len` ticks. */
export interface ContextPatternClip {
  type: "pattern_clip";
  id: string;
  slot: string;
  start: number;
  len: number;
  offset: number;
  muted: boolean;
}

/** An `audio_clip` inside `tracks[].clips`: plays the active take of
 * `takes` for `len` ticks (audio tracks only). `audio` and
 * `src_offset_sec` are the active take's fields flattened onto the
 * clip by `get_context`. */
export interface ContextAudioClip {
  type: "audio_clip";
  id: string;
  takes: ContextTake[];
  active: number;
  start: number;
  len: number;
  gain_db: number;
  fade_in: number;
  fade_out: number;
  fade_curve: string;
  muted: boolean;
  audio?: string;
  src_offset_sec?: number;
}

/** A clip on a track's timeline, serde-tagged by `type`. */
export type ContextClip = ContextPatternClip | ContextAudioClip;

/**
 * A `get_context` track; kit pads live at `kind.instrument.mode.pads`,
 * melodic samplers at `mode.sample`/`mode.root`, synth params at
 * `instrument.params` (materialized — every registered id is present).
 */
export interface ContextTrack {
  id: string;
  name: string;
  /** `type` is `"instrument"` (with `instrument`) or `"audio"` (with
   * `arm`/`monitor`). */
  kind?: {
    type?: string;
    instrument?: {
      type?: string;
      program?: number;
      percussion?: boolean;
      params?: Record<string, number>;
      /** Slicer instruments only: slice positions and the first slice's
       * MIDI key (slice i plays at root_key + i). */
      markers_sec?: unknown[];
      root_key?: unknown;
      mode?: {
        type?: string;
        pads?: unknown[];
        sample?: string;
        root?: number;
      };
    };
    arm?: boolean;
    monitor?: boolean;
  };
  /** Clips on the track's timeline (pattern clips on instrument
   * tracks, audio clips on audio tracks). */
  clips?: ContextClip[];
}

/**
 * An open merge conflict in `get_context → conflicts` (`merge_branch`
 * reports them; `resolve_conflict` consumes them). `ours`/`theirs`/
 * `merged` are the entity values on each side — shape depends on
 * `entity` (a note object for `"note"`).
 */
export interface ContextConflict {
  id: string;
  entity: string;
  entity_id: string;
  kind: string;
  fields: string[];
  ours: unknown;
  theirs: unknown;
  merged: unknown;
}

/** Shape of the `get_context` reply (crates/core/src/core.rs `context()`). */
export interface ProjectContext {
  project: {
    name: string;
    tempo_bpm: number;
    key?: { root: string; scale: string };
    schema_version: number;
    tracks?: ContextTrack[];
    patterns?: Record<string, ContextPattern>;
    slots?: Record<string, ContextSlot>;
    sections?: ContextSection[];
    energy?: ContextEnergyPoint[];
    audio?: Record<string, ContextAudioFile>;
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
  /** The `preview_moment` id being previewed, or null/absent when the
   * live project is shown. While set, edit views are read-only. */
  previewing?: string | null;
  /** The live branch — `list_branches` carries the full list. */
  branch?: { id: string; name: string | null };
  /** Open merge conflicts from the last `merge_branch` — runtime
   * state, `[]` when none. */
  conflicts?: ContextConflict[];
  warnings: unknown[];
}

/**
 * The get_context accessor plus a manual `refresh`: commands that reply
 * `changed:false` fire no change event, yet can still alter the reply —
 * `preview_moment` writes the top-level `previewing` field. Callers of
 * such commands re-query through `mirror.refresh()` (the same pattern
 * as `createTransportMirror` after `play`/`stop`).
 */
export interface ContextMirror extends Accessor<ProjectContext | undefined> {
  refresh(): void;
}

export function createMirror(transport: Transport): ContextMirror {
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

  const mirror = (() => context()) as ContextMirror;
  mirror.refresh = refresh;
  return mirror;
}

/** Shape of the `get_transport` reply (crates/core/src/core.rs). */
export interface TransportView {
  playing: boolean;
  playhead_ticks: number;
  loop_region: { start: number; end: number } | null;
  metronome: { enabled: boolean };
  audio_device: string | null;
  /** The running recording (`start_recording` sets it,
   * `stop_recording` clears it): the tick it began on and the audio
   * track ids armed at that moment. Null when not recording. */
  recording: { start_tick: number; tracks: string[] } | null;
  /** The moment id whose snapshot the ENGINE was last sent, or null
   * for the live project. With no
   * engine attached, the core's own preview id (get_context's
   * `previewing`). */
  previewing: string | null;
  /** The timeline tick a queued quantized alternative switch
   * (`set_active_alternative` with quantize bar/beat while playing)
   * lands on — a multiple of the quantum strictly after the playhead —
   * or null when no switch is pending. The loop start when the loop
   * wraps first. Clears when the swap lands (stop lands it at once). */
  pending_switch_ticks: number | null;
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
