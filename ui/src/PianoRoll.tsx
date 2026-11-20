/**
 * Pattern editor "Piano" view — a canvas piano roll over the same open
 * pattern the step sequencer edits (openPatternTarget). DOM is used only
 * for the toolbar; the grid is one canvas inside a scroll container.
 *
 * Every edit is a dispatch: clicking empty space writes `add_notes`,
 * note drags and resizes preview locally and commit ONE `update_notes`
 * on release (one undo step), Delete and Ctrl+D go through
 * `remove_notes`/`add_notes`. Selection is UI-local for M4.
 */
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  onCleanup,
  onMount,
  Show,
  type Accessor,
} from "solid-js";
import type { Command, Transport } from "./transport";
import type { ProjectContext } from "./store";
import {
  openPatternTarget,
  parsePattern,
  type NoteView,
  type PatternView,
} from "./openPattern";

const STEP_TICKS = 240; // 1/16 note at PPQ 960
const BAR_TICKS = 3840; // 4/4 bar
const KEY_COUNT = 128;
const ROW_H = 16;
const PX_PER_STEP = 40;
const PX_PER_TICK = PX_PER_STEP / STEP_TICKS;
const GRID_H = KEY_COUNT * ROW_H;
const RESIZE_PX = 6;
const DRAG_PX = 4;

/** Snap choices in the toolbar; `ticks: 0` means snap off. */
const SNAPS = [
  { label: "1/4", ticks: 960 },
  { label: "1/8", ticks: 480 },
  { label: "1/16", ticks: 240 },
  { label: "1/32", ticks: 120 },
  { label: "Off", ticks: 0 },
];

// Flat colors mirror theme.css — canvas can't read CSS vars cheaply.
const C_WHITE_ROW = "#20242b";
const C_BLACK_ROW = "#1a1d23";
const C_C_LINE = "#3a3f4a";
const C_STEP_LINE = "#242832";
const C_BEAT_LINE = "#2a2e36";
const C_BAR_LINE = "#4a5160";
const C_NOTE = "#4f8cff";
const C_NOTE_SEL = "#8fb6ff";
const C_MARQUEE = "rgba(79, 140, 255, 0.15)";
const C_MARQUEE_EDGE = "#4f8cff";

const BLACK_KEYS = new Set([1, 3, 6, 8, 10]); // C# D# F# G# A# in an octave

const yForKey = (key: number) => (127 - key) * ROW_H;
const keyAtY = (y: number) =>
  Math.max(0, Math.min(127, 127 - Math.floor(y / ROW_H)));

interface DragBase {
  startX: number;
  startY: number;
  moved: boolean;
}
type Drag =
  | (DragBase & { kind: "empty"; shift: boolean })
  | (DragBase & {
      kind: "move";
      orig: NoteView[];
      /** Shift-clicked already-selected note: deselect on click-release. */
      pendingDeselect: string | null;
    })
  | (DragBase & { kind: "resize"; orig: NoteView });

export default function PianoRoll(props: {
  transport: Transport;
  context: Accessor<ProjectContext | undefined>;
}) {
  const [pattern, setPattern] = createSignal<PatternView | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [snapIdx, setSnapIdx] = createSignal(2); // 1/16
  const [selected, setSelected] = createSignal<ReadonlySet<string>>(new Set());
  // Gesture previews: field overrides applied on top of the mirror while
  // a drag is in flight; committed once, on release.
  const [preview, setPreview] = createSignal<
    Record<string, { key?: number; start?: number; len?: number }>
  >({});
  const [marquee, setMarquee] = createSignal<{
    x: number;
    y: number;
    w: number;
    h: number;
  } | null>(null);

  let canvasEl: HTMLCanvasElement | undefined;
  let scrollEl: HTMLDivElement | undefined;
  let rootEl: HTMLDivElement | undefined;
  let drag: Drag | null = null;

  const openTarget = createMemo(() => openPatternTarget(props.context()));
  const patternId = () => openTarget().patternId;

  // The mirrored pattern, re-queried on mount, id changes, every
  // transport change event, and after each dispatch below.
  let seq = 0;
  const refresh = () => {
    const mine = ++seq;
    const pid = patternId();
    if (pid === undefined) {
      setPattern(null);
      setSelected(new Set<string>());
      return;
    }
    props.transport
      .query({ query: "get_pattern", args: { pattern: pid } })
      .then(
        (v) => {
          if (mine !== seq) return;
          const next = parsePattern(v);
          setPattern(next);
          // Notes removed elsewhere drop out of the UI-local selection.
          const live = new Set((next?.notes ?? []).map((n) => n.id));
          setSelected((s) => new Set([...s].filter((id) => live.has(id))));
        },
        () => {
          // Keep the last good pattern on transport failure.
        },
      );
  };

  createEffect(() => {
    patternId();
    refresh();
  });
  onCleanup(props.transport.onChange(refresh));

  const patternLen = () => pattern()?.length_ticks ?? 0;

  /** Mirror notes with any in-flight gesture preview applied. */
  const notes = createMemo<NoteView[]>(() => {
    const p = pattern();
    if (p === null) return [];
    const pv = preview();
    return p.notes.map((n) => ({ ...n, ...(pv[n.id] ?? {}) }));
  });

  const gridW = () =>
    Math.max(PX_PER_STEP, Math.ceil(patternLen() * PX_PER_TICK));

  const snapTicks = () => SNAPS[snapIdx()].ticks;

  /** Snap a tick position/delta to the grid; Alt (`bypass`) skips it. */
  const snap = (ticks: number, bypass: boolean) => {
    const s = snapTicks();
    const v = bypass || s === 0 ? Math.round(ticks) : Math.round(ticks / s) * s;
    return v;
  };

  /** Smallest note length under the current snap (1 tick when off). */
  const minLen = () => Math.max(1, snapTicks());

  const eventPos = (e: PointerEvent) => {
    const rect = canvasEl?.getBoundingClientRect();
    return {
      x: e.clientX - (rect?.left ?? 0),
      y: e.clientY - (rect?.top ?? 0),
    };
  };

  /** Topmost note under a grid point (later notes draw on top). */
  const hitNote = (x: number, y: number): NoteView | null => {
    const key = keyAtY(y);
    const tick = x / PX_PER_TICK;
    const list = notes();
    for (let i = list.length - 1; i >= 0; i--) {
      const n = list[i];
      if (n.key !== key) continue;
      if (tick >= n.start && tick < n.start + n.len) return n;
    }
    return null;
  };

  const run = (
    cmd: Command,
    after?: (r: { ok: true; value: unknown }) => void,
  ) => {
    props.transport.dispatch(cmd).then(
      (r) => {
        if (r.ok) {
          setError(null);
          refresh();
          if (after) after(r);
        } else {
          setError(r.error.message);
        }
      },
      (e) => setError(e instanceof Error ? e.message : String(e)),
    );
  };

  const addNoteAt = (x: number, y: number, bypass: boolean) => {
    const pid = patternId();
    const len = patternLen();
    if (pid === undefined || len <= 0) return;
    let noteLen = snapTicks() || STEP_TICKS;
    const key = keyAtY(y);
    let start = snap(x / PX_PER_TICK, bypass);
    start = Math.max(0, Math.min(start, len - 1));
    noteLen = Math.max(1, Math.min(noteLen, len - start));
    run(
      {
        cmd: "add_notes",
        args: {
          pattern: pid,
          notes: [{ key, start, len: noteLen, vel: 0.8 }],
        },
      },
      (r) => {
        const ids = (r.value as { note_ids?: unknown }).note_ids;
        if (Array.isArray(ids)) {
          setSelected(
            new Set(ids.filter((i): i is string => typeof i === "string")),
          );
        }
      },
    );
  };

  const commitUpdates = (
    updates: { id: string; key?: number; start?: number; len?: number }[],
  ) => {
    const pid = patternId();
    if (pid === undefined || updates.length === 0) return;
    run({ cmd: "update_notes", args: { pattern: pid, updates } });
  };

  const removeSelected = () => {
    const pid = patternId();
    const ids = [...selected()];
    if (pid === undefined || ids.length === 0) return;
    run({ cmd: "remove_notes", args: { pattern: pid, note_ids: ids } });
  };

  /** Ctrl+D: copy each selected note right after itself, select copies. */
  const duplicateSelected = () => {
    const pid = patternId();
    const len = patternLen();
    if (pid === undefined || len <= 0) return;
    const sel = selected();
    const copies = notes()
      .filter((n) => sel.has(n.id) && n.start + n.len < len)
      .map((n) => ({
        key: n.key,
        start: n.start + n.len,
        len: n.len,
        vel: n.vel,
        detune: n.detune,
      }));
    if (copies.length === 0) return;
    run({ cmd: "add_notes", args: { pattern: pid, notes: copies } }, (r) => {
      const ids = (r.value as { note_ids?: unknown }).note_ids;
      if (Array.isArray(ids)) {
        setSelected(
          new Set(ids.filter((i): i is string => typeof i === "string")),
        );
      }
    });
  };

  /** Notes whose rects intersect a marquee rect (in grid pixels). */
  const notesInRect = (r: { x: number; y: number; w: number; h: number }) => {
    const x0 = Math.min(r.x, r.x + r.w);
    const x1 = Math.max(r.x, r.x + r.w);
    const y0 = Math.min(r.y, r.y + r.h);
    const y1 = Math.max(r.y, r.y + r.h);
    return notes().filter((n) => {
      const nx0 = n.start * PX_PER_TICK;
      const nx1 = (n.start + n.len) * PX_PER_TICK;
      const ny0 = yForKey(n.key);
      const ny1 = ny0 + ROW_H;
      return nx0 < x1 && nx1 > x0 && ny0 < y1 && ny1 > y0;
    });
  };

  const onPointerDown = (e: PointerEvent) => {
    if (e.button !== 0 || pattern() === null) return;
    e.preventDefault();
    rootEl?.focus();
    // Pointer capture keeps move/up events flowing off-canvas; jsdom's
    // canvas lacks it — harmless to skip there.
    try {
      canvasEl?.setPointerCapture(e.pointerId);
    } catch {
      // no capture support in this environment
    }
    const { x, y } = eventPos(e);
    const note = hitNote(x, y);
    if (note !== null) {
      const rightEdge = (note.start + note.len) * PX_PER_TICK - x;
      if (rightEdge <= RESIZE_PX && !e.shiftKey) {
        drag = {
          kind: "resize",
          orig: { ...note },
          startX: x,
          startY: y,
          moved: false,
        };
        return;
      }
      const sel = new Set(selected());
      let pendingDeselect: string | null = null;
      if (e.shiftKey) {
        if (sel.has(note.id)) pendingDeselect = note.id;
        else {
          sel.add(note.id);
          setSelected(sel);
        }
      } else if (!sel.has(note.id)) {
        setSelected(new Set([note.id]));
      }
      const ids = e.shiftKey ? sel : selected();
      drag = {
        kind: "move",
        orig: notes()
          .filter((n) => ids.has(n.id))
          .map((n) => ({ ...n })),
        pendingDeselect,
        startX: x,
        startY: y,
        moved: false,
      };
      return;
    }
    drag = {
      kind: "empty",
      shift: e.shiftKey,
      startX: x,
      startY: y,
      moved: false,
    };
  };

  const onPointerMove = (e: PointerEvent) => {
    if (drag === null) return;
    const { x, y } = eventPos(e);
    const dx = x - drag.startX;
    const dy = y - drag.startY;
    if (!drag.moved && Math.abs(dx) < DRAG_PX && Math.abs(dy) < DRAG_PX) {
      return;
    }
    drag.moved = true;
    if (drag.kind === "empty") {
      const r = { x: drag.startX, y: drag.startY, w: dx, h: dy };
      setMarquee({
        x: Math.min(drag.startX, x),
        y: Math.min(drag.startY, y),
        w: Math.abs(dx),
        h: Math.abs(dy),
      });
      const hits = notesInRect(r).map((n) => n.id);
      setSelected(
        drag.shift ? new Set([...selected(), ...hits]) : new Set(hits),
      );
      return;
    }
    if (drag.kind === "move") {
      drag.pendingDeselect = null;
      const len = patternLen();
      const rawTicks = dx / PX_PER_TICK;
      let dTicks = snap(rawTicks, e.altKey);
      let dKey = -Math.round(dy / ROW_H);
      // Group clamp: keep every moved note inside the pattern and 0–127.
      let loT = -Infinity;
      let hiT = Infinity;
      let loK = -Infinity;
      let hiK = Infinity;
      for (const o of drag.orig) {
        loT = Math.max(loT, -o.start);
        hiT = Math.min(hiT, len - (o.start + o.len));
        loK = Math.max(loK, -o.key);
        hiK = Math.min(hiK, 127 - o.key);
      }
      dTicks = Math.max(loT, Math.min(hiT, dTicks));
      dKey = Math.max(loK, Math.min(hiK, dKey));
      setPreview(
        Object.fromEntries(
          drag.orig.map((o) => [
            o.id,
            { start: o.start + dTicks, key: o.key + dKey },
          ]),
        ),
      );
      return;
    }
    // resize: only the grabbed note's length changes.
    const o = drag.orig;
    const rawLen = o.len + dx / PX_PER_TICK;
    let newLen = snap(rawLen, e.altKey);
    newLen = Math.max(minLen(), Math.min(newLen, patternLen() - o.start));
    setPreview({ [o.id]: { len: newLen } });
  };

  const finishGesture = (e: PointerEvent, commit: boolean) => {
    if (drag === null) return;
    const d = drag;
    drag = null;
    try {
      canvasEl?.releasePointerCapture(e.pointerId);
    } catch {
      // no capture support in this environment
    }
    if (d.kind === "empty") {
      const hadMarquee = d.moved;
      const shift = d.shift;
      const pos = eventPos(e);
      setMarquee(null);
      if (!commit) return;
      if (!hadMarquee) {
        addNoteAt(pos.x, pos.y, e.altKey);
      } else if (!shift) {
        // Live marquee already replaced the selection during the drag.
      }
      return;
    }
    const pv = preview();
    setPreview({});
    if (!commit || !d.moved) {
      if (d.kind === "move" && !d.moved && d.pendingDeselect !== null) {
        const sel = new Set(selected());
        sel.delete(d.pendingDeselect);
        setSelected(sel);
      }
      return;
    }
    const updates = Object.entries(pv).flatMap(([id, f]) => {
      const orig =
        d.kind === "move"
          ? d.orig.find((o) => o.id === id)
          : d.kind === "resize" && d.orig.id === id
            ? d.orig
            : undefined;
      if (orig === undefined) return [];
      const changed: {
        id: string;
        key?: number;
        start?: number;
        len?: number;
      } = { id };
      if (f.key !== undefined && f.key !== orig.key) changed.key = f.key;
      if (f.start !== undefined && f.start !== orig.start)
        changed.start = f.start;
      if (f.len !== undefined && f.len !== orig.len) changed.len = f.len;
      return changed.key !== undefined ||
        changed.start !== undefined ||
        changed.len !== undefined
        ? [changed]
        : [];
    });
    commitUpdates(updates);
  };

  const onPointerUp = (e: PointerEvent) => finishGesture(e, true);
  const onPointerCancel = (e: PointerEvent) => finishGesture(e, false);

  const onKeyDown = (e: KeyboardEvent) => {
    if (
      (e.key === "Delete" || e.key === "Backspace") &&
      !e.ctrlKey &&
      !e.metaKey &&
      !e.altKey
    ) {
      if (selected().size === 0) return;
      e.preventDefault();
      removeSelected();
      return;
    }
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "d") {
      e.preventDefault();
      duplicateSelected();
    }
  };

  /** Whole-grid draw; jsdom has no 2d context — skipped under vitest,
   * where tests assert on the hidden note list instead of pixels. */
  const draw = () => {
    if (canvasEl === undefined || import.meta.env.MODE === "test") return;
    const g = canvasEl.getContext("2d");
    if (g === null) return;
    const w = gridW();
    const len = patternLen();
    const sel = selected();

    g.fillStyle = C_WHITE_ROW;
    g.fillRect(0, 0, w, GRID_H);
    for (let key = 0; key < KEY_COUNT; key++) {
      if (!BLACK_KEYS.has(key % 12)) continue;
      g.fillStyle = C_BLACK_ROW;
      g.fillRect(0, yForKey(key), w, ROW_H);
    }
    // C row separators (top edge of each C row) + grid lines.
    g.fillStyle = C_C_LINE;
    for (let key = 0; key < KEY_COUNT; key += 12) {
      g.fillRect(0, yForKey(key), w, 1);
    }
    for (let t = 0; t <= len; t += STEP_TICKS) {
      const x = t * PX_PER_TICK;
      g.fillStyle =
        t % BAR_TICKS === 0
          ? C_BAR_LINE
          : t % 960 === 0
            ? C_BEAT_LINE
            : C_STEP_LINE;
      g.fillRect(x, 0, 1, GRID_H);
    }
    for (const n of notes()) {
      const x = n.start * PX_PER_TICK;
      const y = yForKey(n.key);
      const nw = Math.max(2, n.len * PX_PER_TICK);
      g.fillStyle = sel.has(n.id) ? C_NOTE_SEL : C_NOTE;
      g.fillRect(x, y + 1, nw, ROW_H - 2);
    }
    const m = marquee();
    if (m !== null) {
      g.fillStyle = C_MARQUEE;
      g.fillRect(m.x, m.y, m.w, m.h);
      g.strokeStyle = C_MARQUEE_EDGE;
      g.strokeRect(m.x + 0.5, m.y + 0.5, m.w - 1, m.h - 1);
    }
  };

  createEffect(() => {
    notes();
    marquee();
    selected();
    draw();
  });

  // Start the key axis scrolled to around C4 (middle of the C3–C5 band).
  onMount(() => {
    if (scrollEl !== undefined) {
      scrollEl.scrollTop = Math.max(0, yForKey(60) - scrollEl.clientHeight / 2);
    }
  });

  const view = createMemo<"loading" | "empty" | "grid">(() => {
    if (props.context() === undefined) return "loading";
    if (patternId() === undefined) return "empty";
    return pattern() === null ? "loading" : "grid";
  });

  return (
    <div
      ref={rootEl}
      class="piano-roll"
      data-testid="piano-roll"
      tabIndex={-1}
      onKeyDown={onKeyDown}
    >
      <Show
        when={view() === "grid"}
        fallback={
          view() === "empty" ? (
            <p class="piano-empty" data-testid="piano-empty">
              No pattern in this project yet — create one in the Steps view
              (F6).
            </p>
          ) : (
            <p class="piano-empty">Loading…</p>
          )
        }
      >
        <div class="piano-toolbar">
          <span class="piano-title" data-testid="piano-pattern-name">
            {pattern()?.name}
          </span>
          <label class="piano-field">
            Snap
            <select
              data-testid="piano-snap"
              value={String(snapIdx())}
              title="Grid snap for drawing, moving and resizing notes; hold Alt while dragging to bypass it."
              onChange={(e) => setSnapIdx(Number(e.currentTarget.value))}
            >
              <For each={SNAPS}>
                {(s, i) => <option value={String(i())}>{s.label}</option>}
              </For>
            </select>
          </label>
          <span class="piano-value" data-testid="piano-count">
            {notes().length} note{notes().length === 1 ? "" : "s"}
          </span>
        </div>
        <div
          ref={scrollEl}
          class="piano-scroll"
          data-testid="piano-scroll"
          title="Click empty space to draw a note; drag a note to move it, drag its right edge to resize, drag empty space to marquee-select. Delete removes, Ctrl+D duplicates."
        >
          <canvas
            ref={canvasEl}
            data-testid="piano-canvas"
            width={gridW()}
            height={GRID_H}
            onPointerDown={onPointerDown}
            onPointerMove={onPointerMove}
            onPointerUp={onPointerUp}
            onPointerCancel={onPointerCancel}
          />
        </div>
        <ul data-testid="piano-notes" hidden>
          <For each={notes()}>
            {(n) => (
              <li
                data-id={n.id}
                data-key={n.key}
                data-start={n.start}
                data-len={n.len}
              />
            )}
          </For>
        </ul>
      </Show>
      <Show when={error() !== null}>
        <p class="field-error" data-testid="piano-error" role="alert">
          {error()}
        </p>
      </Show>
    </div>
  );
}
