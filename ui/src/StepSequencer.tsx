/**
 * Pattern editor "Steps" view — a DOM step sequencer for the first
 * pattern of the first instrument track. Kit pads — or slicer slices,
 * one row per marker — are the rows and 16th-note steps the cells; a
 * row can run its own step count (polymeter) via `set_row_length`,
 * edited in the Instrument panel's per-pad strip.
 *
 * A row is just its pad name and its steps: clicking the name selects
 * the pad (view state in padSelection.ts — the Instrument panel's
 * "Pad" strip then edits it) and highlights the row. Beat numbers sit
 * above the grid and every second beat shades its cells.
 *
 * The grid is a read-only mirror: every edit is a `dispatch` —
 * `toggle_step` on a cell click, `update_notes` from the docked
 * per-step strip, `set_swing`/`set_pattern_length` from the toolbar —
 * followed by a `get_pattern` re-query. Project state is never mutated
 * locally. Selecting an on-cell (Shift+click, or Shift+Enter on the
 * focused cell) opens the strip. A right-click
 * tap or drag erases. Clicking a pad name plays it (`audition_note`);
 * clicking a step number moves the playhead to that step of the
 * pattern's first clip in the Playlist (`set_playhead` via `seek`).
 */
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  onCleanup,
  Show,
  type Accessor,
} from "solid-js";
import type { Command, Transport } from "./transport";
import type { ProjectContext } from "./store";
import {
  openPatternTarget,
  parsePattern,
  patternPlayPos,
  patternSongTick,
  type PatternView,
} from "./openPattern";
import { sampleDropTarget } from "./sampleDrag";
import { addPadFromFile, loadFileOnPad, PATH_REF } from "./audioDrop";
import { addInstrumentTrack, newPatternOnTrack } from "./trackActions";
import { actionForCmd, uiError, type UiError } from "./uiError";
import { effectivePad, padLabel, setPadPick } from "./padSelection";
import {
  flashStatus,
  flashTagAt,
  FlashRing,
  FlashStatus,
  hostFlash,
  type FlashHost,
} from "./editFlash";
import "./steps.css";
import DiceBar, { slotOfPattern } from "./DiceBar";

const STEP_TICKS = 240;
const ERASE_DRAG_PX = 4;
const ERASE_SAMPLE_PX = 8;

/** `SLICER_ROOT_DEFAULT` in model.rs — the root a slicer row parse
 * falls back to when the reply's root_key is unusable. */
const SLICER_ROOT_DEFAULT = 36;

/** A kit row's pad — only the id the row's sample drop and the
 * Instrument panel's strip need; `null` on slicer rows, which have no
 * pads (slices are moved with `set_slice_markers`). */
interface PadRef {
  id: string;
  mute: boolean;
  solo: boolean;
}

interface RowView {
  key: number;
  label: string;
  pad: PadRef | null;
}

/** `get_track` reply → rows + whether the instrument is a slicer. The
 * reply is untrusted: keep only valid pads/markers and fall back the
 * way materialize does. */
function parseRows(
  reply: unknown,
  audio?: Record<string, { name?: unknown }>,
): { rows: RowView[]; slicer: boolean } {
  const track = (reply as { track?: unknown })?.track;
  const instrument = (track as { kind?: { instrument?: unknown } })?.kind
    ?.instrument;
  const inst = instrument as {
    type?: unknown;
    markers_sec?: unknown;
    root_key?: unknown;
  };
  if (inst?.type === "slicer") {
    // One row per slice marker: slice i plays at key root_key + i.
    const markers = Array.isArray(inst.markers_sec)
      ? inst.markers_sec.filter(
          (m) => typeof m === "number" && Number.isFinite(m),
        )
      : [];
    const root =
      typeof inst.root_key === "number" &&
      Number.isInteger(inst.root_key) &&
      inst.root_key >= 0 &&
      inst.root_key <= 127
        ? inst.root_key
        : SLICER_ROOT_DEFAULT;
    return {
      slicer: true,
      rows: markers.flatMap((_, i) =>
        root + i <= 127
          ? [{ key: root + i, label: `Slice ${i + 1}`, pad: null }]
          : [],
      ),
    };
  }
  const pads = (instrument as { mode?: { pads?: unknown } })?.mode?.pads;
  if (!Array.isArray(pads)) return { rows: [], slicer: false };
  return {
    slicer: false,
    rows: pads.flatMap((p) => {
      const id = (p as { id?: unknown })?.id;
      const key = (p as { key?: unknown })?.key;
      if (
        typeof id !== "string" ||
        id === "" ||
        typeof key !== "number" ||
        !Number.isInteger(key) ||
        key < 0 ||
        key > 127
      ) {
        return [];
      }
      const rec = p as { sample?: unknown; mute?: unknown; solo?: unknown };
      return [
        {
          key,
          label: padLabel(rec.sample, audio),
          pad: { id, mute: rec.mute === true, solo: rec.solo === true },
        },
      ];
    }),
  };
}

export default function StepSequencer(props: {
  transport: Transport;
  context: Accessor<ProjectContext | undefined>;
  /** Transport mirror: playing flag and song playhead (ticks). */
  playing?: Accessor<boolean>;
  playhead?: Accessor<number>;
  /** Move the playhead (`set_playhead`); a step-number click calls it. */
  seek?: (ticks: number) => void;
}) {
  const [rows, setRows] = createSignal<RowView[]>([]);
  const [slicer, setSlicer] = createSignal(false);
  const [pattern, setPattern] = createSignal<PatternView | null>(null);
  const [selected, setSelected] = createSignal<{
    key: number;
    step: number;
  } | null>(null);
  const [erasePreview, setErasePreview] = createSignal<ReadonlySet<string>>(
    new Set(),
  );
  const [error, setError] = createSignal<UiError | null>(null);
  const [creating, setCreating] = createSignal(false);

  // The open pattern — `show`'s view.target when it names one, else the
  // first instrument track's active slot variant — discovered from the
  // get_context mirror, never from local state (openPattern.ts).
  const openTarget = createMemo(() => openPatternTarget(props.context()));
  const trackId = () => openTarget().trackId;
  const patternId = () => openTarget().patternId;

  // The track Steps is pointed at — used to tell an audio track's
  // "nothing to step-edit" state apart from a missing pattern.
  const openTrack = createMemo(() =>
    props.context()?.project.tracks?.find((t) => t.id === trackId()),
  );

  // Detail queries: rows from get_track, notes/swing/lengths from
  // get_pattern. Both re-run on mount, when the ids change, and on every
  // transport change event — plus after each dispatch below.
  let seq = 0;
  const refresh = () => {
    const mine = ++seq;
    const tid = trackId();
    if (tid === undefined) {
      setRows([]);
      setSlicer(false);
    } else {
      props.transport.query({ query: "get_track", args: { track: tid } }).then(
        (v) => {
          if (mine !== seq) return;
          const parsed = parseRows(v, props.context()?.project.audio);
          setRows(parsed.rows);
          setSlicer(parsed.slicer);
        },
        () => {
          // Keep the last good rows on transport failure.
        },
      );
    }
    const pid = patternId();
    if (pid === undefined) {
      setPattern(null);
    } else {
      props.transport
        .query({ query: "get_pattern", args: { pattern: pid } })
        .then(
          (v) => {
            if (mine === seq) setPattern(parsePattern(v));
          },
          () => {
            // Keep the last good pattern on transport failure.
          },
        );
    }
  };

  createEffect(() => {
    trackId();
    patternId();
    refresh();
  });
  onCleanup(props.transport.onChange(refresh));

  const anyPadSolo = createMemo(() => rows().some((r) => r.pad?.solo === true));

  const togglePadMute = (pad: PadRef) => {
    const tid = trackId();
    if (tid === undefined || readOnly()) return;
    run({
      cmd: "update_pad",
      args: { track: tid, pad: pad.id, mute: !pad.mute },
    });
  };

  const togglePadSolo = (pad: PadRef) => {
    const tid = trackId();
    if (tid === undefined || readOnly()) return;
    run({
      cmd: "update_pad",
      args: { track: tid, pad: pad.id, solo: !pad.solo },
    });
  };

  const patternSteps = createMemo(() =>
    Math.max(1, Math.floor((pattern()?.length_ticks ?? 0) / STEP_TICKS)),
  );

  const rowLength = (key: number) =>
    pattern()?.row_lengths[String(key)] ?? patternSteps();

  /** The pattern-wide step sounding now, or null when it isn't playing. */
  const playStep = createMemo(() => {
    if (props.playing?.() !== true) return null;
    const pos = patternPlayPos(
      props.context(),
      patternId(),
      props.playhead?.() ?? 0,
    );
    return pos === null ? null : Math.floor(pos / STEP_TICKS);
  });

  const notesAt = (key: number, step: number) =>
    (pattern()?.notes ?? []).filter(
      (n) => n.key === key && n.start === step * STEP_TICKS,
    );

  // The strip edits every note on the selected cell (toggle_step only
  // ever writes one, but the query reply is untrusted).
  const selNotes = createMemo(() => {
    const s = selected();
    return s === null ? [] : notesAt(s.key, s.step);
  });

  const selLabel = () => {
    const s = selected();
    if (s === null) return "";
    return rows().find((r) => r.key === s.key)?.label ?? `key ${s.key}`;
  };

  // M15 remote-edit flashes: a peer's (or their agent's) edit rings
  // the grid in their color when the track or pattern entity was
  // touched, and the row when its pad or one of its notes was — the
  // first flashed element per peer carries the name tag. Pure
  // rendering off the shared peers store.
  const noteIdsAt = (key: number): string[] =>
    (pattern()?.notes ?? []).filter((n) => n.key === key).map((n) => n.id);

  /** Entity ids a row renders as: its pad plus every note on it. */
  const rowFlashIds = (row: RowView): (string | undefined)[] => [
    row.pad?.id,
    ...noteIdsAt(row.key),
  ];

  // Rows come before the grid in host order: a row flash of the same
  // peer suppresses the grid ring (the row is the more precise
  // answer) and takes the peer's one name tag.
  const flashHosts = createMemo<FlashHost[]>(() => [
    ...rows().map((r) => ({ el: `row-${r.key}`, ids: rowFlashIds(r) })),
    { el: "grid", ids: [trackId(), patternId()] },
  ]);
  const gridFlash = () => hostFlash([trackId(), patternId()]);
  const gridRing = () =>
    rows().some((r) => hostFlash(rowFlashIds(r))?.key === gridFlash()?.key)
      ? undefined
      : gridFlash();
  const flashTags = flashTagAt(flashHosts);
  const flashLines = flashStatus(flashHosts, (id) => {
    if (id === trackId()) return openTrack()?.name;
    if (id === patternId()) return pattern()?.name;
    const note = (pattern()?.notes ?? []).find((n) => n.id === id);
    return rows().find((r) => r.pad?.id === id || r.key === note?.key)?.label;
  });

  // While a history preview is active (get_context's `previewing`) the
  // grid is read-only: edit gestures dispatch nothing — the scrubber's
  // banner explains "Restore or go back to edit".
  const readOnly = () => props.context()?.previewing != null;

  const run = (
    cmd: Command,
    revert?: {
      input: HTMLInputElement | HTMLSelectElement;
      mirror: () => string;
    },
  ) => {
    // A field edit while read-only snaps back to the mirror value.
    if (readOnly()) {
      if (revert) revert.input.value = revert.mirror();
      return;
    }
    props.transport.dispatch(cmd).then(
      (r) => {
        if (r.ok) {
          setError(null);
          refresh();
        } else {
          setError(uiError(actionForCmd(cmd.cmd), r.error));
          if (revert) revert.input.value = revert.mirror();
        }
      },
      (e) => {
        setError(uiError(actionForCmd(cmd.cmd), e));
        if (revert) revert.input.value = revert.mirror();
      },
    );
  };

  const toggle = (key: number, step: number) => {
    const pid = patternId();
    if (pid !== undefined) {
      run({ cmd: "toggle_step", args: { pattern: pid, key, step } });
    }
  };

  /** FL-style: a step number plays from that step of the pattern's
   * first clip in the Playlist. */
  const seekStep = (step: number) => {
    const tick = patternSongTick(props.context(), patternId(), step * STEP_TICKS);
    if (tick === null) {
      setError({
        text: "This pattern isn't playing anywhere in the Playlist yet. Place it there (or unmute its clip, or make it the active alternative), then a step number plays from that spot.",
      });
      return;
    }
    setError(null);
    props.seek?.(tick);
  };

  const select = (key: number, step: number) => {
    setSelected(notesAt(key, step).length > 0 ? { key, step } : null);
  };

  type EraseDrag = {
    pointerId: number;
    startX: number;
    startY: number;
    lastX: number;
    lastY: number;
    startKey: number;
    startStep: number;
    active: boolean;
    ids: Set<string>;
    pattern: string;
    captureEl: Element | null;
  };
  let eraseDrag: EraseDrag | null = null;

  const eraseIdsForCell = (key: number, step: number) => {
    if (notesAt(key, step).length === 0) return [];
    const len = rowLength(key);
    return (pattern()?.notes ?? []).flatMap((n) => {
      if (n.key !== key || n.start % STEP_TICKS !== 0) return [];
      return Math.floor(n.start / STEP_TICKS) % len === step ? [n.id] : [];
    });
  };

  const collectEraseCell = (key: number, step: number) => {
    const d = eraseDrag;
    if (d === null || !d.active) return;
    let changed = false;
    for (const id of eraseIdsForCell(key, step)) {
      if (!d.ids.has(id)) {
        d.ids.add(id);
        changed = true;
      }
    }
    if (changed) setErasePreview(new Set(d.ids));
  };

  const eraseCellFromElement = (target: Element | null) => {
    const cell = target?.closest("[data-step-key]");
    if (cell == null) return null;
    const key = Number(cell.getAttribute("data-step-key"));
    const step = Number(cell.getAttribute("data-step-step"));
    if (!Number.isInteger(key) || !Number.isInteger(step)) return null;
    return { key, step };
  };

  const eraseCellFromEvent = (e: PointerEvent) => {
    const target = e.target;
    return eraseCellFromElement(target instanceof Element ? target : null);
  };

  const eraseCellAtPoint = (x: number, y: number) => {
    let hit: Element | null = null;
    try {
      hit = document.elementFromPoint(x, y);
    } catch {
      hit = null;
    }
    return eraseCellFromElement(hit);
  };

  const endEraseListeners = () => {
    window.removeEventListener("pointermove", onEraseWindowMove);
    window.removeEventListener("pointerup", onEraseWindowUp);
    window.removeEventListener("pointercancel", onEraseWindowCancel);
  };

  const finishErase = (commit: boolean) => {
    const d = eraseDrag;
    if (d === null) return;
    endEraseListeners();
    eraseDrag = null;
    try {
      d.captureEl?.releasePointerCapture(d.pointerId);
    } catch {
      // no capture support in this environment
    }
    if (commit && !d.active) {
      // A right-click tap (no drag) erases just the cell it landed on.
      d.active = true;
      for (const id of eraseIdsForCell(d.startKey, d.startStep)) d.ids.add(id);
    }
    const ids = [...d.ids];
    setErasePreview(new Set<string>());
    if (!commit || !d.active || ids.length === 0) return;
    run({ cmd: "remove_notes", args: { pattern: d.pattern, note_ids: ids } });
  };

  const onEraseWindowMove = (e: PointerEvent) => {
    const d = eraseDrag;
    if (d === null) return;
    if (typeof e.pointerId === "number" && e.pointerId !== d.pointerId) return;
    const eventCell =
      eraseCellAtPoint(e.clientX, e.clientY) ?? eraseCellFromEvent(e);
    const crossedCell =
      eventCell !== null &&
      (eventCell.key !== d.startKey || eventCell.step !== d.startStep);
    if (!d.active) {
      const dx = e.clientX - d.startX;
      const dy = e.clientY - d.startY;
      if (
        Math.max(Math.abs(dx), Math.abs(dy)) < ERASE_DRAG_PX &&
        !crossedCell
      ) {
        return;
      }
      d.active = true;
      collectEraseCell(d.startKey, d.startStep);
    }
    if (eventCell !== null) collectEraseCell(eventCell.key, eventCell.step);
    const x1 = e.clientX;
    const y1 = e.clientY;
    const distance = Math.hypot(x1 - d.lastX, y1 - d.lastY);
    const samples = Math.max(1, Math.ceil(distance / ERASE_SAMPLE_PX));
    for (let i = 1; i <= samples; i++) {
      const x = d.lastX + ((x1 - d.lastX) * i) / samples;
      const y = d.lastY + ((y1 - d.lastY) * i) / samples;
      const cell = eraseCellAtPoint(x, y);
      if (cell !== null) collectEraseCell(cell.key, cell.step);
    }
    d.lastX = x1;
    d.lastY = y1;
  };

  const onEraseWindowUp = (e: PointerEvent) => {
    const d = eraseDrag;
    if (d === null) return;
    if (typeof e.pointerId === "number" && e.pointerId !== d.pointerId) return;
    finishErase(true);
  };

  const onEraseWindowCancel = (e: PointerEvent) => {
    const d = eraseDrag;
    if (d === null) return;
    if (typeof e.pointerId === "number" && e.pointerId !== d.pointerId) return;
    finishErase(false);
  };

  const beginErase = (e: PointerEvent, key: number, step: number) => {
    if (e.button !== 2) return;
    e.preventDefault();
    const pid = patternId();
    if (readOnly() || pid === undefined || eraseDrag !== null) return;
    const captureEl =
      e.currentTarget instanceof Element ? e.currentTarget : null;
    eraseDrag = {
      pointerId: typeof e.pointerId === "number" ? e.pointerId : 0,
      startX: e.clientX,
      startY: e.clientY,
      lastX: e.clientX,
      lastY: e.clientY,
      startKey: key,
      startStep: step,
      active: false,
      ids: new Set(),
      pattern: pid,
      captureEl,
    };
    try {
      captureEl?.setPointerCapture(eraseDrag.pointerId);
    } catch {
      // no capture support in this environment
    }
    window.addEventListener("pointermove", onEraseWindowMove);
    window.addEventListener("pointerup", onEraseWindowUp);
    window.addEventListener("pointercancel", onEraseWindowCancel);
  };

  onCleanup(() => {
    endEraseListeners();
    eraseDrag = null;
  });

  // Kit rows are drop targets for browser samples: dropping a
  // `kit:<name>` ref on a row commits one `update_pad` for that row's
  // pad. Slicer rows take no drops — their audio is the slicer's file.
  const [dropRow, setDropRow] = createSignal<number | null>(null);

  const onRowDrop = (row: RowView, sample: string) => {
    setDropRow(null);
    if (row.pad === null) return;
    const tid = trackId();
    if (tid === undefined) return;
    if (sample.startsWith(PATH_REF)) {
      if (readOnly()) return;
      loadFileOnPad(props.transport, tid, row.pad.id, sample.slice(PATH_REF.length)).then(
        () => {
          setError(null);
          refresh();
        },
        (e: unknown) => setError(uiError("load that sample on the pad", e)),
      );
      return;
    }
    run({
      cmd: "update_pad",
      args: { track: tid, pad: row.pad.id, sample },
    });
  };

  // The pad the Instrument panel's strip edits — the clicked pick or
  // the kit's first pad (padSelection.ts); the matching row stays
  // highlighted so the strip's "Pad" always has a visible owner.
  const selPadId = () =>
    effectivePad(
      trackId(),
      rows().flatMap((r) => (r.pad !== null ? [r.pad] : [])),
    )?.id;

  // "Add pad" takes the lowest free MIDI key from 36 up (the GM drum
  // range starts there) — the new pad plays kit:kick until the user
  // drops a sample on its row.
  const nextFreeKey = () => {
    const used = new Set(rows().map((r) => r.key));
    for (let k = 36; k <= 127; k++) {
      if (!used.has(k)) return k;
    }
    return undefined;
  };

  // A sample dropped anywhere in Steps but on a row becomes a new pad
  // (rows are nested drop targets, so they win over this one).
  const [dropNew, setDropNew] = createSignal(false);
  const onPanelDrop = (sample: string) => {
    setDropNew(false);
    const tid = trackId();
    if (view() !== "grid" || slicer() || readOnly() || tid === undefined) {
      return;
    }
    const key = nextFreeKey();
    if (key === undefined) {
      setError({
        text: "This kit has a pad on every key from 36 to 127. Drop the sample on an existing row to replace its sound.",
      });
      return;
    }
    if (!sample.startsWith(PATH_REF)) {
      run({ cmd: "add_pad", args: { track: tid, key, sample } });
      return;
    }
    addPadFromFile(props.transport, tid, key, sample.slice(PATH_REF.length)).then(
      () => {
        setError(null);
        refresh();
      },
      (e: unknown) => setError(uiError("add a pad from that sample", e)),
    );
  };

  const addPad = () => {
    const tid = trackId();
    const key = nextFreeKey();
    if (tid === undefined || key === undefined) return;
    run({ cmd: "add_pad", args: { track: tid, key, sample: "kit:kick" } });
  };

  const updateSelected = (fields: { vel?: number; detune?: number }) => {
    const pid = patternId();
    const ids = selNotes().map((n) => n.id);
    if (pid === undefined || ids.length === 0) return;
    run({
      cmd: "update_notes",
      args: { pattern: pid, updates: ids.map((id) => ({ id, ...fields })) },
    });
  };

  const createDrumPattern = async () => {
    if (readOnly()) return;
    setCreating(true);
    setError(null);
    try {
      const tid = trackId();
      // A pattern + its clip at bar 1 (plus the track itself when the
      // project has none): one undo step that plays right away.
      if (tid === undefined) {
        await addInstrumentTrack(props.transport, null, "drum track");
      } else {
        await newPatternOnTrack(props.transport, tid);
      }
      refresh();
    } catch (e) {
      setError(uiError("create the pattern", e));
    } finally {
      setCreating(false);
    }
  };

  const view = createMemo<"loading" | "empty" | "audio" | "grid">(() => {
    if (props.context() === undefined) return "loading";
    if (openTrack()?.kind?.type === "audio") return "audio";
    if (patternId() === undefined) return "empty";
    return pattern() === null ? "loading" : "grid";
  });

  return (
    <div
      class="step-sequencer"
      data-testid="step-sequencer"
      tabIndex={-1}
      ref={(el) =>
        sampleDropTarget(el, {
          drop: onPanelDrop,
          hover: (on) => setDropNew(on && view() === "grid" && !slicer()),
        })
      }
    >
      <Show
        when={view() === "grid"}
        fallback={
          view() === "audio" ? (
            <div class="seq-empty" data-testid="step-seq-audio">
              <p>
                Audio track — it plays audio clips; there is no pattern to
                step-edit.
              </p>
            </div>
          ) : view() === "empty" ? (
            <div class="seq-empty">
              <p>
                {openTrack()
                  ? `${openTrack()!.name} has no pattern yet.`
                  : "No drum pattern in this project yet."}
              </p>
              <button
                type="button"
                data-testid="new-pattern-button"
                disabled={creating()}
                title="Create a one-bar pattern on this track and place it at bar 1 of the Playlist (one undo step)."
                onClick={createDrumPattern}
              >
                {openTrack() ? "New pattern" : "New drum pattern"}
              </button>
            </div>
          ) : (
            <p class="seq-empty">Loading…</p>
          )
        }
      >
        <div class="seq-toolbar">
          <span class="seq-title" data-testid="pattern-name">
            {pattern()?.name}
          </span>
          <label class="seq-field">
            Steps
            <input
              data-testid="pattern-length-input"
              type="number"
              min={1}
              max={1024}
              step={1}
              value={patternSteps()}
              title="Pattern length in 16th-note steps (1–1024; 16 is one bar)."
              onChange={(e) => {
                const pid = patternId();
                if (pid === undefined) return;
                const input = e.currentTarget;
                run(
                  {
                    cmd: "set_pattern_length",
                    args: {
                      pattern: pid,
                      length_ticks:
                        Math.round(Number(input.value)) * STEP_TICKS,
                      // Growing the pattern grows its playlist clips
                      // in the same commit, so the new steps sound.
                      resize_clips: true,
                    },
                  },
                  { input, mirror: () => String(patternSteps()) },
                );
              }}
            />
          </label>
          <label class="seq-field">
            Swing
            <input
              data-testid="swing-input"
              type="range"
              min={0}
              max={100}
              step={1}
              value={Math.round((pattern()?.swing ?? 0) * 100)}
              title="Swing 0–100%: delays every second 16th note at playback; it is not written into the notes."
              onChange={(e) => {
                const pid = patternId();
                if (pid === undefined) return;
                const input = e.currentTarget;
                run(
                  {
                    cmd: "set_swing",
                    args: {
                      pattern: pid,
                      amount: Number(input.value) / 100,
                    },
                  },
                  {
                    input,
                    mirror: () =>
                      String(Math.round((pattern()?.swing ?? 0) * 100)),
                  },
                );
              }}
            />
            <span class="seq-value">
              {Math.round((pattern()?.swing ?? 0) * 100)}%
            </span>
          </label>
          <DiceBar
            transport={props.transport}
            context={props.context}
            slotId={() => slotOfPattern(props.context(), patternId())}
            testid="steps"
            follow={{ view: "steps", patternId }}
            onError={setError}
          />
        </div>

        <div
          class="step-grid"
          data-testid="step-grid"
          aria-label="Step sequencer"
          style={{
            position: gridRing() !== undefined ? "relative" : undefined,
            // The grid flash is an OUTER ring: an outline just outside
            // the scrollport, so it tints nothing — no label or cell is
            // covered. Outlines never shift layout.
            outline:
              gridRing() !== undefined
                ? `2px solid ${gridRing()!.color}`
                : undefined,
            "outline-offset": gridRing() !== undefined ? "2px" : undefined,
          }}
        >
          <Show when={gridRing()} keyed>
            {(f) => (
              <FlashRing
                bare
                flash={f}
                testid="step-flash-grid"
                tag={flashTags().has("grid")}
                tagTestid="step-flash-tag-grid"
                // The tag stays on the beat numbers' left label gutter;
                // capped to the gutter width it never reaches the "1".
                tagStyle={{
                  "max-width": "calc(var(--step-label-w, 96px) - 2px)",
                }}
              />
            )}
          </Show>
          <div class="step-row step-beats-row">
            <span class="step-row-label" />
            <div class="step-beats" data-testid="step-beats">
              <For each={Array.from({ length: patternSteps() }, (_, i) => i)}>
                {(s) => (
                  <button
                    type="button"
                    class="step-beat"
                    data-testid={
                      s % 4 === 0 ? `beat-num-${s / 4 + 1}` : `step-num-${s + 1}`
                    }
                    aria-label={`Play from step ${s + 1}`}
                    title={`Step ${s + 1}: click to move the playhead here, in the first place this pattern sits in the Playlist.`}
                    onClick={() => seekStep(s)}
                  >
                    {s % 4 === 0 ? s / 4 + 1 : ""}
                  </button>
                )}
              </For>
            </div>
          </div>
          <For each={rows()}>
            {(row) => (
              <div
                class="step-row"
                classList={{
                  "drop-hover": dropRow() === row.key,
                  "pad-selected": row.pad !== null && row.pad.id === selPadId(),
                  dimmed:
                    row.pad !== null &&
                    (row.pad.mute || (anyPadSolo() && !row.pad.solo)),
                }}
                data-testid={`step-row-${row.key}`}
                style={{
                  position:
                    hostFlash(rowFlashIds(row)) !== undefined
                      ? "relative"
                      : undefined,
                }}
                ref={(el) => {
                  if (row.pad === null) return;
                  sampleDropTarget(el, {
                    drop: (sample) => onRowDrop(row, sample),
                    hover: (on) => setDropRow(on ? row.key : null),
                  });
                }}
              >
                <Show when={hostFlash(rowFlashIds(row))} keyed>
                  {(f) => (
                    <FlashRing
                      flash={f}
                      testid={`step-flash-row-${row.key}`}
                      tag={flashTags().has(`row-${row.key}`)}
                      tagTestid={`step-flash-tag-row-${row.key}`}
                      // Ring and fill start past the label gutter so
                      // the pad name's first letter is never covered;
                      // the tag then lands on the cells, which hold no
                      // text.
                      style={{
                        left: "calc(var(--step-label-w, 96px) + var(--space-1))",
                      }}
                    />
                  )}
                </Show>
                <Show
                  when={row.pad}
                  keyed
                  fallback={
                    <span
                      class="step-row-label"
                      title={`${row.label}, MIDI note ${row.key}: a step here plays that slice of the chopped audio.`}
                    >
                      {row.label}
                    </span>
                  }
                >
                  {(pad) => (
                    <div class="step-row-label pad-row-head">
                      <button
                        type="button"
                        class="pad-name"
                        classList={{ selected: pad.id === selPadId() }}
                        data-testid={`pad-name-${row.key}`}
                        aria-pressed={pad.id === selPadId()}
                        title={`Pad ${row.label}, MIDI note ${row.key} — click to hear it and edit its settings in the Instrument panel; drop a sample from the Browser here to change what it plays.`}
                        onClick={() => {
                          const tid = trackId();
                          if (tid !== undefined) {
                            setPadPick({ track: tid, pad: pad.id });
                            // Hear the pad; a failed audition is never worth an error line.
                            void props.transport
                              .dispatch({
                                cmd: "audition_note",
                                args: { track: tid, key: row.key },
                              })
                              .catch(() => {});
                          }
                        }}
                      >
                        {row.label}
                      </button>
                      <span class="pad-ms">
                        <button
                          type="button"
                          class="ms-btn mute"
                          classList={{ active: pad.mute }}
                          data-testid={`pad-mute-${row.key}`}
                          aria-label={`Mute ${row.label}`}
                          aria-pressed={pad.mute}
                          disabled={readOnly()}
                          title={`Mute ${row.label} pad`}
                          onClick={() => togglePadMute(pad)}
                        >
                          M
                        </button>
                        <button
                          type="button"
                          class="ms-btn solo"
                          classList={{ active: pad.solo }}
                          data-testid={`pad-solo-${row.key}`}
                          aria-label={`Solo ${row.label}`}
                          aria-pressed={pad.solo}
                          disabled={readOnly()}
                          title={`Solo ${row.label} pad — while any pad is soloed, only soloed pads on this kit play.`}
                          onClick={() => togglePadSolo(pad)}
                        >
                          S
                        </button>
                      </span>
                    </div>
                  )}
                </Show>
                <div class="step-cells">
                  <For
                    each={Array.from(
                      { length: rowLength(row.key) },
                      (_, i) => i,
                    )}
                  >
                    {(step) => {
                      const cellNotes = () => notesAt(row.key, step);
                      const erasing = () =>
                        cellNotes().some((n) => erasePreview().has(n.id));
                      const on = () => cellNotes().length > 0 && !erasing();
                      const sel = () => {
                        const s = selected();
                        return s?.key === row.key && s.step === step;
                      };
                      return (
                        <button
                          type="button"
                          class="seq-cell"
                          classList={{
                            on: on(),
                            selected: sel(),
                            beat: step % 4 === 0,
                            "beat-alt": Math.floor(step / 4) % 2 === 1,
                            // A row of length L repeats every L steps.
                            playing:
                              playStep() !== null &&
                              playStep()! % rowLength(row.key) === step,
                          }}
                          data-testid={`step-${row.key}-${step}`}
                          data-step-key={row.key}
                          data-step-step={step}
                          aria-label={`${row.label} step ${step + 1}`}
                          aria-pressed={on()}
                          title={`${row.label} step ${step + 1}: click toggles the note; right-click erases it (drag to erase several); Shift+click edits velocity and pitch.`}
                          onClick={(e) => {
                            if (e.shiftKey) select(row.key, step);
                            else toggle(row.key, step);
                          }}
                          onPointerDown={(e) => beginErase(e, row.key, step)}
                          onContextMenu={(e) => {
                            e.preventDefault();
                          }}
                          onKeyDown={(e) => {
                            if (
                              (e.key === "Enter" || e.key === " ") &&
                              e.shiftKey
                            ) {
                              e.preventDefault();
                              select(row.key, step);
                            }
                          }}
                        />
                      );
                    }}
                  </For>
                </div>
              </div>
            )}
          </For>
          <Show when={!slicer()}>
            <div
              class="step-row"
              classList={{ "drop-hover": dropNew() }}
              data-testid="add-pad-row"
            >
              <span class="step-row-label" />
              <button
                type="button"
                data-testid="add-pad"
                disabled={nextFreeKey() === undefined}
                title="Add a pad on the lowest free MIDI key from 36 up — it plays kit:kick until you drop a sample on its row. Or drop a sample from the Browser below the rows to add a pad with it."
                onClick={addPad}
              >
                Add pad
              </button>
            </div>
          </Show>
          <Show when={rows().length === 0}>
            <p class="seq-note" data-testid="step-grid-empty">
              {slicer()
                ? "This slicer has no slice markers."
                : "This track's instrument has no pads."}
            </p>
          </Show>
        </div>

        <Show when={selNotes().length > 0}>
          <div class="step-detail" data-testid="step-detail">
            <span class="seq-detail-title">
              {selLabel()} · step {selected()!.step + 1}
            </span>
            <label class="seq-field">
              Velocity
              <input
                data-testid="step-vel-input"
                type="range"
                min={0}
                max={1}
                step={0.05}
                value={selNotes()[0]?.vel ?? 0.8}
                title="Velocity of this step's note (0–100%)."
                onChange={(e) =>
                  updateSelected({ vel: Number(e.currentTarget.value) })
                }
              />
              <span class="seq-value">
                {Math.round((selNotes()[0]?.vel ?? 0) * 100)}%
              </span>
            </label>
            <label class="seq-field">
              Pitch
              <input
                data-testid="step-pitch-input"
                type="number"
                step={1}
                value={selNotes()[0]?.detune ?? 0}
                title="Pitch offset of this step's note in semitones."
                onChange={(e) => {
                  const v = Number(e.currentTarget.value);
                  if (Number.isFinite(v)) updateSelected({ detune: v });
                }}
              />
              <span class="seq-value">st</span>
            </label>
            <button
              type="button"
              aria-label="Close step details"
              title="Close the per-step editor."
              onClick={() => setSelected(null)}
            >
              ×
            </button>
          </div>
        </Show>
      </Show>
      <Show when={error() !== null}>
        <p
          class="field-error"
          data-testid="step-error"
          role="alert"
          title={error()!.detail}
        >
          {error()!.text}
        </p>
      </Show>
      <FlashStatus lines={flashLines()} />
    </div>
  );
}
