/**
 * The transport-bar share cluster: while a multiplayer session runs it
 * shows the connected peers as round avatars, then the "Share" button —
 * carrying a small live dot while a session is up — that opens a
 * popover right-anchored under it. The popover renders through a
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
import { Bot, Copy, Eye, Users } from "lucide-solid";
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
import {
  bindPeers,
  initials,
  peerColor,
  peers,
  pollPeers,
  session,
  type PeerRow,
} from "./peers";
import type { Command, Transport } from "./transport";
import { uiError, type UiError } from "./uiError";

export default function SharePanel(props: { transport: Transport }) {
  const [open, setOpen] = createSignal(false);
  const [pos, setPos] = createSignal({ right: 0, y: 0 });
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

  // The peer rows, session flags and the 1 s poll live in the shared
  // peers store (./peers) — the Playlist and the Piano roll read the
  // same presence this strip renders. Binding takes the first read;
  // the store re-polls once a second while a session runs.
  onMount(() => bindPeers(props.transport));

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
      setHint(
        "Old tickets stopped working — stop hosting and invite again for a fresh one.",
      );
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

  /** `follow_peer` — the peer row's toggle: pressed means `list_peers →
   * following` already names this peer, so the click unfollows. */
  const toggleFollow = (p: PeerRow) => {
    const stop = session().following === p.peer;
    run(
      { cmd: "follow_peer", args: { peer: stop ? null : p.peer } },
      stop ? "stop following their view" : "follow their view",
    );
  };

  const toggle = () => {
    if (open()) {
      setOpen(false);
      return;
    }
    const r = buttonEl?.getBoundingClientRect();
    setPos({ right: r?.right ?? 0, y: (r?.bottom ?? 0) + 4 });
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
    // Page and panel scrolls close the menu — but a scroll INSIDE the
    // popover doesn't: pasting a long ticket scrolls the join field's
    // text, and that must not close the popover mid-gesture.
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

  /** The minted ticket as a read-only field plus its Copy button —
   * shared by the hosting view and the just-invited offline view. */
  const ticketRow = (t: string) => (
    <div class="share-ticket-row">
      <input
        ref={ticketEl}
        type="text"
        readOnly
        aria-label="Invite ticket"
        title={t}
        value={t}
        style={{ overflow: "hidden", "text-overflow": "ellipsis" }}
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
            <Show when={p.presence?.agent_busy === true}>
              <span
                class="share-peer-state"
                title={`${p.peer}'s agent is editing the project.`}
              >
                <Bot style={{ display: "inline", "vertical-align": "-2px" }} />{" "}
                {initials(p.peer)}'s agent
              </span>
            </Show>
            <Show when={!p.connected}>
              <span class="share-peer-state">connecting…</span>
            </Show>
            <Show when={p.connected}>
              <button
                type="button"
                class="share-follow"
                data-testid="peer-follow"
                aria-pressed={session().following === p.peer}
                aria-label={`Follow ${initials(p.peer)}'s view`}
                title="Your view follows theirs: you see what they look at. Click again to stop."
                onClick={() => toggleFollow(p)}
              >
                <Eye />
                {session().following === p.peer ? "Following" : "Follow"}
              </button>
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
              <>
                <span
                  class="share-peer"
                  data-testid="peer-avatar"
                  style={{ background: peerColor(p.peer) }}
                  title={p.connected ? p.peer : `${p.peer} (connecting…)`}
                >
                  {initials(p.peer)}
                </span>
                <Show when={p.presence?.agent_busy === true}>
                  <span
                    class="share-peer-agent"
                    data-testid="peer-agent"
                    title={`${p.peer}'s agent is editing the project.`}
                    style={{
                      display: "inline-flex",
                      "align-items": "center",
                      gap: "2px",
                      color: "var(--text-muted)",
                      "font-size": "var(--text-xs)",
                      "white-space": "nowrap",
                    }}
                  >
                    <Bot />
                    {initials(p.peer)}'s agent
                  </span>
                </Show>
              </>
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
        aria-label={
          inSession() ? "Share project — in a session" : "Share project"
        }
        aria-expanded={open()}
        aria-controls="share-popover"
        title={
          inSession()
            ? "Share — in a session. The popover offers leaving it."
            : "Share this project: invite a friend or join their session."
        }
        onClick={toggle}
      >
        <Users />
        Share
        <Show when={inSession()}>
          <span
            data-testid="share-live"
            aria-hidden="true"
            style={{
              width: "8px",
              height: "8px",
              flex: "none",
              "border-radius": "50%",
              background: "var(--accent)",
            }}
          />
        </Show>
      </button>
      <Show when={open()}>
        <SharePopover
          right={pos().right}
          y={pos().y}
          setEl={(el) => (popEl = el)}
        >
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

          {/* Hosting: the live ticket, stop hosting, revoke, peers. */}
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
                aria-label="Stop hosting"
                title="Stop hosting — friends keep their synced copy of the project."
                onClick={leave}
              >
                Stop hosting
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

/** The popover shell: a fixed-position dialog whose right edge anchors
 * to the Share button's right edge, clamped back on screen with an 8 px
 * margin and flipped above the button when it would overflow the
 * bottom — the same keep-visible rules ContextMenu applies. */
function SharePopover(props: {
  right: number;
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
    el.style.right = "auto";
    if (r.bottom > window.innerHeight - 8) {
      el.style.top = `${Math.max(8, props.y - r.height - 8)}px`;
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
        style={{
          right: `${window.innerWidth - props.right}px`,
          top: `${props.y}px`,
        }}
      >
        {props.children}
      </div>
    </Portal>
  );
}
