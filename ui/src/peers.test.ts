import { afterEach, describe, expect, it, vi } from "vitest";
import {
  bindPeers,
  displayName,
  EDIT_FLASH_MS,
  flashes,
  initials,
  inSession,
  peerColor,
  peerName,
  peers,
  pollPeers,
} from "./peers";
import { FakeTransport } from "./transport/fake";

// The store is module-level — unbinding returns it to the offline
// state every test and every unbound view relies on.
afterEach(() => bindPeers(null));

const listPeersCalls = (spy: { mock: { calls: unknown[][] } }) =>
  spy.mock.calls.filter(
    ([q]) => (q as { query?: string }).query === "list_peers",
  );

describe("peers store", () => {
  it("peers_store_polls_only_in_session", async () => {
    // Offline: one read on bind, then silence — no interval runs.
    const t = new FakeTransport();
    const spy = vi.spyOn(t, "query");
    bindPeers(t);
    await vi.waitFor(() => expect(listPeersCalls(spy)).toHaveLength(1));
    await new Promise((r) => setTimeout(r, 1200));
    expect(listPeersCalls(spy)).toHaveLength(1);
    expect(inSession()).toBe(false);
    expect(peers()).toHaveLength(0);

    // In a session the 1 s poll runs — and a peer's presence reaches
    // the rows every view shares.
    const h = new FakeTransport();
    await h.dispatch({ cmd: "create_invite", args: {} });
    const real = h.query.bind(h);
    const reply = {
      peers: [
        {
          peer: "peer-aa",
          connected: true,
          presence: {
            view: "playlist",
            target: null,
            selection: ["slot-1"],
            playing: false,
            agent_busy: true,
          },
        },
      ],
      hosting: true,
      joined: false,
      following: null,
    };
    const hspy = vi
      .spyOn(h, "query")
      .mockImplementation((q) =>
        (q as { query?: string }).query === "list_peers"
          ? Promise.resolve(reply)
          : real(q),
      );
    bindPeers(h);
    await vi.waitFor(() => expect(inSession()).toBe(true));
    expect(peers()).toHaveLength(1);
    expect(peers()[0].presence?.selection).toEqual(["slot-1"]);
    expect(peers()[0].presence?.agent_busy).toBe(true);
    await vi.waitFor(
      () => expect(listPeersCalls(hspy).length).toBeGreaterThanOrEqual(2),
      { timeout: 3000 },
    );
  });
});

describe("peer names", () => {
  /** Bind the store to a fake whose list_peers answers `reply` —
   * the rows land on the first (bind-time) read. */
  const bindWith = async (reply: {
    peers: unknown[];
    display_name?: unknown;
  }) => {
    const t = new FakeTransport();
    const real = t.query.bind(t);
    const full = { hosting: false, joined: false, following: null, ...reply };
    vi.spyOn(t, "query").mockImplementation((q) =>
      (q as { query?: string }).query === "list_peers"
        ? Promise.resolve(full)
        : real(q),
    );
    bindPeers(t);
    await vi.waitFor(() => expect(peers()).toHaveLength(reply.peers.length));
  };

  it("coerces the wire name: trims, strips bidi, drops control and >32 chars", async () => {
    await bindWith({
      peers: [
        { peer: "p1", name: "  Sam  ", connected: true },
        { peer: "p2", name: 42, connected: true },
        { peer: "p3", name: "a\nb", connected: true },
        {
          peer: "p4",
          name: `Sa${String.fromCharCode(0x202e)}m`,
          connected: true,
        },
        { peer: "p5", name: "x".repeat(33), connected: true },
        { peer: "p6", name: "y".repeat(32), connected: true },
        { peer: "p7", name: "", connected: true },
      ],
    });
    const name = (id: string) => peers().find((r) => r.peer === id)?.name;
    expect(name("p1")).toBe("Sam");
    expect(name("p2")).toBeNull();
    expect(name("p3")).toBeNull();
    // Bidi override is stripped, keeping the rest of the name.
    expect(name("p4")).toBe("Sam");
    expect(name("p5")).toBeNull();
    expect(name("p6")).toBe("y".repeat(32));
    expect(name("p7")).toBeNull();
  });

  it("peerName falls back to Guest, numbered by sorted peer id", async () => {
    await bindWith({
      peers: [
        { peer: "zzz-peer", connected: true },
        { peer: "aaa-peer", connected: true },
        { peer: "mmm-peer", name: "Kim", connected: true },
      ],
    });
    const label = (id: string) => peerName(peers().find((r) => r.peer === id)!);
    expect(label("mmm-peer")).toBe("Kim");
    // The two unnamed peers sort aaa < zzz → Guest 1, Guest 2 —
    // named peers don't take a number.
    expect(label("aaa-peer")).toBe("Guest 1");
    expect(label("zzz-peer")).toBe("Guest 2");
  });

  it("a single unnamed peer is just Guest", async () => {
    await bindWith({ peers: [{ peer: "solo", connected: true }] });
    expect(peerName(peers()[0])).toBe("Guest");
  });

  it("initials come from the display label", () => {
    expect(initials("Sam")).toBe("SA");
    expect(initials("Sam Blue")).toBe("SB");
    expect(initials("sam the man")).toBe("ST");
    expect(initials("x")).toBe("X");
    expect(initials("Guest 2")).toBe("G2");
  });

  it("display_name mirrors list_peers' own-name field", async () => {
    await bindWith({ peers: [], display_name: "Sam" });
    // peers() is empty so wait for the signal itself.
    await vi.waitFor(() => expect(displayName()).toBe("Sam"));
    await bindWith({ peers: [], display_name: null });
    await vi.waitFor(() => expect(displayName()).toBeNull());
  });
});

describe("recent_edits flashes", () => {
  interface EditRow {
    seq: number;
    peer: string | null;
    doc_peer: string;
    agent: boolean;
    entities: string[];
  }
  const row = (
    seq: number,
    entities: string[],
    extra: Partial<EditRow> = {},
  ): EditRow => ({
    seq,
    peer: "peer-aa",
    doc_peer: "7",
    agent: false,
    entities,
    ...extra,
  });

  /** Bind the store to a fake whose list_peers answers the mutable
   * `reply` — tests push recent_edits then call pollPeers(). */
  const bindWith = async (reply: Record<string, unknown>) => {
    const t = new FakeTransport();
    const real = t.query.bind(t);
    vi.spyOn(t, "query").mockImplementation((q) =>
      (q as { query?: string }).query === "list_peers"
        ? Promise.resolve(reply)
        : real(q),
    );
    bindPeers(t);
    // Wait for the bind-time read — the baseline.
    await vi.waitFor(() => expect(inSession()).toBe(true));
    return t;
  };

  const baseReply = () => ({
    peers: [{ peer: "peer-aa", name: "Sam", connected: true }],
    hosting: true,
    joined: false,
    following: null,
    recent_edits: [] as unknown[],
  });

  it("recent_edits_first_session_read_is_baseline_no_flash", async () => {
    const reply = baseReply();
    reply.recent_edits = [row(4, ["slot-1", "note-2"])];
    await bindWith(reply);
    // Rows already on the wire when the watch starts don't flash.
    await new Promise((r) => setTimeout(r, 50));
    expect(flashes().size).toBe(0);

    // A newer seq does.
    reply.recent_edits = [...reply.recent_edits, row(5, ["slot-3"])];
    pollPeers();
    await vi.waitFor(() => expect(flashes().has("slot-3")).toBe(true));
    expect(flashes().has("slot-1")).toBe(false);
  });

  it("new_rows_flash_entities_in_peer_color_with_name", async () => {
    const reply = baseReply();
    await bindWith(reply);
    reply.recent_edits = [row(1, ["slot-1", "note-2"])];
    pollPeers();
    await vi.waitFor(() => expect(flashes().size).toBe(2));
    for (const id of ["slot-1", "note-2"]) {
      const f = flashes().get(id)!;
      expect(f.label).toBe("Sam");
      expect(f.color).toBe(peerColor("peer-aa"));
      expect(f.peer).toBe("peer-aa");
    }
  });

  it("a_lower_max_seq_means_the_ring_restarted_flash_what_is_new", async () => {
    const reply = baseReply();
    await bindWith(reply);
    reply.recent_edits = [row(40, ["e-40"])];
    pollPeers();
    await vi.waitFor(() => expect(flashes().has("e-40")).toBe(true));

    // The ring restarted from 1 (a session ended): seq 1/2 are NEW.
    reply.recent_edits = [row(1, ["e-1"]), row(2, ["e-2"])];
    pollPeers();
    await vi.waitFor(() => {
      expect(flashes().has("e-1")).toBe(true);
      expect(flashes().has("e-2")).toBe(true);
    });
  });

  it("garbage_rows_are_dropped_and_fields_coerced", async () => {
    const reply = baseReply();
    await bindWith(reply);
    reply.recent_edits = [
      "junk",
      null,
      { seq: "nope", entities: ["bad-seq"] },
      {
        seq: 1,
        peer: "peer-aa",
        doc_peer: "7",
        agent: false,
        entities: "oops",
      },
      {
        seq: 2,
        peer: "peer-aa",
        doc_peer: "7",
        agent: false,
        entities: ["good-1", 42, null, "", "good-2"],
      },
      // Over the 64-entity cap: only the first 64 light.
      row(
        3,
        Array.from({ length: 70 }, (_, i) => `cap-${i}`),
      ),
    ];
    pollPeers();
    await vi.waitFor(() => expect(flashes().has("good-1")).toBe(true));
    expect(flashes().has("good-2")).toBe(true);
    expect(flashes().has("bad-seq")).toBe(false);
    expect(flashes().has("cap-63")).toBe(true);
    expect(flashes().has("cap-64")).toBe(false);
  });

  it("flashes_expire_and_a_re_edit_extends", async () => {
    vi.useFakeTimers();
    try {
      const reply = baseReply();
      const t = new FakeTransport();
      const real = t.query.bind(t);
      vi.spyOn(t, "query").mockImplementation((q) =>
        (q as { query?: string }).query === "list_peers"
          ? Promise.resolve(reply)
          : real(q),
      );
      bindPeers(t);
      await vi.waitFor(() => expect(inSession()).toBe(true));

      reply.recent_edits = [row(1, ["e-1"])];
      pollPeers();
      await vi.waitFor(() => expect(flashes().has("e-1")).toBe(true));

      // A re-edit inside the window pushes the expiry out.
      await vi.advanceTimersByTimeAsync(1000);
      reply.recent_edits = [row(1, ["e-1"]), row(2, ["e-1"])];
      pollPeers();
      await vi.waitFor(() => expect(flashes().get("e-1")!.seq).toBe(2));
      await vi.advanceTimersByTimeAsync(EDIT_FLASH_MS - 200);
      expect(flashes().has("e-1")).toBe(true);
      await vi.advanceTimersByTimeAsync(300);
      expect(flashes().has("e-1")).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });

  it("agent_edits_read_sams_agent_and_peer_null_reads_someone", async () => {
    const reply = baseReply();
    await bindWith(reply);
    reply.recent_edits = [
      row(1, ["e-agent"], { agent: true }),
      row(2, ["e-anon"], { peer: null, doc_peer: "9" }),
    ];
    pollPeers();
    await vi.waitFor(() => {
      expect(flashes().get("e-agent")?.label).toBe("Sam's agent");
      expect(flashes().get("e-anon")?.label).toBe("Someone");
    });
    expect(flashes().get("e-agent")?.color).toBe(peerColor("peer-aa"));
    expect(flashes().get("e-anon")?.color).toBe("var(--text-muted)");
    expect(flashes().get("e-anon")?.key).toBe("doc:9");
  });
});
