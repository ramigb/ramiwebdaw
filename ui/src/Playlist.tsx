/**
 * Playlist view — the arrangement home (F5). A bar ruler on top, one
 * lane per track in track order, and pattern clips as boxes placed at
 * `start`/`len` ticks. A clip longer than its pattern shows a
 * loop-repeat mark at every pattern boundary; clips sharing a slot show
 * the slot's active pattern name.
 *
 * Everything reads the get_context mirror; nothing is mutated locally.
 * Dragging on the ruler previews the loop region and commits ONE
 * `set_loop` on release; double-clicking an empty lane spot places a
 * pattern clip through `add_pattern_clip` (creating a pattern first
 * when the track has none); double-clicking a clip opens its pattern in
 * Steps via `show`. Snap (bar/beat/step/off) is a view-local setting
 * applied to every gesture.
 */
import { createMemo, createSignal, For, Show, type Accessor } from "solid-js";
import type { Command, Transport } from "./transport";
import type { ProjectContext } from "./store";
import { TICKS_PER_BAR, TICKS_PER_BEAT, TICKS_PER_STEP } from "./position";

/** Timeline scale: one bar renders PX_PER_BAR wide (40 px per beat). */
const PX_PER_BAR = 96;
const TICKS_PER_PX = TICKS_PER_BAR / PX_PER_BAR;
/** Lane header width — the ruler and clip areas start past it. */
const LANE_HEAD_PX = 192;
/** Bars always visible ahead of the content. */
const TRAILING_BARS = 4;
const MIN_BARS = 8;
const TRACK_COLOR_COUNT = 12;
/** `TrackRole::ALL` in the core — the role select's options, in order. */
const TRACK_ROLES = [
  "drums",
  "bass",
  "chords",
  "lead",
  "fx",
  "vocal",
  "other",
];
/** Palette indexes 0–11 for the inline color row. */
const PALETTE = Array.from({ length: TRACK_COLOR_COUNT }, (_, i) => i);

type SnapMode = "bar" | "beat" | "step" | "off";
const SNAP_TICKS: Record<Exclude<SnapMode, "off">, number> = {
  bar: TICKS_PER_BAR,
  beat: TICKS_PER_BEAT,
  step: TICKS_PER_STEP,
};

/** A `pattern_clip` inside `tracks[].clips` (untrusted reply shape). */
interface ClipView {
  id: string;
  slot: string;
  start: number;
  len: number;
  muted: boolean;
}

interface TrackView {
  id: string;
  name: string;
  color: number;
  role: string;
  instrument: boolean;
  mute: boolean;
  solo: boolean;
  clips: ClipView[];
}

/** `tracks[].clips` → validated clip views; malformed entries drop out. */
function parseClips(track: unknown): ClipView[] {
  const clips = (track as { clips?: unknown })?.clips;
  if (!Array.isArray(clips)) return [];
  return clips.flatMap((c) => {
    const o = c as Record<string, unknown> | null;
    if (
      o === null ||
      typeof o !== "object" ||
      o.type !== "pattern_clip" ||
      typeof o.id !== "string" ||
      typeof o.slot !== "string" ||
      typeof o.start !== "number" ||
      !Number.isInteger(o.start) ||
      o.start < 0 ||
      typeof o.len !== "number" ||
      !Number.isInteger(o.len) ||
      o.len < 1
    ) {
      return [];
    }
    return [
      {
        id: o.id,
        slot: o.slot,
        start: o.start,
        len: o.len,
        muted: o.muted === true,
      },
    ];
  });
}

export default function Playlist(props: {
  transport: Transport;
  context: Accessor<ProjectContext | undefined>;
}) {
  const [snap, setSnap] = createSignal<SnapMode>("bar");
  const [error, setError] = createSignal<string | null>(null);
  // Local gesture preview while the ruler is being dragged; committed
  // once, on release, via set_loop. Never written into the mirror.
  const [drag, setDrag] = createSignal<{ a: number; b: number } | null>(null);
  // Track-id of the header being renamed inline (double-click on the
  // name), the header whose color palette row is open, and the header
  // whose remove button is armed for its second click.
  const [renaming, setRenaming] = createSignal<string | null>(null);
  const [paletteFor, setPaletteFor] = createSignal<string | null>(null);
  const [confirmRemove, setConfirmRemove] = createSignal<string | null>(null);

  const tracks = createMemo<TrackView[]>(() => {
    const list = props.context()?.project.tracks;
    if (!Array.isArray(list)) return [];
    return list.flatMap((t) => {
      if (typeof t !== "object" || t === null || typeof t.id !== "string") {
        return [];
      }
      const raw = t as {
        name?: unknown;
        color?: unknown;
        role?: unknown;
        mute?: unknown;
        solo?: unknown;
      };
      const color =
        typeof raw.color === "number" && Number.isInteger(raw.color)
          ? ((raw.color % TRACK_COLOR_COUNT) + TRACK_COLOR_COUNT) %
            TRACK_COLOR_COUNT
          : 0;
      const role =
        typeof raw.role === "string" && TRACK_ROLES.includes(raw.role)
          ? raw.role
          : "other";
      return [
        {
          id: t.id,
          name: typeof raw.name === "string" ? raw.name : t.id,
          color,
          role,
          instrument: t.kind?.type === "instrument",
          mute: raw.mute === true,
          solo: raw.solo === true,
          clips: parseClips(t),
        },
      ];
    });
  });

  const slots = () => props.context()?.project.slots ?? {};
  const patterns = () => props.context()?.project.patterns ?? {};
  const loopRegion = () => props.context()?.project.loop_region ?? null;
  /** Whether any track is soloed — non-solo lanes then render dimmed. */
  const anySolo = createMemo(() => tracks().some((t) => t.solo));

  /** The slot's active pattern id (what a linked clip plays). */
  const slotPattern = (slotId: string): string | undefined => {
    const s = slots()[slotId];
    if (s == null || !Array.isArray(s.variants)) return undefined;
    const active = typeof s.active === "number" ? s.active : 0;
    const pid = s.variants[active];
    return typeof pid === "string" ? pid : undefined;
  };

  const clipName = (clip: ClipView): string => {
    const pid = slotPattern(clip.slot);
    const name = pid !== undefined ? patterns()[pid]?.name : undefined;
    return typeof name === "string" ? name : "clip";
  };

  /** Tick offsets inside the clip where the pattern restarts — the
   * loop marks drawn when a clip outlives one pattern pass. */
  const loopMarks = (clip: ClipView): number[] => {
    const pid = slotPattern(clip.slot);
    const plen = pid !== undefined ? patterns()[pid]?.length_ticks : undefined;
    if (typeof plen !== "number" || plen <= 0 || clip.len <= plen) {
      return [];
    }
    const marks: number[] = [];
    for (let t = plen; t < clip.len; t += plen) marks.push(t);
    return marks;
  };

  /** The timeline covers the content plus a few trailing bars. */
  const totalTicks = createMemo(() => {
    let end = MIN_BARS * TICKS_PER_BAR;
    for (const t of tracks()) {
      for (const c of t.clips) end = Math.max(end, c.start + c.len);
    }
    const loop = loopRegion();
    if (loop !== null) end = Math.max(end, loop.end);
    return end + TRAILING_BARS * TICKS_PER_BAR;
  });

  const barIndexes = createMemo(() => {
    const n = Math.ceil(totalTicks() / TICKS_PER_BAR);
    return Array.from({ length: n }, (_, i) => i);
  });

  /** Snap a tick to the grid (edges round to the nearest line). */
  const snapTick = (ticks: number): number => {
    const t = Math.max(0, ticks);
    if (snap() === "off") return Math.round(t);
    const g = SNAP_TICKS[snap() as Exclude<SnapMode, "off">];
    return Math.round(t / g) * g;
  };

  /** Snap a placement start down to the grid line under the pointer. */
  const snapStart = (ticks: number): number => {
    const t = Math.max(0, ticks);
    if (snap() === "off") return Math.round(t);
    const g = SNAP_TICKS[snap() as Exclude<SnapMode, "off">];
    return Math.floor(t / g) * g;
  };

  const tickAt = (el: HTMLElement, clientX: number): number =>
    Math.max(0, (clientX - el.getBoundingClientRect().left) * TICKS_PER_PX);

  const run = (cmd: Command) => {
    props.transport.dispatch(cmd).then(
      (r) => {
        setError(r.ok ? null : r.error.message);
      },
      (e) => {
        setError(e instanceof Error ? e.message : String(e));
      },
    );
  };

  // Inline rename: Enter/blur commits ONE rename_track (skipped when
  // the trimmed name is empty or unchanged — the core would no-op or
  // reject it anyway); Esc cancels with no dispatch. The `renaming`
  // guard keeps a commit from firing twice when Enter's unmount is
  // followed by a blur event.
  const commitRename = (track: TrackView, el: HTMLInputElement) => {
    if (renaming() !== track.id) return;
    setRenaming(null);
    const name = el.value.trim();
    if (name !== "" && name !== track.name) {
      run({ cmd: "rename_track", args: { track: track.id, name } });
    }
  };

  const cancelRename = (trackId: string) => {
    if (renaming() === trackId) setRenaming(null);
  };

  /** Two-click remove: the first click arms the button's confirm
   * state, the second dispatches ONE remove_track — no modal. */
  const onRemoveClick = (track: TrackView) => {
    if (confirmRemove() === track.id) {
      setConfirmRemove(null);
      run({ cmd: "remove_track", args: { track: track.id } });
    } else {
      setConfirmRemove(track.id);
    }
  };

  // Ruler drag → one set_loop on release. The preview lives in `drag`
  // (local signal) and shows through the same loop element.
  const onRulerDown = (e: MouseEvent) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const el = e.currentTarget as HTMLElement;
    const a = tickAt(el, e.clientX);
    setDrag({ a, b: a });
    const move = (ev: MouseEvent) => {
      setDrag({ a, b: tickAt(el, ev.clientX) });
    };
    const up = (ev: MouseEvent) => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
      const b = tickAt(el, ev.clientX);
      setDrag(null);
      const start = snapTick(Math.min(a, b));
      const end = snapTick(Math.max(a, b));
      if (end > start) {
        run({ cmd: "set_loop", args: { start, end } });
      }
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  };

  /** The region the loop element shows: the snapped drag preview while
   * dragging, else the mirror's loop_region. */
  const loopShown = (): { start: number; end: number } | null => {
    const d = drag();
    if (d !== null) {
      const start = snapTick(Math.min(d.a, d.b));
      const end = snapTick(Math.max(d.a, d.b));
      return end > start ? { start, end } : null;
    }
    const loop = loopRegion();
    return loop !== null &&
      typeof loop.start === "number" &&
      typeof loop.end === "number" &&
      loop.end > loop.start
      ? loop
      : null;
  };

  /** The track's most recently created pattern: its slots' variants in
   * project.patterns insertion order, last wins. */
  const latestPattern = (trackId: string): string | undefined => {
    const owned = new Set(
      Object.values(slots())
        .filter((s) => s != null && s.track === trackId)
        .flatMap((s) => (Array.isArray(s.variants) ? s.variants : [])),
    );
    const ids = Object.keys(patterns()).filter((p) => owned.has(p));
    return ids[ids.length - 1];
  };

  // Double-click empty space on an instrument lane → place a pattern
  // clip at the snapped tick, creating a pattern first when the track
  // has none. Clip elements stopPropagation so this only fires on gaps.
  const onLaneDblClick = async (e: MouseEvent, track: TrackView) => {
    if (!track.instrument) return;
    const start = snapStart(tickAt(e.currentTarget as HTMLElement, e.clientX));
    let pattern = latestPattern(track.id);
    if (pattern === undefined) {
      const r = await props.transport.dispatch({
        cmd: "create_pattern",
        args: { track: track.id },
      });
      if (!r.ok) {
        setError(r.error.message);
        return;
      }
      const v = r.value as { pattern_id?: unknown };
      if (typeof v.pattern_id !== "string") {
        setError("create_pattern returned no pattern id");
        return;
      }
      pattern = v.pattern_id;
    }
    run({
      cmd: "add_pattern_clip",
      args: { track: track.id, pattern, start },
    });
  };

  // Double-click a clip → open its slot's active pattern in Steps.
  const onClipDblClick = (e: MouseEvent, clip: ClipView) => {
    e.stopPropagation();
    const pattern = slotPattern(clip.slot);
    run({ cmd: "show", args: { view: "steps", target: pattern ?? null } });
  };

  const px = (ticks: number) => `${ticks / TICKS_PER_PX}px`;

  return (
    <div class="playlist" data-testid="playlist" tabIndex={-1}>
      <div class="pl-toolbar">
        <label class="pl-field">
          Snap
          <select
            data-testid="playlist-snap"
            value={snap()}
            title="Snap grid for ruler drags and clip placement: bar, beat, step, or off."
            onChange={(e) => setSnap(e.currentTarget.value as SnapMode)}
          >
            <option value="bar">Bar</option>
            <option value="beat">Beat</option>
            <option value="step">Step</option>
            <option value="off">Off</option>
          </select>
        </label>
        <Show when={error() !== null}>
          <p class="field-error" data-testid="playlist-error" role="alert">
            {error()}
          </p>
        </Show>
      </div>
      <div class="pl-scroll">
        <div
          class="pl-timeline"
          style={{ width: `${LANE_HEAD_PX + totalTicks() / TICKS_PER_PX}px` }}
        >
          <div
            class="pl-ruler"
            data-testid="playlist-ruler"
            title="Bar ruler — drag to set the transport loop region."
            onMouseDown={onRulerDown}
          >
            <For each={barIndexes()}>
              {(bar) => (
                <span
                  class="pl-ruler-bar"
                  classList={{ "bar-1": bar % 4 === 0 }}
                  style={{ left: px(bar * TICKS_PER_BAR) }}
                >
                  {bar + 1}
                </span>
              )}
            </For>
            <Show when={loopShown() !== null}>
              <div
                class="pl-loop"
                data-testid="playlist-loop"
                data-preview={drag() !== null ? "" : undefined}
                style={{
                  left: px(loopShown()!.start),
                  width: px(loopShown()!.end - loopShown()!.start),
                }}
                title="Transport loop region."
              />
            </Show>
          </div>
          <For each={tracks()}>
            {(track, index) => (
              <div
                class="pl-lane"
                classList={{
                  dimmed: track.mute || (anySolo() && !track.solo),
                }}
                data-testid={`playlist-lane-${track.id}`}
              >
                <div
                  class="pl-lane-head"
                  data-testid={`track-header-${track.id}`}
                >
                  <div class="pl-head-row">
                    <button
                      type="button"
                      class="pl-swatch"
                      data-testid={`track-color-${track.id}`}
                      data-color={track.color}
                      style={{
                        background: `var(--track-${track.color + 1})`,
                      }}
                      aria-expanded={paletteFor() === track.id}
                      title="Track color — click to open the palette row, then pick a color."
                      onClick={() =>
                        setPaletteFor(
                          paletteFor() === track.id ? null : track.id,
                        )
                      }
                    />
                    <Show
                      when={renaming() === track.id}
                      fallback={
                        <span
                          class="pl-lane-name"
                          data-testid={`track-name-${track.id}`}
                          title={`Track ${track.name} — double-click to rename.`}
                          onDblClick={() => setRenaming(track.id)}
                        >
                          {track.name}
                        </span>
                      }
                    >
                      <input
                        type="text"
                        class="pl-name-input"
                        data-testid={`track-name-${track.id}`}
                        value={track.name}
                        title="Type the new track name — Enter commits it, Esc cancels."
                        ref={(el) => {
                          el.focus();
                          el.select();
                        }}
                        onKeyDown={(e) => {
                          if (e.key === "Enter") {
                            commitRename(track, e.currentTarget);
                          } else if (e.key === "Escape") {
                            cancelRename(track.id);
                          }
                        }}
                        onBlur={(e) => commitRename(track, e.currentTarget)}
                      />
                    </Show>
                    <button
                      type="button"
                      class="pl-flag"
                      data-testid={`track-mute-${track.id}`}
                      aria-pressed={track.mute}
                      title="Mute this track — it stays silent until unmuted."
                      onClick={() =>
                        run({
                          cmd: "set_track_mute",
                          args: { track: track.id, mute: !track.mute },
                        })
                      }
                    >
                      M
                    </button>
                    <button
                      type="button"
                      class="pl-flag"
                      data-testid={`track-solo-${track.id}`}
                      aria-pressed={track.solo}
                      title="Solo this track — while any track is soloed, only soloed tracks are heard."
                      onClick={() =>
                        run({
                          cmd: "set_track_solo",
                          args: { track: track.id, solo: !track.solo },
                        })
                      }
                    >
                      S
                    </button>
                  </div>
                  <div class="pl-head-row">
                    <select
                      class="pl-role"
                      data-testid={`track-role-${track.id}`}
                      value={track.role}
                      title="Track role — arrange helpers and taste use it (drums, bass, chords, lead, fx, vocal, other)."
                      onChange={(e) =>
                        run({
                          cmd: "set_track_role",
                          args: {
                            track: track.id,
                            role: e.currentTarget.value,
                          },
                        })
                      }
                    >
                      <For each={TRACK_ROLES}>
                        {(r) => <option value={r}>{r}</option>}
                      </For>
                    </select>
                    <button
                      type="button"
                      class="pl-head-btn"
                      data-testid={`track-up-${track.id}`}
                      disabled={index() === 0}
                      title="Move this track up one lane."
                      onClick={() =>
                        run({
                          cmd: "move_track",
                          args: { track: track.id, index: index() - 1 },
                        })
                      }
                    >
                      ↑
                    </button>
                    <button
                      type="button"
                      class="pl-head-btn"
                      data-testid={`track-down-${track.id}`}
                      disabled={index() === tracks().length - 1}
                      title="Move this track down one lane."
                      onClick={() =>
                        run({
                          cmd: "move_track",
                          args: { track: track.id, index: index() + 1 },
                        })
                      }
                    >
                      ↓
                    </button>
                    <button
                      type="button"
                      class="pl-remove"
                      classList={{ confirm: confirmRemove() === track.id }}
                      data-testid={`track-remove-${track.id}`}
                      title={
                        confirmRemove() === track.id
                          ? "Click again to remove this track and its clips (one undo step)."
                          : "Remove this track — asks for a second click before removing."
                      }
                      onClick={() => onRemoveClick(track)}
                    >
                      {confirmRemove() === track.id ? "Sure?" : "Remove"}
                    </button>
                  </div>
                  <Show when={paletteFor() === track.id}>
                    <div
                      class="pl-palette"
                      data-testid={`track-palette-${track.id}`}
                    >
                      <For each={PALETTE}>
                        {(c) => (
                          <button
                            type="button"
                            class="pl-swatch"
                            data-testid={`track-palette-${track.id}-${c}`}
                            style={{ background: `var(--track-${c + 1})` }}
                            aria-pressed={track.color === c}
                            title={`Set the track's color to palette color ${c + 1}.`}
                            onClick={() => {
                              setPaletteFor(null);
                              run({
                                cmd: "set_track_color",
                                args: { track: track.id, color: c },
                              });
                            }}
                          />
                        )}
                      </For>
                    </div>
                  </Show>
                </div>
                <div
                  class="pl-lane-clips"
                  title={
                    track.instrument
                      ? "Double-click to place the track's latest pattern as a clip."
                      : undefined
                  }
                  onDblClick={(e) => onLaneDblClick(e, track)}
                >
                  <For each={track.clips}>
                    {(clip) => (
                      <div
                        class="pl-clip"
                        classList={{ muted: clip.muted }}
                        data-testid={`playlist-clip-${clip.id}`}
                        data-start={clip.start}
                        data-len={clip.len}
                        data-slot={clip.slot}
                        style={{
                          left: px(clip.start),
                          width: px(clip.len),
                        }}
                        title={`${clipName(clip)} — double-click to edit in Steps.`}
                        onDblClick={(e) => onClipDblClick(e, clip)}
                      >
                        <span class="pl-clip-name">{clipName(clip)}</span>
                        <For each={loopMarks(clip)}>
                          {(mark) => (
                            <span
                              class="pl-loop-mark"
                              style={{ left: px(mark) }}
                            />
                          )}
                        </For>
                      </div>
                    )}
                  </For>
                </div>
              </div>
            )}
          </For>
          <Show when={tracks().length === 0}>
            <p class="pl-empty" data-testid="playlist-empty">
              No tracks in this project yet.
            </p>
          </Show>
        </div>
      </div>
    </div>
  );
}
