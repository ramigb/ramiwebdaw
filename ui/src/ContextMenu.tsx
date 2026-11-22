/**
 * A right-click menu anchored at the pointer. Rendered through a Portal
 * with `position: fixed`, so no panel's `overflow: hidden` clips it and
 * it paints above every region. Esc, an outside press, scroll, resize
 * or picking an item closes it. Items that don't apply stay visible but
 * disabled, with the reason written under them.
 */
import { For, onCleanup, onMount, Show, type Accessor } from "solid-js";
import { Portal } from "solid-js/web";

export interface MenuItem {
  label: string;
  run: () => void;
  /** Why the item can't be used right now; omit when it can. */
  disabled?: string;
}

export interface MenuState {
  x: number;
  y: number;
  title: string;
  items: MenuItem[];
}

export default function ContextMenu(props: {
  menu: Accessor<MenuState | null>;
  onClose: () => void;
}) {
  return (
    <Show when={props.menu()}>
      {(m) => <MenuBody menu={m()} onClose={props.onClose} />}
    </Show>
  );
}

function MenuBody(props: { menu: MenuState; onClose: () => void }) {
  let el: HTMLDivElement | undefined;
  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Escape") {
      e.stopPropagation();
      props.onClose();
    }
  };
  const onDown = (e: MouseEvent) => {
    if (el && !el.contains(e.target as Node)) props.onClose();
  };
  const close = () => props.onClose();
  onMount(() => {
    // Keep it on screen: flip left/up when it would overflow.
    if (el) {
      const r = el.getBoundingClientRect();
      if (r.right > window.innerWidth) {
        el.style.left = `${Math.max(0, props.menu.x - r.width)}px`;
      }
      if (r.bottom > window.innerHeight) {
        el.style.top = `${Math.max(0, props.menu.y - r.height)}px`;
      }
      el.querySelector<HTMLButtonElement>("button:not(:disabled)")?.focus();
    }
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("mousedown", onDown, true);
    window.addEventListener("resize", close);
    window.addEventListener("scroll", close, true);
  });
  onCleanup(() => {
    window.removeEventListener("keydown", onKey, true);
    window.removeEventListener("mousedown", onDown, true);
    window.removeEventListener("resize", close);
    window.removeEventListener("scroll", close, true);
  });
  return (
    <Portal>
      <div
        ref={el}
        class="context-menu"
        data-testid="context-menu"
        role="menu"
        aria-label={props.menu.title}
        style={{ left: `${props.menu.x}px`, top: `${props.menu.y}px` }}
        onContextMenu={(e) => e.preventDefault()}
      >
        <div class="context-menu-title">{props.menu.title}</div>
        <For each={props.menu.items}>
          {(item) => (
            <button
              type="button"
              role="menuitem"
              class="context-menu-item"
              disabled={item.disabled !== undefined}
              title={item.disabled ?? item.label}
              onClick={() => {
                props.onClose();
                item.run();
              }}
            >
              {item.label}
              <Show when={item.disabled}>
                <span class="context-menu-why">{item.disabled}</span>
              </Show>
            </button>
          )}
        </For>
      </div>
    </Portal>
  );
}
