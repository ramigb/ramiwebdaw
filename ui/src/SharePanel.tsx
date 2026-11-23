/**
 * The transport-bar share cluster: while a multiplayer session runs it
 * shows the connected peers as round avatars, then the "Share" button
 * that opens a popover anchored under it. The popover renders through a
 * Portal at `position: fixed`, so no docked panel's overflow clips it —
 * the same anchored-menu discipline as ContextMenu. Esc, an outside
 * press, scroll or resize closes it.
 *
 * Every action is a wire command — `create_invite`, `join`, `leave`,
 * `revoke_invites` — and the peer list is the `list_peers` query,
 * polled once a second while a session runs and stopped when offline
 * (parity: the UI keeps view state only — the popover flag, the last
 * minted ticket, the join draft plus its inline "replaces your project"
 * confirm, and the latest peer list). Errors render through `uiError`,
 * never raw.
 */
import { Copy, Users } from "lucide-solid";
import {
  createEffect,
  createSignal,
  For,
  onCleanup,
  onMount,
  Show,
  type JSX,
} from "solid-js";
import { Portal } from "solid-js/web";
import type { Command, Transport } from "./transport";
import { uiError, type UiError } from "./uiError";

/** One `list_peers` row: an iroh node id plus its handshake state. */
interface PeerRow {
  peer: string;
  connected: boolean;
}

const isPeerRow = (p: unknown): p is PeerRow =>
  typeof p === "object" &&
  p !== null &&
  typeof (p as PeerRow).peer === "string" &&
  typeof (p as PeerRow).connected === "boolean";

/** The number of `--track-*` tokens in theme.css the avatar color hashes onto. */
const TRACK_TOKENS = 12;

/** Deterministic avatar color: hash the peer id onto a track token, so
 * the same peer keeps the same color across views and sessions. */
const peerColor = (id: string): string => {
  let h = 0;
  for (let i = 0; i < id.length; i++) h = (h * 31 + id.charCodeAt(i)) | 0;
  return `var(--track-${(Math.abs(h) % TRACK_TOKENS) + 1})`;
};

/** The two-letter avatar label: the peer id's first two characters. */
const initials = (id: string): string => [...id].slice(0, 2).join("");

export default function SharePanel(props: { transport: Transport }) {
  const [open, setOpen] = createSignal(false);
  const [pos, setPos] = createSignal({ x: 0, y: 0 });
  const [session, setSession] = createSignal({
    hosting: false,
    joined: false,
  });
  const [peers, setPeers] = createSignal<PeerRow[]>([]);
  const [ticket, setTicket] = createSignal<string | null>(null);
  const [hint, setHint] = createSignal("");
  const [joinDraft, setJoinDraft] = createSignal("");
  const [confirmJoin, setConfirmJoin] = createSignal(false);
  const [error, setError] = createSignal<UiError | null>(null);
  let buttonEl: HTMLButtonElement | undefined;
  let popEl: HTMLDivElement | undefined;
  let ticketEl: HTMLInputElement | undefined;

  const inSession = () => session().hosting || session().joined;
  const shownPeers = () => peers().slice(0, 4);
  const extraPeers = () => peers().slice(4);

  let seq = 0;
  /** The one `list_peers` read — on mount, once a second while a session
   * runs, and right after every session-changing command. A failed poll
   * stays silent: the last list keeps showing and the next tick retries. */
  const pollPeers = () => {
    const mine = ++seq;
    props.transport.query({ query: "list_peers", args: {} }).then(
      (v) => {
        if (mine !== seq) return;
        const r = v as {
          peers?: unknown;
          hosting?: unknown;
          joined?: unknown;
        };
        setPeers(Array.isArray(r.peers) ? r.peers.filter(isPeerRow) : []);
        setSession({ hosting: r.hosting === true, joined: r.joined === true });
      },
      () => {},
    );
  };
  onMount(pollPeers);
  createEffect(() => {
    if (!inSession()) return;
    const id = setInterval(pollPeers, 1000);
    onCleanup(() => clearInterval(id));
  });

  /** The single dispatch path for the four session commands: a rejected
   * command becomes a friendly inline `uiError`; a success clears it and
   * re-reads the peer list (replies report changed:false, so no change
   * event follows). */
  const run = (cmd: Command, action: string, after?: (v: unknown) => void) => {
    props.transport.dispatch(cmd).then(
      (r) => {
        if (r.ok) {
          setError(null);
          after?.(r.value);
          pollPeers();
        } else {
          setError(uiError(action, r.error));
        }
      },
      (e) => setError(uiError(action, e)),
    );
  };

  const invite = () =>
    run({ cmd: "create_invite", args: {} }, "start sharing", (v) => {
      const t = (v as { ticket?: unknown }).ticket;
      setTicket(typeof t === "string" ? t : null);
      setHint("Send this to a friend. They paste it under Join.");
    });

  const revoke = () =>
    run({ cmd: "revoke_invites", args: {} }, "revoke the invites", () => {
      setTicket(null);
      setHint("Old tickets stopped working — mint a fresh invite below.");
    });

  const copyTicket = async () => {
    const t = ticket();
    if (t === null) return;
    try {
      await navigator.clipboard.writeText(t);
      setHint("Copied — send it to a friend. They paste it under Join.");
    } catch {
      ticketEl?.select();
      setHint("Press Ctrl+C to copy.");
    }
  };

  const startJoin = () => {
    if (joinDraft().trim() === "") {
      setError({
        text: "Paste a ticket first — it's one line starting with rdaw1.",
      });
      return;
    }
    setError(null);
    setConfirmJoin(true);
  };

  const join = () =>
    run(
      { cmd: "join", args: { ticket: joinDraft().trim() } },
      "join the session",
      () => {
        setJoinDraft("");
        setConfirmJoin(false);
      },
    );

  const leave = () =>
    run({ cmd: "leave", args: {} }, "leave the session", () => {
      setTicket(null);
      setHint("");
    });

  const toggle = () => {
    if (open()) {
      setOpen(false);
      return;
    }
    const r = buttonEl?.getBoundingClientRect();
    setPos({ x: r?.left ?? 0, y: (r?.bottom ?? 0) + 4 });
    setConfirmJoin(false);
    setError(null);
    setOpen(true);
  };

  // While the popover is open: Escape closes (focus returns to the
  // button), a mousedown outside the popover and its toggle closes, and
  // scroll/resize closes — the same rules ContextMenu follows.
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
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("mousedown", onDown, true);
    window.addEventListener("resize", close);
    window.addEventListener("scroll", close, true);
    onCleanup(() => {
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("mousedown", onDown, true);
      window.removeEventListener("resize", close);
      window.removeEventListener("scroll", close, true);
    });
  });

  /** The minted ticket as a read-only field plus its Copy button —
   * shared by the hosting view and the just-invited offline view. */
  const ticketRow = (t: string) => (
    <div class="share-ticket-row">
      <input
        ref={ticketEl}
        type="text"
        readOnly
        aria-label="Invite ticket"
        title="The join ticket — one line starting with rdaw1."
        value={t}
      />
      <button
        type="button"
        aria-label="Copy invite ticket"
        title="Copy the ticket to the clipboard."
        onClick={() => void copyTicket()}
      >
        <Copy />
        Copy
      </button>
    </div>
  );

  const peerList = () => (
    <div class="share-section" data-testid="share-peer-list">
      <p class="share-hint">
        {peers().length === 0 ? "No one is connected yet." : "In this session:"}
      </p>
      <For each={peers()}>
        {(p) => (
          <div class="share-peer-row" data-testid="peer-row">
            <span
              class="share-peer"
              style={{ background: peerColor(p.peer) }}
              aria-hidden="true"
            >
              {initials(p.peer)}
            </span>
            <span class="share-peer-id">{p.peer}</span>
            <Show when={!p.connected}>
              <span class="share-peer-state">connecting…</span>
            </Show>
          </div>
        )}
      </For>
    </div>
  );

  return (
    <div class="share-cluster">
      <Show when={peers().length > 0}>
        <div class="share-peers" data-testid="share-peers">
          <For each={shownPeers()}>
            {(p) => (
              <span
                class="share-peer"
                data-testid="peer-avatar"
                style={{ background: peerColor(p.peer) }}
                title={p.connected ? p.peer : `${p.peer} (connecting…)`}
              >
                {initials(p.peer)}
              </span>
            )}
          </For>
          <Show when={extraPeers().length > 0}>
            <span
              class="share-peer share-peer-more"
              data-testid="peer-more"
              title={extraPeers()
                .map((p) => p.peer)
                .join(", ")}
            >
              +{extraPeers().length}
            </span>
          </Show>
        </div>
      </Show>
      <button
        type="button"
        ref={buttonEl}
        aria-label="Share project"
        aria-expanded={open()}
        aria-controls="share-popover"
        title="Share this project: invite a friend or join their session."
        onClick={toggle}
      >
        <Users />
        Share
      </button>
      <Show when={open()}>
        <SharePopover x={pos().x} y={pos().y} setEl={(el) => (popEl = el)}>
          <Show when={error()}>
            {(e) => (
              <p
                class="field-error"
                data-testid="share-error"
                role="alert"
                title={e().detail}
              >
                {e().text}
              </p>
            )}
          </Show>

          {/* Hosting: the live ticket, a fresh invite, revoke, peers. */}
          <Show when={session().hosting}>
            <p class="share-hint">
              You're hosting — friends join with a ticket from you.
            </p>
            <Show when={ticket()}>{(t) => ticketRow(t())}</Show>
            <Show when={hint() !== ""}>
              <p class="share-hint">{hint()}</p>
            </Show>
            <div class="share-row">
              <button
                type="button"
                title="Mint a fresh join ticket — earlier ones keep working until you revoke."
                onClick={invite}
              >
                Invite a friend
              </button>
              <button
                type="button"
                class="share-revoke"
                aria-label="Revoke invites"
                title="Stop every ticket and drop every connected peer — the project is untouched."
                onClick={revoke}
              >
                Revoke invites
              </button>
            </div>
            {peerList()}
          </Show>

          {/* Joined: leave keeps the synced copy. */}
          <Show when={!session().hosting && session().joined}>
            <p class="share-hint">You're in a friend's session.</p>
            <button
              type="button"
              aria-label="Leave session"
              title="Leave the session — your synced copy of the project stays fully editable."
              onClick={leave}
            >
              Leave session
            </button>
            <p class="share-hint">
              Leaving keeps your synced copy of the project.
            </p>
            {peerList()}
          </Show>

          {/* Offline: invite (mint a ticket) or join by ticket. */}
          <Show when={!inSession()}>
            <p class="share-hint">
              Host this project or join a friend's session.
            </p>
            <button
              type="button"
              title="Start hosting and mint a join ticket to hand to a friend."
              onClick={invite}
            >
              Invite a friend
            </button>
            <Show when={ticket()}>{(t) => ticketRow(t())}</Show>
            <Show when={hint() !== ""}>
              <p class="share-hint">{hint()}</p>
            </Show>
            <div class="share-section">
              <div class="share-join-row">
                <input
                  type="text"
                  aria-label="Ticket to join"
                  placeholder="Paste a ticket (rdaw1…)"
                  title="The rdaw1… ticket your friend copied — paste the whole line."
                  value={joinDraft()}
                  onInput={(e) => {
                    setJoinDraft(e.currentTarget.value);
                    setConfirmJoin(false);
                    setError(null);
                  }}
                />
                <button
                  type="button"
                  aria-label="Join session"
                  title="Join the session this ticket belongs to — it replaces your current project."
                  onClick={startJoin}
                >
                  Join
                </button>
              </div>
              <Show when={confirmJoin()}>
                <div class="share-confirm" data-testid="join-confirm">
                  <p class="share-confirm-text">
                    Joining replaces your current project. Unsaved changes are
                    lost.
                  </p>
                  <div class="share-row">
                    <button
                      type="button"
                      title="Replace your current project and join the session."
                      onClick={join}
                    >
                      Join anyway
                    </button>
                    <button
                      type="button"
                      title="Stay in your current project."
                      onClick={() => setConfirmJoin(false)}
                    >
                      Cancel
                    </button>
                  </div>
                </div>
              </Show>
            </div>
          </Show>
        </SharePopover>
      </Show>
    </div>
  );
}

/** The popover shell: a fixed-position dialog anchored under the Share
 * button, flipped back on screen when it would overflow — the same
 * keep-visible rules ContextMenu applies. */
function SharePopover(props: {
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
    if (r.right > window.innerWidth) {
      el.style.left = `${Math.max(0, props.x - r.width)}px`;
    }
    if (r.bottom > window.innerHeight) {
      el.style.top = `${Math.max(0, props.y - r.height)}px`;
    }
  });
  onCleanup(() => props.setEl(undefined));
  return (
    <Portal>
      <div
        ref={el}
        id="share-popover"
        class="share-popover"
        data-testid="share-popover"
        role="dialog"
        aria-label="Share project"
        style={{ left: `${props.x}px`, top: `${props.y}px` }}
      >
        {props.children}
      </div>
    </Portal>
  );
}
