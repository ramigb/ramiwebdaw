import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { bindPeers, displayName, pollPeers } from "./peers";
import SharePanel from "./SharePanel";
import { FakeTransport } from "./transport/fake";

afterEach(() => {
  cleanup();
  // The peers store is module-level — drop any session a test bound.
  bindPeers(null);
  // Drop a clipboard stub a test installed.
  Object.defineProperty(navigator, "clipboard", {
    value: undefined,
    configurable: true,
  });
  vi.restoreAllMocks();
});

const openShare = async () => {
  // Regex: in a session the button's name gains "— in a session".
  fireEvent.click(screen.getByRole("button", { name: /Share project/ }));
  await screen.findByTestId("share-popover");
};

const invite = async () => {
  await openShare();
  fireEvent.click(screen.getByRole("button", { name: "Invite a friend" }));
  return (await screen.findByRole("textbox", {
    name: "Invite ticket",
  })) as HTMLInputElement;
};

const joinTicket = async (ticket: string) => {
  await openShare();
  fireEvent.input(screen.getByRole("textbox", { name: "Ticket to join" }), {
    target: { value: ticket },
  });
  fireEvent.click(screen.getByRole("button", { name: "Join session" }));
  await screen.findByTestId("join-confirm");
  fireEvent.click(screen.getByRole("button", { name: "Join anyway" }));
};

describe("SharePanel", () => {
  it("share_button_creates_invite_and_shows_ticket", async () => {
    const t = new FakeTransport();
    render(() => <SharePanel transport={t} />);
    const field = await invite();
    expect(field.value).toMatch(/^rdaw1/);
    // One line, ellipsis on overflow, full ticket in the title.
    expect(field.style.textOverflow).toBe("ellipsis");
    expect(field.title).toBe(field.value);
  });

  it("copy_button_writes_ticket_to_clipboard", async () => {
    const writeText = vi
      .fn<(text: string) => Promise<void>>()
      .mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText },
      configurable: true,
    });
    const t = new FakeTransport();
    render(() => <SharePanel transport={t} />);
    const field = await invite();
    fireEvent.click(screen.getByRole("button", { name: "Copy invite ticket" }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(field.value));
  });

  it("join_asks_confirm_before_replacing_project", async () => {
    const t = new FakeTransport();
    const dispatch = vi.spyOn(t, "dispatch");
    const joins = () =>
      dispatch.mock.calls.filter(
        ([c]) => (c as { cmd?: string }).cmd === "join",
      );
    render(() => <SharePanel transport={t} />);
    await openShare();
    fireEvent.input(screen.getByRole("textbox", { name: "Ticket to join" }), {
      target: { value: "rdaw1abc" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Join session" }));
    await screen.findByTestId("join-confirm");
    // The confirm is up; join must not have been dispatched yet.
    expect(joins()).toHaveLength(0);
    // Cancel keeps the project — confirm hides, still no join.
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.queryByTestId("join-confirm")).toBeNull();
    expect(joins()).toHaveLength(0);
    // Join again and confirm — now the command goes out with the ticket.
    fireEvent.click(screen.getByRole("button", { name: "Join session" }));
    await screen.findByTestId("join-confirm");
    fireEvent.click(screen.getByRole("button", { name: "Join anyway" }));
    await waitFor(() => expect(joins()).toHaveLength(1));
    expect((joins()[0][0] as { args: { ticket?: string } }).args.ticket).toBe(
      "rdaw1abc",
    );
  });

  it("join_error_shows_friendly_text", async () => {
    const t = new FakeTransport();
    render(() => <SharePanel transport={t} />);
    await joinTicket("not-a-ticket!!");
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("Couldn't join the session");
    // Never raw tool text: no wire code, no JSON, no quoted ids.
    expect(alert.textContent).not.toContain("invalid_ticket");
    expect(alert.textContent).not.toMatch(/[{}"]/);
  });

  it("avatars_render_from_list_peers", async () => {
    const t = new FakeTransport();
    const real = t.query.bind(t);
    const reply = {
      peers: [
        { peer: "aa-first", connected: true },
        { peer: "bb-second", connected: false },
      ],
      hosting: true,
      joined: false,
    };
    vi.spyOn(t, "query").mockImplementation((q) =>
      (q as { query?: string }).query === "list_peers"
        ? Promise.resolve(reply)
        : real(q),
    );
    render(() => <SharePanel transport={t} />);
    await waitFor(() =>
      expect(screen.getAllByTestId("peer-avatar")).toHaveLength(2),
    );
    // Unnamed peers label as numbered Guests (sorted peer-id order:
    // aa-first → Guest 1, bb-second → Guest 2); a still-handshaking
    // peer gets the "connecting…" title suffix.
    expect(screen.getByTitle("Guest 2 (connecting…)")).toBeDefined();
    expect(screen.getByTitle("Guest 1")).toBeDefined();
    // Six peers collapse to four avatars plus a "+2" chip.
    reply.peers = Array.from({ length: 6 }, (_, i) => ({
      peer: `peer-${i}`,
      connected: true,
    }));
    await waitFor(
      () => expect(screen.getAllByTestId("peer-avatar")).toHaveLength(4),
      { timeout: 3000 },
    );
    expect(screen.getByTestId("peer-more").textContent).toBe("+2");
  });

  it("avatar_shows_agent_label_when_agent_busy", async () => {
    const t = new FakeTransport();
    const real = t.query.bind(t);
    const reply = {
      peers: [
        {
          peer: "aa-busy",
          connected: true,
          presence: {
            view: "playlist",
            target: null,
            selection: [],
            playing: false,
            agent_busy: true,
          },
        },
        { peer: "bb-idle", connected: true, presence: null },
      ],
      hosting: true,
      joined: false,
      following: null,
    };
    vi.spyOn(t, "query").mockImplementation((q) =>
      (q as { query?: string }).query === "list_peers"
        ? Promise.resolve(reply)
        : real(q),
    );
    render(() => <SharePanel transport={t} />);
    const label = await screen.findByTestId("peer-agent");
    // aa-busy is the first unnamed peer in sort order → "Guest 1".
    expect(label.textContent).toContain("Guest 1's agent");
    // The idle peer gets no label.
    expect(screen.getAllByTestId("peer-agent")).toHaveLength(1);
  });

  it("follow_button_dispatches_follow_peer_with_the_peer_id", async () => {
    const t = new FakeTransport();
    // Really host on the fake — its follow_peer session guard reads
    // its own flags, not the mocked list_peers reply.
    await t.dispatch({ cmd: "create_invite", args: {} });
    const real = t.query.bind(t);
    const reply = {
      peers: [
        { peer: "aa-first", connected: true },
        { peer: "bb-second", connected: false },
      ],
      hosting: true,
      joined: false,
      following: null as string | null,
    };
    vi.spyOn(t, "query").mockImplementation((q) =>
      (q as { query?: string }).query === "list_peers"
        ? Promise.resolve(reply)
        : real(q),
    );
    const dispatch = vi.spyOn(t, "dispatch");
    render(() => <SharePanel transport={t} />);
    await openShare();
    // A still-handshaking peer can't be followed — its row has no button.
    expect(
      screen.queryByRole("button", { name: "Follow Guest 2's view" }),
    ).toBeNull();
    const btn = await screen.findByRole("button", {
      name: "Follow Guest 1's view",
    });
    expect(btn.getAttribute("aria-pressed")).toBe("false");
    fireEvent.click(btn);
    await waitFor(() =>
      expect(dispatch).toHaveBeenCalledWith({
        cmd: "follow_peer",
        args: { peer: "aa-first" },
      }),
    );
    // The fake has no wire, so the core-side refusal lands in the hint
    // path — friendly text, never the raw message.
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("Couldn't follow their view");
    expect(alert.textContent).not.toMatch(/[{}"]/);
  });

  it("followed_peer_button_is_pressed_and_unfollows", async () => {
    const t = new FakeTransport();
    await t.dispatch({ cmd: "create_invite", args: {} });
    const real = t.query.bind(t);
    const reply = {
      peers: [{ peer: "aa-first", connected: true }],
      hosting: true,
      joined: false,
      following: "aa-first" as string | null,
    };
    vi.spyOn(t, "query").mockImplementation((q) =>
      (q as { query?: string }).query === "list_peers"
        ? Promise.resolve(reply)
        : real(q),
    );
    const dispatch = vi.spyOn(t, "dispatch");
    render(() => <SharePanel transport={t} />);
    await openShare();
    const btn = await screen.findByRole("button", {
      name: "Follow Guest's view",
    });
    // Pressed is the store's `following` — straight from list_peers.
    expect(btn.getAttribute("aria-pressed")).toBe("true");
    expect(btn.textContent).toContain("Following");
    fireEvent.click(btn);
    await waitFor(() =>
      expect(dispatch).toHaveBeenCalledWith({
        cmd: "follow_peer",
        args: { peer: null },
      }),
    );
    // When the next list_peers reports following:null it un-presses.
    reply.following = null;
    pollPeers();
    await waitFor(() => expect(btn.getAttribute("aria-pressed")).toBe("false"));
    expect(btn.textContent?.trim()).toBe("Follow");
  });

  it("leave_session_returns_to_offline_view", async () => {
    const t = new FakeTransport();
    render(() => <SharePanel transport={t} />);
    await joinTicket("rdaw1abc");
    const leaveBtn = await screen.findByRole("button", {
      name: "Leave session",
    });
    fireEvent.click(leaveBtn);
    // Back to the offline view: invite + join offered again.
    await screen.findByRole("button", { name: "Invite a friend" });
    await screen.findByRole("textbox", { name: "Ticket to join" });
  });

  it("revoke_invites_kills_old_tickets_and_offers_fresh_invite", async () => {
    const t = new FakeTransport();
    render(() => <SharePanel transport={t} />);
    await invite();
    fireEvent.click(screen.getByRole("button", { name: "Revoke invites" }));
    // The dead ticket leaves the field. Still hosting, so the way to a
    // fresh invite is Stop hosting → Invite a friend — no dead end.
    await waitFor(() =>
      expect(
        screen.queryByRole("textbox", { name: "Invite ticket" }),
      ).toBeNull(),
    );
    await screen.findByText(/stopped working/);
    expect(
      screen.queryByRole("button", { name: "Invite a friend" }),
    ).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Stop hosting" }));
    fireEvent.click(
      await screen.findByRole("button", { name: "Invite a friend" }),
    );
    const field = (await screen.findByRole("textbox", {
      name: "Invite ticket",
    })) as HTMLInputElement;
    expect(field.value).toMatch(/^rdaw1/);
  });

  it("idle_popover_offers_one_invite_and_no_live_dot", async () => {
    const t = new FakeTransport();
    render(() => <SharePanel transport={t} />);
    expect(screen.queryByTestId("share-live")).toBeNull();
    await openShare();
    // Strict-mode safe: exactly one invite action, no Stop hosting.
    expect(
      screen.getAllByRole("button", { name: "Invite a friend" }),
    ).toHaveLength(1);
    expect(screen.queryByRole("button", { name: "Stop hosting" })).toBeNull();
  });

  it("hosting_shows_live_dot_and_stop_hosting_instead_of_invite", async () => {
    const t = new FakeTransport();
    await t.dispatch({ cmd: "create_invite", args: {} });
    render(() => <SharePanel transport={t} />);
    // In a session the Share button carries the live dot and says so.
    await screen.findByTestId("share-live");
    const shareBtn = screen.getByRole("button", { name: /Share project/ });
    expect(shareBtn.getAttribute("aria-label")).toContain("in a session");
    expect(shareBtn.getAttribute("title")).toContain("in a session");
    await openShare();
    await screen.findByRole("button", { name: "Stop hosting" });
    // Hosting minted the ticket already — no second invite button.
    expect(
      screen.queryByRole("button", { name: "Invite a friend" }),
    ).toBeNull();
  });

  it("stop_hosting_dispatches_leave", async () => {
    const t = new FakeTransport();
    await t.dispatch({ cmd: "create_invite", args: {} });
    const dispatch = vi.spyOn(t, "dispatch");
    render(() => <SharePanel transport={t} />);
    await screen.findByTestId("share-live");
    await openShare();
    fireEvent.click(
      await screen.findByRole("button", { name: "Stop hosting" }),
    );
    await waitFor(() =>
      expect(dispatch).toHaveBeenCalledWith({ cmd: "leave", args: {} }),
    );
    // The session ends: the dot goes out and the offline invite returns.
    await screen.findByRole("button", { name: "Invite a friend" });
    await waitFor(() => expect(screen.queryByTestId("share-live")).toBeNull());
  });

  it("popover_closes_on_escape_and_outside_press", async () => {
    const t = new FakeTransport();
    render(() => <SharePanel transport={t} />);
    await openShare();
    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() =>
      expect(screen.queryByTestId("share-popover")).toBeNull(),
    );
    await openShare();
    fireEvent.mouseDown(document.body);
    await waitFor(() =>
      expect(screen.queryByTestId("share-popover")).toBeNull(),
    );
  });

  const nameCalls = (spy: { mock: { calls: unknown[][] } }) =>
    spy.mock.calls.filter(
      ([c]) => (c as { cmd?: string }).cmd === "set_display_name",
    );

  const nameField = () =>
    screen.getByRole("textbox", { name: "Your name" }) as HTMLInputElement;

  it("name_field_saves_on_enter_and_shows_the_saved_value", async () => {
    const t = new FakeTransport();
    const dispatch = vi.spyOn(t, "dispatch");
    render(() => <SharePanel transport={t} />);
    await openShare();
    const field = nameField();
    fireEvent.input(field, { target: { value: " Sam " } });
    fireEvent.keyDown(field, { key: "Enter" });
    await waitFor(() => expect(nameCalls(dispatch)).toHaveLength(1));
    // The trimmed draft goes out on the wire.
    expect(nameCalls(dispatch)[0][0]).toEqual({
      cmd: "set_display_name",
      args: { name: "Sam" },
    });
    // The saved value (read back through list_peers) stays shown.
    await waitFor(() => expect(field.value).toBe("Sam"));
  });

  it("name_field_saves_on_blur_and_retyping_the_same_name_dispatches_nothing", async () => {
    const t = new FakeTransport();
    const dispatch = vi.spyOn(t, "dispatch");
    render(() => <SharePanel transport={t} />);
    await openShare();
    const field = nameField();
    // Blurring an untouched field sends nothing.
    fireEvent.blur(field);
    await Promise.resolve();
    expect(nameCalls(dispatch)).toHaveLength(0);
    fireEvent.input(field, { target: { value: "Sam" } });
    fireEvent.blur(field);
    await waitFor(() => expect(nameCalls(dispatch)).toHaveLength(1));
    // The save round-trips through list_peers before the next blur.
    await waitFor(() => expect(displayName()).toBe("Sam"));
    // The same value again — no second dispatch.
    fireEvent.blur(field);
    await Promise.resolve();
    expect(nameCalls(dispatch)).toHaveLength(1);
  });

  it("name_field_rejection_shows_a_friendly_error_and_keeps_the_draft", async () => {
    const t = new FakeTransport();
    render(() => <SharePanel transport={t} />);
    await openShare();
    const field = nameField();
    // 33 chars — over the limit (jsdom strips newlines on set, so a
    // control-char name can't be exercised through the field).
    const tooLong = "x".repeat(33);
    fireEvent.input(field, { target: { value: tooLong } });
    fireEvent.keyDown(field, { key: "Enter" });
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("Couldn't save your name");
    expect(alert.textContent).not.toMatch(/[{}"]/);
    expect(field.value).toBe(tooLong);
  });

  it("name_field_escape_restores_the_saved_name_without_closing", async () => {
    const t = new FakeTransport();
    render(() => <SharePanel transport={t} />);
    await openShare();
    const field = nameField();
    fireEvent.input(field, { target: { value: "Sam" } });
    fireEvent.keyDown(field, { key: "Enter" });
    await waitFor(() => expect(displayName()).toBe("Sam"));
    fireEvent.input(field, { target: { value: "Other" } });
    fireEvent.keyDown(field, { key: "Escape" });
    // The draft rolls back to the saved name and nothing closes.
    expect(field.value).toBe("Sam");
    expect(screen.getByTestId("share-popover")).toBeDefined();
  });

  it("peer_labels_show_names_and_never_the_node_id", async () => {
    const t = new FakeTransport();
    await t.dispatch({ cmd: "create_invite", args: {} });
    const hexA = "a".repeat(64);
    const hexB = "b".repeat(64);
    const real = t.query.bind(t);
    const reply = {
      peers: [
        { peer: hexA, name: "Sam", connected: true },
        { peer: hexB, connected: true },
      ],
      hosting: true,
      joined: false,
      following: null,
    };
    vi.spyOn(t, "query").mockImplementation((q) =>
      (q as { query?: string }).query === "list_peers"
        ? Promise.resolve(reply)
        : real(q),
    );
    render(() => <SharePanel transport={t} />);
    await waitFor(() =>
      expect(screen.getAllByTestId("peer-avatar")).toHaveLength(2),
    );
    // The strip: initials + name titles, never the hex id.
    expect(screen.getByTitle("Sam")).toBeDefined();
    await openShare();
    const pop = screen.getByTestId("share-popover");
    const rows = screen.getAllByTestId("peer-row");
    expect(rows[0].textContent).toContain("Sam");
    // Sole unnamed peer → "Guest"; the named one keeps its name.
    expect(rows[1].textContent).toContain("Guest");
    // The id lives only on data-peer attributes — never in text.
    expect(pop.textContent).not.toContain(hexA);
    expect(pop.textContent).not.toContain(hexB);
    expect(rows[0].getAttribute("data-peer")).toBe(hexA);
    // The name field rides every session state, hosting included.
    expect(nameField()).toBeDefined();
  });
});
