/**
 * The transport-bar project menu — the "Project" button at the left of
 * the bar that opens a Portal + position: fixed menu under it
 * (role="menu", never clipped by a docked panel; Esc, an outside press,
 * scroll or resize closes it). Four commands a first-time user needs,
 * all wire commands — the UI never touches project state itself:
 *
 *   Save        save_project — reuses the saved dir when get_context
 *               reports `project_path`, otherwise falls through to the
 *               Save as… flow. Ctrl+S anywhere in the app lands here
 *               too (App's key handler calls the api `register` hands
 *               back).
 *   Save as…    pickPaths("folder") in Tauri; with no native dialog
 *               the docked inline "Project folder" field inside the
 *               popover takes the path (the ExportPanel discipline).
 *   Open…       the same picker/field → open_project {path}. Over an
 *               unsaved project with changes it asks first.
 *   New project new_project — after an inline "Unsaved changes are
 *               lost" confirm when the project is unsaved and the undo
 *               stack says something changed. Never a confirm()
 *               dialog, never a floating window.
 *
 * Under the items one muted line reads "Saved in <path>" (ellipsis,
 * the full path on the title) or "Not saved yet". Successes close the
 * menu and announce a short status in the aria-live span next to the
 * button ("Saved", "Opened <name>"), cleared after ~3 s. Failures
 * render one plain uiError sentence — an open transaction maps to
 * "Finish the current edit first, then try again." — never a code or
 * the raw wire message.
 */
import { FolderOpen } from "lucide-solid";
import {
  createEffect,
  createSignal,
  onCleanup,
  onMount,
  Show,
  type JSX,
} from "solid-js";
import { Portal } from "solid-js/web";
import { pickPaths } from "./pickPath";
import type { ContextMirror } from "./store";
import type { Transport } from "./transport";
import { uiError, type UiError } from "./uiError";

/** What the menu hands App so its Ctrl+S/Cmd+S handler can run Save. */
export interface ProjectMenuApi {
  save(): void;
}

/** The wire `code` out of a dispatch error reply or a thrown
 * DispatchError/TransportError — for the tx_open special case. */
const wireCode = (e: unknown): string | undefined => {
  const own = (e as { code?: unknown } | null)?.code;
  if (typeof own === "string") return own;
  const nested = (e as { error?: { code?: unknown } } | null)?.error?.code;
  return typeof nested === "string" ? nested : undefined;
};

export default function ProjectMenu(props: {
  transport: Transport;
  context: ContextMirror;
  register?: (api: ProjectMenuApi) => void;
}) {
  const [open, setOpen] = createSignal(false);
  const [pos, setPos] = createSignal({ x: 0, y: 0 });
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<UiError | null>(null);
  const [field, setField] = createSignal<"save" | "open" | null>(null);
  const [pathDraft, setPathDraft] = createSignal("");
  const [confirm, setConfirm] = createSignal<"new" | "open" | null>(null);
  const [pendingOpen, setPendingOpen] = createSignal<string | null>(null);
  const [status, setStatus] = createSignal("");
  let buttonEl: HTMLButtonElement | undefined;
  let popEl: HTMLDivElement | undefined;
  let statusTimer: ReturnType<typeof setTimeout> | undefined;

  const projectPath = () => props.context()?.project_path ?? null;
  /** Replacing the project asks first when there is anything to lose:
   * the project was never saved (project_path null) or the undo stack
   * says the doc moved off its defaults — a save does not clear that. */
  const needsConfirm = () =>
    projectPath() === null || props.context()?.can_undo === true;

  /** A short status next to the trigger, cleared ~3 s later. */
  const announce = (text: string) => {
    setStatus(text);
    if (statusTimer !== undefined) clearTimeout(statusTimer);
    statusTimer = setTimeout(() => setStatus(""), 3000);
  };
  onCleanup(() => {
    if (statusTimer !== undefined) clearTimeout(statusTimer);
  });

  /** Wire failures become one plain sentence; an open transaction gets
   * the specific next step, everything else the uiError mapping. */
  const fail = (action: string, e: unknown) => {
    if (wireCode(e) === "tx_open") {
      setError({
        text: "Finish the current edit first, then try again.",
        detail: (e as { message?: string })?.message,
      });
      return;
    }
    setError(uiError(action, e));
  };

  const doSave = (path?: string) => {
    setBusy(true);
    setError(null);
    props.transport
      .dispatch({
        cmd: "save_project",
        args: path === undefined ? {} : { path },
      })
      .then(
        (r) => {
          setBusy(false);
          if (r.ok) {
            setOpen(false);
            announce("Saved");
            // changed:false → no change event; pull project_path in.
            props.context.refresh();
          } else {
            fail("save the project", r.error);
          }
        },
        (e) => {
          setBusy(false);
          fail("save the project", e);
        },
      );
  };

  const doOpen = (dir: string) => {
    setBusy(true);
    setError(null);
    props.transport.dispatch({ cmd: "open_project", args: { path: dir } }).then(
      (r) => {
        setBusy(false);
        if (r.ok) {
          const name = (r.value as { name?: unknown })?.name;
          setOpen(false);
          announce(`Opened ${typeof name === "string" ? name : "project"}`);
          props.context.refresh();
        } else {
          fail("open the project", r.error);
        }
      },
      (e) => {
        setBusy(false);
        fail("open the project", e);
      },
    );
  };

  const doNew = () => {
    setBusy(true);
    setError(null);
    props.transport.dispatch({ cmd: "new_project", args: {} }).then(
      (r) => {
        setBusy(false);
        if (r.ok) {
          setOpen(false);
          announce("New project");
          props.context.refresh();
        } else {
          fail("start a new project", r.error);
        }
      },
      (e) => {
        setBusy(false);
        fail("start a new project", e);
      },
    );
  };

  /** Open over a project with something to lose asks first, like New. */
  const openWith = (dir: string) => {
    if (needsConfirm()) {
      setPendingOpen(dir);
      setConfirm("open");
      return;
    }
    doOpen(dir);
  };

  /** "Save as…"/"Open…": the native folder dialog in Tauri, the docked
   * inline path field everywhere else (a dead dialog plugin still
   * leaves the field). */
  const pickFolder = (forWhat: "save" | "open") => {
    setConfirm(null);
    pickPaths("folder").then(
      (picked) => {
        if (picked === "no-dialog") {
          setField(forWhat);
          setPathDraft("");
          return;
        }
        const first = picked[0];
        if (first === undefined) return;
        if (forWhat === "save") doSave(first);
        else openWith(first);
      },
      () => {
        setField(forWhat);
        setPathDraft("");
      },
    );
  };

  /** The menu's "Save" and Ctrl+S: reuse the saved dir when the
   * context names one, otherwise run the Save as… flow — which needs
   * the popover open for the inline field when there is no dialog. */
  const save = () => {
    setConfirm(null);
    if (projectPath() !== null) {
      doSave();
      return;
    }
    if (!open()) openMenu();
    pickFolder("save");
  };

  props.register?.({ save });

  const submitField = () => {
    const dir = pathDraft().trim();
    if (dir === "") {
      setError({ text: "Type a folder for the project first." });
      return;
    }
    if (field() === "save") doSave(dir);
    else openWith(dir);
  };

  const onNew = () => {
    setField(null);
    if (needsConfirm()) setConfirm("new");
    else doNew();
  };

  const openMenu = () => {
    const r = buttonEl?.getBoundingClientRect();
    setPos({ x: r?.left ?? 0, y: (r?.bottom ?? 0) + 4 });
    // Every open is the first-time story again: no leftovers of an
    // earlier attempt.
    setError(null);
    setField(null);
    setPathDraft("");
    setConfirm(null);
    setPendingOpen(null);
    setOpen(true);
  };

  const toggle = () => {
    if (open()) {
      setOpen(false);
      return;
    }
    openMenu();
  };

  // While the popover is open: Escape closes (focus returns to the
  // button), a mousedown outside the popover and its toggle closes, and
  // scroll/resize closes — the same rules SharePanel follows.
  createEffect(() => {
    if (!open()) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        setOpen(false);
        buttonEl?.focus();
      }
    };
    const onDown = (e: MouseEvent) => {
      const t = e.target;
      if (!(t instanceof Node)) return;
      if (popEl?.contains(t) === true || buttonEl?.contains(t) === true) return;
      setOpen(false);
    };
    const close = () => setOpen(false);
    const onScroll = (e: Event) => {
      const t = e.target;
      if (t instanceof Node && popEl?.contains(t) === true) return;
      setOpen(false);
    };
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("mousedown", onDown, true);
    window.addEventListener("resize", close);
    window.addEventListener("scroll", onScroll, true);
    onCleanup(() => {
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("mousedown", onDown, true);
      window.removeEventListener("resize", close);
      window.removeEventListener("scroll", onScroll, true);
    });
  });

  const savedLine = () => {
    const p = projectPath();
    return p === null ? "Not saved yet" : `Saved in ${p}`;
  };

  return (
    <>
      <button
        type="button"
        ref={buttonEl}
        aria-label="Project menu"
        aria-expanded={open()}
        aria-controls="project-menu"
        title="New, open or save the project."
        onClick={toggle}
      >
        <FolderOpen />
        Project
      </button>
      <span
        class="project-menu-status"
        data-testid="project-status"
        aria-live="polite"
      >
        {status()}
      </span>
      <Show when={open()}>
        <ProjectPopover x={pos().x} y={pos().y} setEl={(el) => (popEl = el)}>
          <Show when={error()}>
            {(e) => (
              <p
                class="field-error"
                data-testid="project-error"
                role="alert"
                title={e().detail}
              >
                {e().text}
              </p>
            )}
          </Show>

          <button
            type="button"
            role="menuitem"
            class="context-menu-item"
            aria-label="Save project"
            disabled={busy()}
            title="Save the project to its folder (Ctrl+S)."
            onClick={save}
          >
            Save
          </button>
          <button
            type="button"
            role="menuitem"
            class="context-menu-item"
            aria-label="Save project as"
            disabled={busy()}
            title="Pick a folder and save the project into it."
            onClick={() => pickFolder("save")}
          >
            Save as…
          </button>
          <button
            type="button"
            role="menuitem"
            class="context-menu-item"
            aria-label="Open project"
            disabled={busy()}
            title="Open a project folder saved before."
            onClick={() => pickFolder("open")}
          >
            Open…
          </button>
          <button
            type="button"
            role="menuitem"
            class="context-menu-item"
            aria-label="New project"
            disabled={busy()}
            title="Start a fresh project — the default kit at 90 BPM."
            onClick={onNew}
          >
            New project
          </button>

          <Show when={field() !== null}>
            <div class="share-section">
              <label class="share-hint" for="project-folder-field">
                Project folder
              </label>
              <div class="share-join-row" data-testid="project-folder-row">
                <input
                  id="project-folder-field"
                  type="text"
                  aria-label="Project folder"
                  data-testid="project-folder"
                  placeholder="/home/me/beats/song1"
                  title={
                    field() === "save"
                      ? "The folder the project saves into."
                      : "The folder of the saved project to open."
                  }
                  value={pathDraft()}
                  onInput={(e) => setPathDraft(e.currentTarget.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") submitField();
                  }}
                />
                <button
                  type="button"
                  aria-label={
                    field() === "save" ? "Save project" : "Open project"
                  }
                  disabled={busy()}
                  title={
                    field() === "save"
                      ? "Save the project into this folder."
                      : "Open the project in this folder."
                  }
                  onClick={submitField}
                >
                  {field() === "save" ? "Save" : "Open"}
                </button>
              </div>
            </div>
          </Show>

          <Show when={confirm() !== null}>
            <div class="share-confirm" data-testid="project-confirm">
              <p class="share-confirm-text">
                {confirm() === "new"
                  ? "Start a new project? Unsaved changes are lost."
                  : "Open this project? Unsaved changes are lost."}
              </p>
              <div class="share-row">
                <button
                  type="button"
                  aria-label={
                    confirm() === "new"
                      ? "Start new project"
                      : "Open project anyway"
                  }
                  disabled={busy()}
                  title={
                    confirm() === "new"
                      ? "Discard the unsaved project and start fresh."
                      : "Discard the unsaved changes and open the project."
                  }
                  onClick={() => {
                    if (confirm() === "new") doNew();
                    else {
                      const dir = pendingOpen();
                      if (dir !== null) doOpen(dir);
                    }
                  }}
                >
                  {confirm() === "new" ? "Start new" : "Open"}
                </button>
                <button
                  type="button"
                  aria-label="Keep current project"
                  disabled={busy()}
                  title="Stay in the current project."
                  onClick={() => {
                    setConfirm(null);
                    setPendingOpen(null);
                  }}
                >
                  Cancel
                </button>
              </div>
            </div>
          </Show>

          <p
            class="share-hint"
            data-testid="project-saved-in"
            title={projectPath() ?? "Not saved yet"}
            style={{
              overflow: "hidden",
              "text-overflow": "ellipsis",
              "white-space": "nowrap",
            }}
          >
            {savedLine()}
          </p>
        </ProjectPopover>
      </Show>
    </>
  );
}

/** The popover shell: a fixed-position menu whose left edge anchors to
 * the Project button's left edge, clamped back on screen with an 8 px
 * margin and flipped above the button when it would overflow the
 * bottom — the same keep-visible rules SharePopover applies. */
function ProjectPopover(props: {
  x: number;
  y: number;
  setEl: (el: HTMLDivElement | undefined) => void;
  children: JSX.Element;
}) {
  let el: HTMLDivElement | undefined;
  onMount(() => {
    props.setEl(el);
    if (el === undefined) return;
    const r = el.getBoundingClientRect();
    el.style.left = `${Math.min(
      Math.max(8, r.left),
      Math.max(8, window.innerWidth - r.width - 8),
    )}px`;
    if (r.bottom > window.innerHeight - 8) {
      el.style.top = `${Math.max(8, props.y - r.height - 8)}px`;
    }
  });
  onCleanup(() => props.setEl(undefined));
  return (
    <Portal>
      <div
        ref={el}
        id="project-menu"
        class="share-popover"
        data-testid="project-menu"
        role="menu"
        aria-label="Project menu"
        style={{ left: `${props.x}px`, top: `${props.y}px` }}
      >
        {props.children}
      </div>
    </Portal>
  );
}
