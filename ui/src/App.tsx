import { createSignal, onCleanup, onMount } from "solid-js";

/**
 * The fixed docked shell: top transport bar, left browser, center main view,
 * bottom detail strip + history scrubber, right agent panel (collapsed by
 * default, toggled by the button or Ctrl+K). No floating windows, ever.
 */
export default function App() {
  const [agentOpen, setAgentOpen] = createSignal(false);
  const toggleAgent = () => setAgentOpen((open) => !open);

  const onKeyDown = (event: KeyboardEvent) => {
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "k") {
      event.preventDefault();
      toggleAgent();
    }
  };

  onMount(() => window.addEventListener("keydown", onKeyDown));
  onCleanup(() => window.removeEventListener("keydown", onKeyDown));

  return (
    <div class="app">
      <header class="region transport-bar" data-testid="transport-bar" aria-label="Transport">
        <h1 class="transport-title">RamiWebDAW</h1>
        <div class="transport-spacer" />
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

      <aside class="region browser-panel" data-testid="browser-panel" aria-label="Browser">
        <p class="region-label">Browser</p>
      </aside>

      <main class="region main-view" data-testid="main-view" aria-label="Main view">
        <p class="region-label">Main view — empty project</p>
      </main>

      <section class="region detail-strip" data-testid="detail-strip" aria-label="Detail strip">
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
