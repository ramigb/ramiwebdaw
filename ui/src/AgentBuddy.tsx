/**
 * The agent buddy (Rami, 2026-11-28): a small violet critter that lives
 * in the Agent button. It naps while no agent works, thinks while the
 * built-in agent is mid-turn, and hops while any agent (the built-in
 * one or an MCP client) edits the project. Each edit sends a spark from
 * the buddy to what changed, which then glows violet for a moment; a
 * status line says what the agent did. Purely visual: the spark and
 * glow are pointer-transparent and never move layout.
 */
import {
  createEffect,
  createSignal,
  on,
  onCleanup,
  onMount,
  Show,
  type Accessor,
} from "solid-js";
import { Portal } from "solid-js/web";
import type { ProjectContext } from "./store";
import type { Transport } from "./transport";
import { agentBeat, agentBusy, agentDid, humanLine } from "./agentActivity";

/** How long an edit keeps the buddy hopping. */
const WORK_MS = 2500;

let gradientIds = 0;

/** The buddy itself: state "idle" (napping), "thinking" or "working". */
export function BuddyFace(props: { state: string; size?: number }) {
  const g = `buddy-g-${++gradientIds}`;
  const size = () => props.size ?? 26;
  return (
    <svg
      class="buddy-svg"
      data-state={props.state}
      viewBox="0 0 32 32"
      width={size()}
      height={size()}
      aria-hidden="true"
    >
      <defs>
        <radialGradient id={g} cx="38%" cy="32%" r="75%">
          <stop offset="0" stop-color="#f3e8ff" />
          <stop offset="0.45" stop-color="#c084fc" />
          <stop offset="1" stop-color="#7e22ce" />
        </radialGradient>
      </defs>
      <g class="buddy-body">
        <path
          d="M16.5 8 Q17.5 4.2 21.2 3.2"
          stroke="#c084fc"
          stroke-width="1.4"
          fill="none"
          stroke-linecap="round"
        />
        <circle class="buddy-tip" cx="21.6" cy="3.1" r="2" fill="#22d3ee" />
        <path
          d="M5 19 C5 10.5 11 7.5 16 7.5 C21 7.5 27 10.5 27 19 C27 26 22.5 29 16 29 C9.5 29 5 26 5 19 Z"
          fill={`url(#${g})`}
        />
        <ellipse cx="9.4" cy="22.2" rx="2" ry="1.2" fill="#f9a8d4" opacity="0.6" />
        <ellipse cx="22.6" cy="22.2" rx="2" ry="1.2" fill="#f9a8d4" opacity="0.6" />
        <g class="buddy-eyes-open">
          <ellipse cx="12" cy="18" rx="2.1" ry="2.7" fill="#1e1033" />
          <ellipse cx="20" cy="18" rx="2.1" ry="2.7" fill="#1e1033" />
          <circle cx="12.8" cy="17" r="0.8" fill="#ffffff" />
          <circle cx="20.8" cy="17" r="0.8" fill="#ffffff" />
        </g>
        <g
          class="buddy-eyes-closed"
          stroke="#1e1033"
          stroke-width="1.3"
          stroke-linecap="round"
          fill="none"
        >
          <path d="M10 18.5 Q12 20 14 18.5" />
          <path d="M18 18.5 Q20 20 22 18.5" />
        </g>
        <path
          class="buddy-mouth"
          d="M14.5 23 Q16 24.4 17.5 23"
          stroke="#1e1033"
          stroke-width="1.1"
          fill="none"
          stroke-linecap="round"
        />
      </g>
    </svg>
  );
}

/** Where an edited entity shows on screen right now, if anywhere. */
function findTarget(ids: string[], context: ProjectContext | undefined): Element | null {
  const slots = context?.project.slots ?? {};
  const owner = (id: string): string | undefined =>
    Object.values(slots).find((s) => s?.id === id || s?.variants?.includes(id))?.track;
  for (const id of ids) {
    for (const key of [id, owner(id)]) {
      if (key === undefined) continue;
      for (const prefix of ["playlist-clip-", "track-header-", "mixer-strip-"]) {
        const el = document.querySelector(`[data-testid="${prefix}${key}"]`);
        if (el !== null && el.getBoundingClientRect().width > 0) return el;
      }
    }
  }
  return null;
}

/** Entity ids whose mirror JSON changed between two contexts (tracks
 * directly; patterns and slots through the track that owns them). */
function changedTracks(
  prev: Map<string, string>,
  next: Map<string, string>,
  context: ProjectContext,
): string[] {
  const out = new Set<string>();
  const slots = context.project.slots ?? {};
  for (const [k, v] of next) {
    if (prev.get(k) === v) continue;
    const [kind, id] = [k.slice(0, 1), k.slice(2)];
    if (kind === "t") out.add(id);
    else if (kind === "s" && slots[id] !== undefined) out.add(slots[id].track);
    else if (kind === "p") {
      const s = Object.values(slots).find((x) => x?.variants?.includes(id));
      if (s !== undefined) out.add(s.track);
    }
  }
  return [...out];
}

function signature(context: ProjectContext): Map<string, string> {
  const m = new Map<string, string>();
  for (const t of context.project.tracks ?? []) m.set(`t:${t.id}`, JSON.stringify(t));
  for (const [id, p] of Object.entries(context.project.patterns ?? {})) {
    m.set(`p:${id}`, JSON.stringify(p));
  }
  for (const [id, s] of Object.entries(context.project.slots ?? {})) {
    m.set(`s:${id}`, JSON.stringify(s));
  }
  return m;
}

export default function AgentBuddy(props: {
  transport: Transport;
  context: Accessor<ProjectContext | undefined>;
  open: Accessor<boolean>;
  onToggle(): void;
}) {
  let home: HTMLButtonElement | undefined;
  let layer: HTMLDivElement | undefined;
  const [now, setNow] = createSignal(Date.now());

  const working = () => {
    const b = agentBeat();
    return b !== null && now() - b.at < WORK_MS;
  };
  const state = () => (working() ? "working" : agentBusy() ? "thinking" : "idle");
  const say = () =>
    state() === "working" ? (agentBeat()?.text ?? "") : state() === "thinking" ? "Thinking…" : "";

  // A clock only while something is happening, so the hop ends on time.
  createEffect(() => {
    if (agentBeat() === null && !agentBusy()) return;
    const t = setInterval(() => setNow(Date.now()), 250);
    onCleanup(() => clearInterval(t));
  });
  createEffect(on(agentBeat, () => setNow(Date.now())));

  // Agent edits from outside the panel (MCP): the newest history entry
  // is agent-origin. The first read only primes the baseline.
  let lastId: string | undefined;
  let primed = false;
  let busyEnded = 0;
  createEffect(
    on(agentBusy, (b, prev) => {
      if (prev === true && !b) busyEnded = Date.now();
    }),
  );
  const checkHistory = () => {
    props.transport.dispatch({ cmd: "list_history", args: { limit: 1 } }).then(
      (r) => {
        if (!r.ok) return;
        const e = (r.value as { entries?: unknown } | null)?.entries;
        const top = Array.isArray(e) ? (e[0] as Record<string, unknown> | undefined) : undefined;
        const id = typeof top?.id === "string" ? top.id : undefined;
        if (!primed) {
          primed = true;
          lastId = id;
          return;
        }
        if (id === undefined || id === lastId) return;
        lastId = id;
        const origin = typeof top?.origin === "string" ? top.origin : "";
        // The commit label ("Dice slot …: Fill"), not an error.
        const label = top?.message;
        const message = typeof label === "string" ? label : "";
        // The panel's own turn already narrates itself.
        if (origin.startsWith("agent:") && !agentBusy() && Date.now() - busyEnded > 1500) {
          agentDid(humanLine(message || "Edited the project"));
        }
      },
      () => {},
    );
  };
  onMount(checkHistory);
  onCleanup(props.transport.onChange(checkHistory));

  // What changed in the mirror, to point the spark at.
  let sig = new Map<string, string>();
  const [changed, setChanged] = createSignal<{ ids: string[]; at: number }>({ ids: [], at: 0 });
  createEffect(() => {
    const c = props.context();
    if (c === undefined) return;
    const next = signature(c);
    if (sig.size > 0) {
      const ids = changedTracks(sig, next, c);
      if (ids.length > 0) setChanged({ ids, at: Date.now() });
    }
    sig = next;
  });

  // Spark + glow, at most one every 300 ms.
  let lastFx = 0;
  const reduced = () =>
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  const fx = (el: Element) => {
    if (layer === undefined || home === undefined || Date.now() - lastFx < 300) return;
    lastFx = Date.now();
    const r = el.getBoundingClientRect();
    const h = home.getBoundingClientRect();
    const ring = document.createElement("div");
    ring.className = "agent-touch";
    ring.dataset.testid = "agent-touch";
    Object.assign(ring.style, {
      left: `${r.left}px`,
      top: `${r.top}px`,
      width: `${r.width}px`,
      height: `${r.height}px`,
    });
    layer.append(ring);
    setTimeout(() => ring.remove(), 2000);
    if (reduced()) return;
    const spark = document.createElement("div");
    spark.className = "agent-spark";
    layer.append(spark);
    const x0 = h.left + h.width / 2;
    const y0 = h.top + h.height / 2;
    const x1 = r.left + Math.min(r.width / 2, 90);
    const y1 = r.top + r.height / 2;
    if (typeof spark.animate !== "function") return void spark.remove();
    spark
      .animate(
        [
          { transform: `translate(${x0}px, ${y0}px) scale(0.5)`, opacity: 0 },
          {
            transform: `translate(${(x0 + x1) / 2}px, ${Math.min(y0, y1) + 40}px) scale(1.1)`,
            opacity: 1,
            offset: 0.5,
          },
          { transform: `translate(${x1}px, ${y1}px) scale(0.4)`, opacity: 0.3 },
        ],
        { duration: 650, easing: "cubic-bezier(0.3, 0.7, 0.4, 1)" },
      )
      .finished.then(
        () => spark.remove(),
        () => spark.remove(),
      );
  };
  createEffect(
    on([agentBeat, changed], ([b, c]) => {
      if (b === null || Date.now() - b.at > WORK_MS) return;
      const recent = Date.now() - c.at < 1500 ? c.ids : [];
      // Let the mirror and the views catch up before measuring.
      requestAnimationFrame(() => {
        const el = findTarget([...b.ids, ...recent], props.context());
        if (el !== null) fx(el);
      });
    }),
  );

  return (
    <>
      <span class="agent-buddy" data-state={state()}>
        <button
          ref={home}
          type="button"
          class="agent-toggle-btn"
          data-testid="agent-buddy"
          data-state={state()}
          aria-expanded={props.open()}
          aria-controls="agent-panel"
          title={
            state() === "idle"
              ? "Open or close the agent panel (Ctrl+K). The little buddy naps until an agent (this one or one connected over MCP) edits the project, then shows you where."
              : say()
          }
          onClick={() => props.onToggle()}
        >
          <BuddyFace state={state()} size={22} />
          Agent
        </button>
        <span class="agent-buddy-say" role="status" data-testid="agent-buddy-say">
          <Show when={say() !== ""}>{say()}</Show>
        </span>
      </span>
      <Portal>
        <div ref={layer} class="agent-fx-layer" aria-hidden="true" />
      </Portal>
    </>
  );
}
