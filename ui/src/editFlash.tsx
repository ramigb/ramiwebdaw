/**
 * Remote-edit flashes (M15): when `list_peers`' `recent_edits` reports a
 * peer — or their agent — touched an entity, every view rings the
 * element that renders it in the peer's color for ~1.5 s and pins a
 * "Sam" / "Sam's agent" tag on the first flashed element per peer.
 * The store side (parsing, seq baseline, expiry) lives in peers.ts;
 * this file is the view half: which element carries the tag, the ring
 * overlay itself and the one polite status line per burst.
 *
 * The ring is an absolutely-positioned overlay inset inside the
 * element — the same inset-shadow mechanism as the peer selection
 * rings, so it never shifts layout — and it catches no pointer events.
 */
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  Show,
  type Accessor,
  type JSX,
} from "solid-js";
import { flashes, type EditFlash } from "./peers";

/** A rendered element a flash can land on: `el` is a stable element
 * key (what `flashTagAt` returns the tag on), `ids` the entity ids the
 * element renders — the first live flash among them wins the ring. */
export interface FlashHost {
  el: string;
  ids: (string | undefined)[];
}

/** The flash a host element shows: the first live flash among its
 * candidate entity ids. Reactive — reads the `flashes` signal. */
export const hostFlash = (
  ids: (string | undefined)[],
): EditFlash | undefined => {
  const m = flashes();
  for (const id of ids) {
    if (id === undefined) continue;
    const f = m.get(id);
    if (f !== undefined) return f;
  }
  return undefined;
};

/** Which element carries each peer's name tag: `hosts()` yields the
 * view's flash hosts in render order and the first flashed one per
 * peer key wins — so a 64-note burst still shows ONE tag. Returns a
 * map element key → {flash, id} (`id` is the entity id that matched,
 * for the status line's name lookup). */
export const flashTagAt = (hosts: () => Iterable<FlashHost>) =>
  createMemo(() => {
    const seen = new Set<string>();
    const m = new Map<string, { flash: EditFlash; id: string }>();
    for (const h of hosts()) {
      let hit: { flash: EditFlash; id: string } | undefined;
      for (const id of h.ids) {
        if (id === undefined) continue;
        const f = flashes().get(id);
        if (f !== undefined) {
          hit = { flash: f, id };
          break;
        }
      }
      if (hit !== undefined && !seen.has(hit.flash.key)) {
        seen.add(hit.flash.key);
        m.set(h.el, hit);
      }
    }
    return m;
  });

/** One visually-hidden `role="status"` line per burst per peer —
 * "Sam edited Drums" (`name(id)` resolves the entity's mirror name;
 * `undefined` → "… made an edit"). A line keeps its identity while its
 * burst is on screen so a screen reader announces it once; a newer
 * `seq` for the same peer replaces it, which re-announces. */
export const flashStatus = (
  hosts: () => Iterable<FlashHost>,
  name: (id: string, h: FlashHost) => string | undefined,
): Accessor<{ key: string; text: string }[]> => {
  const [lines, setLines] = createSignal<{ key: string; text: string }[]>([]);
  const announced = new Map<string, number>();
  createEffect(() => {
    const fmap = flashes();
    const byKey = new Map<string, { f: EditFlash; h: FlashHost; id: string }>();
    for (const h of hosts()) {
      for (const id of h.ids) {
        if (id === undefined) continue;
        const f = fmap.get(id);
        if (f !== undefined) {
          if (!byKey.has(f.key)) byKey.set(f.key, { f, h, id });
          break;
        }
      }
    }
    setLines((prev) => {
      const next: { key: string; text: string }[] = [];
      for (const [key, { f, h, id }] of byKey) {
        const old = prev.find((l) => l.key === key);
        if (old !== undefined && f.seq <= (announced.get(key) ?? -1)) {
          next.push(old);
          continue;
        }
        announced.set(key, f.seq);
        const n = name(id, h);
        next.push({
          key,
          text:
            n !== undefined && n !== ""
              ? `${f.label} edited ${n}`
              : `${f.label} made an edit`,
        });
      }
      return next;
    });
  });
  return lines;
};

/** The ring + low-alpha fill overlay. Render inside the flashed
 * element (which must be positioned — views set `position: relative`
 * when a flash or tag is present); for canvas views like the piano
 * roll pass the element's rect via `style`. `bare` draws nothing —
 * the host element carries the ring itself (Steps' grid draws an
 * `outline` outside its scrollport: an inner fill would tint every
 * label and cell) — the overlay still carries the testid and tag.
 * `tag` pins the peer's name inside the element's top edge — never
 * outside the box, so a panel edge can't clip it — and `tagStyle`
 * moves it off text (clip names sit on top, so their tag goes to the
 * bottom edge). The whole overlay is aria-hidden and
 * pointer-transparent. `data-seq` re-keys the DOM on a re-edit so the
 * fade replays. */
export const FlashRing = (props: {
  flash: EditFlash;
  testid: string;
  tag?: boolean;
  tagTestid?: string;
  tagStyle?: JSX.CSSProperties;
  bare?: boolean;
  style?: JSX.CSSProperties;
}) => (
  <div
    class="edit-flash"
    data-testid={props.testid}
    data-peer={props.flash.key}
    data-seq={props.flash.seq}
    aria-hidden="true"
    style={{
      position: "absolute",
      inset: "0",
      "pointer-events": "none",
      "border-radius": "inherit",
      "box-shadow":
        props.bare === true
          ? undefined
          : `inset 0 0 0 2px ${props.flash.color}, inset 0 0 0 2000px color-mix(in srgb, ${props.flash.color} var(--flash-fill), transparent)`,
      "z-index": "5",
      ...props.style,
    }}
  >
    <Show when={props.tag === true}>
      <span
        class="edit-flash-tag"
        data-testid={props.tagTestid}
        data-peer={props.flash.key}
        aria-hidden="true"
        style={{
          position: "absolute",
          top: "0",
          left: "0",
          "max-width": "100%",
          padding: "0 3px",
          overflow: "hidden",
          "text-overflow": "ellipsis",
          background: props.flash.color,
          color: "var(--text-primary)",
          "font-size": "var(--text-xs)",
          "line-height": "14px",
          "border-radius": "var(--radius-1)",
          "white-space": "nowrap",
          ...props.tagStyle,
        }}
      >
        {props.flash.label}
      </span>
    </Show>
  </div>
);

/** The visually-hidden live lines — render once per view. */
export const FlashStatus = (props: {
  lines: { key: string; text: string }[];
}) => (
  <For each={props.lines}>
    {(l) => (
      <div
        role="status"
        class="visually-hidden"
        data-testid="edit-flash-status"
        data-peer={l.key}
      >
        {l.text}
      </div>
    )}
  </For>
);
