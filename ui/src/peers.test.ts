import { afterEach, describe, expect, it, vi } from "vitest";
import { bindPeers, inSession, peers } from "./peers";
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
