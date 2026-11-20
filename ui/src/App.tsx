import { createSignal, onCleanup, onMount } from "solid-js";
import { createMirror, createTransportMirror } from "./store";
import { pickTransport } from "./transport";
import type { Command, Transport } from "./transport";
import { formatPosition, TICKS_PER_BAR } from "./position";
import SettingsPanel from "./SettingsPanel";
import StepSequencer from "./StepSequencer";
import Browser from "./Browser";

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
  const transportView = createTransportMirror(transport);

  const [agentOpen, setAgentOpen] = createSignal(false);
  const toggleAgent = () => setAgentOpen((open) => !open);
  const [settingsOpen, setSettingsOpen] = createSignal(false);
  const toggleSettings = () => setSettingsOpen((open) => !open);

  // Transport state comes from the get_transport mirror; loop and metronome
  // are doc fields read from the get_context mirror's `project`.
  const playing = () => transportView.state()?.playing === true;
  const playheadTicks = () => transportView.state()?.playhead_ticks ?? 0;
  const loopRegion = () => context()?.project.loop_region ?? null;
  const metronomeOn = () => context()?.project.metronome?.enabled === true;

  // `play`/`stop` report changed:false, so refresh the mirror ourselves
  // once the dispatch lands.
  const runTransport = (cmd: Command) => {
    transport.dispatch(cmd).then((r) => {
      if (!r.ok) setCommandError(r.error.message);
      transportView.refresh();
    });
  };

  const togglePlay = () =>
    runTransport(
      playing() ? { cmd: "stop", args: {} } : { cmd: "play", args: {} },
    );

  const toggleLoop = () =>
    runTransport(
      loopRegion() !== null
        ? { cmd: "set_loop", args: { clear: true } }
        : {
            cmd: "set_loop",
            args: { start: 0, end: TICKS_PER_BAR },
          },
    );

  const toggleMetronome = () =>
    runTransport({
      cmd: "set_metronome",
      args: { enabled: !metronomeOn() },
    });

  // The playhead bar shows the position inside the loop region, or inside
  // the first bar when no loop is set.
  const playheadRange = () => loopRegion() ?? { start: 0, end: TICKS_PER_BAR };
  const playheadPct = () => {
    const { start, end } = playheadRange();
    if (end <= start) return 0;
    const pct = ((playheadTicks() - start) / (end - start)) * 100;
    return Math.min(100, Math.max(0, pct));
  };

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
    // F6 scrolls to and focuses the step sequencer — a view-only local
    // action, so it also fires while an editable control has focus.
    if (
      event.key === "F6" &&
      !event.ctrlKey &&
      !event.metaKey &&
      !event.altKey
    ) {
      event.preventDefault();
      const seq = document.querySelector<HTMLElement>(
        '[data-testid="step-sequencer"]',
      );
      seq?.focus();
      seq?.scrollIntoView({ block: "nearest" });
      return;
    }
    // Space toggles play/stop unless an editable control (native typing) or
    // a button (native activation) has focus.
    if (
      event.key === " " &&
      !event.ctrlKey &&
      !event.metaKey &&
      !event.altKey &&
      !editableTarget(event.target) &&
      !(event.target instanceof HTMLButtonElement)
    ) {
      event.preventDefault();
      togglePlay();
      return;
    }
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
        <button
          type="button"
          aria-label={playing() ? "Stop" : "Play"}
          title="Start or stop playback (Space)."
          onClick={togglePlay}
        >
          {playing() ? "Stop" : "Play"}
        </button>
        <span
          class="position-readout"
          data-testid="position"
          title="Playhead position as bars.beats.sixteenths."
        >
          {formatPosition(playheadTicks())}
        </span>
        <div
          class="playhead-lane"
          data-testid="playhead-lane"
          title="Playhead position across the loop region, or the first bar when no loop is set."
        >
          <div
            class="playhead-marker"
            data-testid="playhead"
            style={{ left: `${playheadPct()}%` }}
          />
        </div>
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
        <button
          type="button"
          aria-label="Loop"
          aria-pressed={loopRegion() !== null}
          title="Toggle the loop region; enabling it with no loop sets one bar."
          onClick={toggleLoop}
        >
          Loop
        </button>
        <button
          type="button"
          aria-label="Metronome"
          aria-pressed={metronomeOn()}
          title="Toggle the metronome click during playback."
          onClick={toggleMetronome}
        >
          Met
        </button>
        {commandError() && (
          <p class="field-error" data-testid="tempo-error" role="alert">
            {commandError()}
          </p>
        )}
        <div class="transport-spacer" />
        <button
          type="button"
          aria-label="Settings"
          aria-expanded={settingsOpen()}
          aria-controls="settings-panel"
          title="Open or close the Settings panel."
          onClick={toggleSettings}
        >
          ⚙
        </button>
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
        <Browser transport={transport} />
      </aside>

      <main
        class="region main-view"
        data-testid="main-view"
        aria-label="Main view"
      >
        <StepSequencer transport={transport} context={context} />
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

      <section
        id="settings-panel"
        class="region settings-panel"
        data-testid="settings-panel"
        data-collapsed={settingsOpen() ? undefined : ""}
        aria-label="Settings"
      >
        <SettingsPanel transport={transport} open={settingsOpen} />
      </section>
    </div>
  );
}
