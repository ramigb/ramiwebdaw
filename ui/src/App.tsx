import { createSignal, onCleanup, onMount } from "solid-js";
import { createMirror } from "./store";
import { pickTransport } from "./transport";
import type { Transport } from "./transport";

/**
 * The fixed docked shell: top transport bar, left browser, center main view,
 * bottom detail strip + history scrubber, right agent panel (collapsed by
 * default, toggled by the button or Ctrl+K). No floating windows, ever.
 *
 * The transport bar shows the core's tempo (read-only mirror), edits it
 * through `set_tempo` committed once on Enter/blur, and undoes/redoes via
 * commands — the UI never mutates project state itself.
 */
export default function App(props: { transport?: Transport }) {
  const transport = props.transport ?? pickTransport();
  const context = createMirror(transport);

  const [agentOpen, setAgentOpen] = createSignal(false);
  const toggleAgent = () => setAgentOpen((open) => !open);

  // Tempo field: `draft` is the gesture preview while the user types; the
  // command is dispatched once on commit, never per keystroke.
  const [draft, setDraft] = createSignal<string | null>(null);
  const [commandError, setCommandError] = createSignal<string | null>(null);

  const tempoDisplay = () => {
    const d = draft();
    if (d !== null) return d;
    const bpm = context()?.project.tempo_bpm;
    return bpm === undefined ? "" : String(bpm);
  };

  const commitTempo = () => {
    const d = draft();
    if (d === null) return;
    setDraft(null);
    const bpm = d.trim() === "" ? NaN : Number(d);
    if (!Number.isFinite(bpm) || bpm === context()?.project.tempo_bpm) return;
    transport.dispatch({ cmd: "set_tempo", args: { bpm } }).then((r) => {
      setCommandError(r.ok ? null : r.error.message);
    });
  };

  const runHistory = (cmd: "undo" | "redo") => {
    transport.dispatch({ cmd, args: {} }).then((r) => {
      if (!r.ok) setCommandError(r.error.message);
    });
  };

  // Ctrl+Z/Ctrl+Y belong to the browser while an editable control has focus.
  const editableTarget = (t: EventTarget | null) =>
    t instanceof HTMLElement &&
    (t instanceof HTMLInputElement ||
      t instanceof HTMLTextAreaElement ||
      t instanceof HTMLSelectElement ||
      t.isContentEditable);

  const onKeyDown = (event: KeyboardEvent) => {
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "k") {
      event.preventDefault();
      toggleAgent();
      return;
    }
    if (!(event.ctrlKey || event.metaKey) || editableTarget(event.target))
      return;
    const key = event.key.toLowerCase();
    if (key === "z" && event.shiftKey) {
      event.preventDefault();
      runHistory("redo");
    } else if (key === "z") {
      event.preventDefault();
      runHistory("undo");
    } else if (key === "y") {
      event.preventDefault();
      runHistory("redo");
    }
  };

  onMount(() => window.addEventListener("keydown", onKeyDown));
  onCleanup(() => window.removeEventListener("keydown", onKeyDown));

  return (
    <div class="app">
      <header
        class="region transport-bar"
        data-testid="transport-bar"
        aria-label="Transport"
      >
        <h1 class="transport-title">RamiWebDAW</h1>
        <label class="tempo-field">
          Tempo
          <input
            data-testid="tempo-input"
            type="number"
            min={40}
            max={300}
            step={1}
            value={tempoDisplay()}
            title="Project tempo in beats per minute (40–300); press Enter to apply."
            onInput={(e) => {
              setDraft(e.currentTarget.value);
              setCommandError(null);
            }}
            onKeyDown={(e) => {
              // Blur commits (focusout) and hands Ctrl+Z back to the app-level undo.
              if (e.key === "Enter") {
                commitTempo();
                e.currentTarget.blur();
              }
            }}
            onFocusOut={commitTempo}
          />
        </label>
        {commandError() && (
          <p class="field-error" data-testid="tempo-error" role="alert">
            {commandError()}
          </p>
        )}
        <div class="transport-spacer" />
        <button
          type="button"
          data-testid="undo-button"
          disabled={!context()?.can_undo}
          title="Undo the last change (Ctrl+Z)."
          onClick={() => runHistory("undo")}
        >
          Undo
        </button>
        <button
          type="button"
          data-testid="redo-button"
          disabled={!context()?.can_redo}
          title="Redo the last undone change (Ctrl+Y or Ctrl+Shift+Z)."
          onClick={() => runHistory("redo")}
        >
          Redo
        </button>
        <button
          type="button"
          aria-expanded={agentOpen()}
          aria-controls="agent-panel"
          title="Open or close the agent panel (Ctrl+K)."
          onClick={toggleAgent}
        >
          Agent
        </button>
      </header>

      <aside
        class="region browser-panel"
        data-testid="browser-panel"
        aria-label="Browser"
      >
        <p class="region-label">Browser</p>
      </aside>

      <main
        class="region main-view"
        data-testid="main-view"
        aria-label="Main view"
      >
        <p class="region-label">Main view — empty project</p>
      </main>

      <section
        class="region detail-strip"
        data-testid="detail-strip"
        aria-label="Detail strip"
      >
        <p class="region-label">Detail</p>
      </section>

      <section
        class="region history-scrubber"
        data-testid="history-scrubber"
        aria-label="History scrubber"
      >
        <p class="region-label">History</p>
      </section>

      <aside
        id="agent-panel"
        class="region agent-panel"
        data-testid="agent-panel"
        data-collapsed={agentOpen() ? undefined : ""}
        aria-label="Agent panel"
      >
        <p class="region-label">Agent</p>
      </aside>
    </div>
  );
}
