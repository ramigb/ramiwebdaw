/**
 * Makes the webview behave like a desktop app instead of a browser:
 * no browser right-click menu (components open their own item menus),
 * no reload/print/find/zoom/history keys, no middle-click autoscroll,
 * no mouse back/forward, no form autofill popups. Only preventDefault:
 * the app's own handlers still see every event.
 */

/** Ctrl/Cmd + key combos that only do browser things. */
const BROWSER_COMBOS = new Set([
  "r", "p", "f", "g", "u", "j", "h", "n", "t", "o", "l", "e", "d",
  "=", "+", "-", "_", "0",
]);
/** Function keys a webview turns into reload, find, caret browsing, help. */
const BROWSER_FKEYS = new Set(["F1", "F3", "F5", "F7"]);

export function browserKey(e: {
  key: string;
  ctrlKey: boolean;
  metaKey: boolean;
  altKey: boolean;
}): boolean {
  if (BROWSER_FKEYS.has(e.key)) return true;
  if (e.key === "BrowserBack" || e.key === "BrowserForward") return true;
  if (e.altKey && (e.key === "ArrowLeft" || e.key === "ArrowRight")) return true;
  return (e.ctrlKey || e.metaKey) && BROWSER_COMBOS.has(e.key.toLowerCase());
}

export function installNativeFeel(): void {
  window.addEventListener("contextmenu", (e) => e.preventDefault());
  window.addEventListener(
    "keydown",
    (e) => {
      if (browserKey(e)) e.preventDefault();
    },
    true,
  );
  // Middle button: autoscroll. Buttons 3/4: history back/forward.
  window.addEventListener("mousedown", (e) => {
    if (e.button === 1 || e.button === 3 || e.button === 4) e.preventDefault();
  });
  window.addEventListener("mouseup", (e) => {
    if (e.button === 3 || e.button === 4) e.preventDefault();
  });
  // A dropped file outside a drop zone would navigate the webview to it.
  window.addEventListener("dragover", (e) => {
    if (e.defaultPrevented) return; // a drop zone took it
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = "none";
  });
  window.addEventListener("drop", (e) => e.preventDefault());
  // No autofill / suggestion popups under text fields.
  window.addEventListener(
    "focusin",
    (e) => {
      const t = e.target;
      if (t instanceof HTMLInputElement && !t.hasAttribute("autocomplete")) {
        t.setAttribute("autocomplete", "off");
      }
    },
    true,
  );
}
