/**
 * The top-bar branch picker: the current branch's name as a button that
 * opens a docked dropdown anchored inside the transport bar (never a
 * floating window — same pattern as the stack popover). The panel lists
 * every branch (`list_branches`), creates new ones (`create_branch` —
 * while a history preview is active a second button forks "from this
 * moment"), switches (`switch_branch`) and merges a branch into the
 * current one (`merge_branch`).
 *
 * Open merge conflicts (get_context → conflicts) show as a count badge
 * on the toggle and as a pick-one row each in the panel: "Keep ours"
 * keeps the merge-target branch's value, "Keep theirs" the merged-in
 * branch's (`resolve_conflict`).
 *
 * `list_branches` is only dispatched while the panel is open — the
 * closed toggle shows the live branch's name straight from the context
 * mirror's `branch` field, no extra dispatch. After each action the
 * panel re-reads the list and re-queries the mirror, since
 * `create_branch`/`switch_branch` report `changed:false`/`true`
 * unevenly and the mirror owns `branch`/`conflicts`.
 */
import { GitBranch } from "lucide-solid";
import {
  createEffect,
  createSignal,
  For,
  onCleanup,
  onMount,
  Show,
} from "solid-js";
import type { Command, Transport } from "./transport";
import type { ContextMirror } from "./store";
import { actionForCmd, uiError, type UiError } from "./uiError";

/** One `list_branches` row (`{id,name,base,heads}` — only id/name used). */
interface BranchRow {
  id: string;
  name: string;
}

const isBranchRow = (b: unknown): b is BranchRow =>
  typeof b === "object" &&
  b !== null &&
  typeof (b as BranchRow).id === "string" &&
  typeof (b as BranchRow).name === "string";

export default function BranchPicker(props: {
  transport: Transport;
  context: ContextMirror;
}) {
  const [open, setOpen] = createSignal(false);
  const [branches, setBranches] = createSignal<BranchRow[]>([]);
  const [currentId, setCurrentId] = createSignal<string | null>(null);
  const [draft, setDraft] = createSignal("");
  const [error, setError] = createSignal<UiError | null>(null);
  let rootEl: HTMLDivElement | undefined;

  const conflicts = () => props.context()?.conflicts ?? [];
  const previewing = () => props.context()?.previewing ?? null;

  // The live branch's display name: the context mirror's `branch`
  // first (always current), the fetched list as a fallback.
  const currentName = () =>
    props.context()?.branch?.name ??
    branches().find((b) => b.id === currentId())?.name ??
    "main";

  // `list_branches` is read each time the panel opens and after each
  // panel action (`create_branch` replies changed:false so no change
  // event follows). A closed picker never dispatches — the toggle's
  // label comes from get_context → branch.
  let seq = 0;
  const refresh = () => {
    const mine = ++seq;
    props.transport.dispatch({ cmd: "list_branches", args: {} }).then(
      (r) => {
        if (mine !== seq) return;
        if (r.ok) {
          const v = r.value as { current?: unknown; branches?: unknown };
          setCurrentId(typeof v.current === "string" ? v.current : null);
          setBranches(
            Array.isArray(v.branches) ? v.branches.filter(isBranchRow) : [],
          );
        } else {
          setError(uiError("load the branches", r.error));
        }
      },
      (e) => setError(uiError("load the branches", e)),
    );
  };
  createEffect(() => {
    if (open()) refresh();
  });

  const run = (cmd: Command, after?: () => void) => {
    props.transport.dispatch(cmd).then(
      (r) => {
        if (r.ok) {
          setError(null);
          refresh();
          // Commands answering changed:false fire no change event —
          // re-query the mirror for `branch`/`conflicts`/`previewing`.
          props.context.refresh();
          if (after !== undefined) after();
        } else {
          setError(uiError(actionForCmd(cmd.cmd), r.error));
        }
      },
      (e) => setError(uiError(actionForCmd(cmd.cmd), e)),
    );
  };

  /** `create_branch` — from the live project, or from the previewed
   * moment when `fromMoment` is given ("branch from here"). */
  const createBranch = (fromMoment?: string) => {
    const name = draft().trim();
    if (name === "") {
      setError({
        text: "Type a branch name first — 1–64 characters, no path characters.",
      });
      return;
    }
    setDraft("");
    run({
      cmd: "create_branch",
      args: fromMoment === undefined ? { name } : { name, from_moment: fromMoment },
    });
  };

  const switchTo = (id: string) =>
    run({ cmd: "switch_branch", args: { branch: id } }, () => setOpen(false));

  const mergeFrom = (id: string) =>
    run({ cmd: "merge_branch", args: { from: id } });

  const resolve = (conflictId: string, pick: "ours" | "theirs") =>
    run({ cmd: "resolve_conflict", args: { conflict_id: conflictId, pick } });

  onMount(() => {
    // Escape closes; a mousedown outside the picker closes — same
    // anchored-panel discipline as the stack popover.
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && open()) {
        e.stopPropagation();
        setOpen(false);
      }
    };
    const onDown = (e: MouseEvent) => {
      const t = e.target;
      if (!(t instanceof Node) || rootEl?.contains(t)) return;
      setOpen(false);
    };
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("mousedown", onDown, true);
    onCleanup(() => {
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("mousedown", onDown, true);
    });
  });

  return (
    <div class="branch-picker" ref={rootEl}>
      <button
        type="button"
        class="branch-toggle"
        data-testid="branch-toggle"
        aria-expanded={open()}
        aria-controls="branch-panel"
        title="The current branch — click to list, create, switch or merge branches."
        onClick={() => setOpen((o) => !o)}
      >
        <GitBranch />
        <span class="branch-name" data-testid="branch-name">
          {currentName()}
        </span>
        <Show when={conflicts().length > 0}>
          <span
            class="branch-badge"
            data-testid="branch-conflict-badge"
            title={`${conflicts().length} open merge conflict${conflicts().length === 1 ? "" : "s"} — open the branch menu to pick a side.`}
          >
            {conflicts().length}
          </span>
        </Show>
      </button>
      <Show when={open()}>
        <div
          id="branch-panel"
          class="branch-panel"
          data-testid="branch-panel"
          role="dialog"
          aria-label="Branches"
        >
          <ul class="branch-list" data-testid="branch-list">
            <For each={branches()}>
              {(b) => (
                <li
                  class="branch-row"
                  data-testid={`branch-row-${b.id}`}
                  data-current={b.id === currentId() ? "" : undefined}
                >
                  <span
                    class="branch-row-name"
                    title={b.id === currentId() ? `${b.name} — the live branch.` : b.name}
                  >
                    {b.name}
                  </span>
                  <Show
                    when={b.id === currentId()}
                    fallback={
                      <>
                        <button
                          type="button"
                          class="branch-btn"
                          data-testid={`branch-switch-${b.id}`}
                          title={`Switch the live project to "${b.name}" — this branch's edits stay here, undo resets.`}
                          onClick={() => switchTo(b.id)}
                        >
                          Switch
                        </button>
                        <button
                          type="button"
                          class="branch-btn"
                          data-testid={`branch-merge-${b.id}`}
                          title={`Merge "${b.name}" into ${currentName()} — every edit survives; clashing edits become conflicts.`}
                          onClick={() => mergeFrom(b.id)}
                        >
                          Merge
                        </button>
                      </>
                    }
                  >
                    <span class="branch-tag">current</span>
                  </Show>
                </li>
              )}
            </For>
          </ul>
          <div class="branch-create">
            <input
              type="text"
              data-testid="branch-new-name"
              placeholder="New branch name"
              title="Name for the new branch — 1–64 characters, unique, no path characters."
              value={draft()}
              onInput={(e) => setDraft(e.currentTarget.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") createBranch();
              }}
            />
            <button
              type="button"
              class="branch-btn"
              data-testid="branch-create"
              title="Create a branch from the live project — it does not switch to it."
              onClick={() => createBranch()}
            >
              Create
            </button>
            <Show when={previewing() !== null}>
              <button
                type="button"
                class="branch-btn"
                data-testid="branch-create-moment"
                title="Create a branch starting from the history moment being previewed."
                onClick={() => {
                  const m = previewing();
                  if (m !== null) createBranch(m);
                }}
              >
                From this moment
              </button>
            </Show>
          </div>
          <Show when={conflicts().length > 0}>
            <div class="branch-conflicts" data-testid="branch-conflicts">
              <p class="branch-conflicts-title">
                Merge conflicts — pick a side for each:
              </p>
              <For each={conflicts()}>
                {(c) => (
                  <div class="conflict-row" data-testid={`conflict-${c.id}`}>
                    <span
                      class="conflict-label"
                      title={`${c.entity} ${c.entity_id}: ${c.kind} — clashing fields: ${c.fields.join(", ")}`}
                    >
                      {c.entity} {c.entity_id} — {c.fields.join(", ")}
                    </span>
                    <button
                      type="button"
                      class="branch-btn"
                      data-testid={`conflict-ours-${c.id}`}
                      title="Keep the merge-target branch's value (ours)."
                      onClick={() => resolve(c.id, "ours")}
                    >
                      Keep ours
                    </button>
                    <button
                      type="button"
                      class="branch-btn"
                      data-testid={`conflict-theirs-${c.id}`}
                      title="Keep the merged-in branch's value (theirs)."
                      onClick={() => resolve(c.id, "theirs")}
                    >
                      Keep theirs
                    </button>
                  </div>
                )}
              </For>
            </div>
          </Show>
          <Show when={error() !== null}>
            <p
              class="field-error"
              data-testid="branch-error"
              role="alert"
              title={error()!.detail}
            >
              {error()!.text}
            </p>
          </Show>
        </div>
      </Show>
    </div>
  );
}
