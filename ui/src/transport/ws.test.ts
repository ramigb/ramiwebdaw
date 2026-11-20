import { describe, expect, it } from "vitest";
import { defaultWsUrl, WsTransport, type WebSocketLike } from "./ws";
import { TransportError } from "./transport";

const CONNECTING = 0;
const OPEN = 1;
const CLOSED = 3;

/** A scriptable stand-in for the DOM WebSocket. */
class FakeWebSocket implements WebSocketLike {
  static instances: FakeWebSocket[] = [];
  readonly sent: string[] = [];
  readyState = CONNECTING;
  onopen: WebSocketLike["onopen"] = null;
  onmessage: WebSocketLike["onmessage"] = null;
  onclose: WebSocketLike["onclose"] = null;
  onerror: WebSocketLike["onerror"] = null;

  constructor(readonly url: string) {
    FakeWebSocket.instances.push(this);
  }

  send(data: string) {
    this.sent.push(data);
  }
  close() {
    this.readyState = CLOSED;
    this.onclose?.({});
  }

  // Test helpers: the "network" side.
  open() {
    this.readyState = OPEN;
    this.onopen?.({});
  }
  receive(frame: unknown) {
    this.onmessage?.({
      data: typeof frame === "string" ? frame : JSON.stringify(frame),
    });
  }

  static last(): FakeWebSocket {
    const ws = this.instances.at(-1);
    if (!ws) throw new Error("no WebSocket created");
    return ws;
  }
}

// The socket is lazy: it is created on the first send or onChange subscribe.
const make = (url = "ws://test:1") =>
  new WsTransport(url, (u) => new FakeWebSocket(u));

describe("WsTransport", () => {
  it("queues sends until the socket opens, then flushes them", async () => {
    const t = make();
    const p = t.dispatch({ cmd: "set_tempo", args: { bpm: 120 } });

    const ws = FakeWebSocket.last();
    expect(ws.url).toBe("ws://test:1");
    expect(ws.sent).toEqual([]);

    ws.open();
    expect(ws.sent).toEqual([
      JSON.stringify({ id: 1, cmd: "set_tempo", args: { bpm: 120 } }),
    ]);

    ws.receive({ id: 1, ok: true, value: { tempo_bpm: 120 }, changed: true });
    await expect(p).resolves.toEqual({
      ok: true,
      value: { tempo_bpm: 120 },
      changed: true,
    });
  });

  it("matches replies to requests by id, even out of order", async () => {
    const t = make();
    const a = t.dispatch({ cmd: "undo", args: {} }); // creates the socket, queued
    const ws = FakeWebSocket.last();
    ws.open();

    const b = t.query({ query: "get_context", args: {} });
    expect(ws.sent.map((f) => JSON.parse(f))).toEqual([
      { id: 1, cmd: "undo", args: {} },
      { id: 2, query: "get_context", args: {} },
    ]);

    ws.receive({ id: 2, ok: true, value: { can_undo: true }, changed: false });
    ws.receive({ id: 1, ok: true, value: { undone: true }, changed: true });

    await expect(a).resolves.toEqual({
      ok: true,
      value: { undone: true },
      changed: true,
    });
    await expect(b).resolves.toEqual({ can_undo: true });
  });

  it("fires onChange on a project_changed push and ignores foreign frames", () => {
    const t = make();
    let fired = 0;
    t.onChange(() => fired++); // creates the socket
    const ws = FakeWebSocket.last();
    ws.open();

    ws.receive({ event: "project_changed" });
    ws.receive({ event: "project_changed" });
    expect(fired).toBe(2);

    // Replies with no pending id and malformed frames are dropped quietly.
    ws.receive({
      id: null,
      ok: false,
      error: { code: "bad_json", message: "nope" },
    });
    ws.receive("not json at all");
    ws.receive(42);
    expect(fired).toBe(2);
  });

  it("resolves dispatch with the error reply and rejects query with it", async () => {
    const t = make();
    const bad = t.dispatch({ cmd: "set_tempo", args: { bpm: 500 } });
    const ws = FakeWebSocket.last();
    ws.open();
    ws.receive({
      id: 1,
      ok: false,
      error: {
        code: "invalid_args",
        message: "bpm must be between 40 and 300",
      },
    });
    await expect(bad).resolves.toEqual({
      ok: false,
      error: {
        code: "invalid_args",
        message: "bpm must be between 40 and 300",
      },
    });

    const q = t.query({ query: "get_context", args: {} });
    ws.receive({
      id: 2,
      ok: false,
      error: { code: "boom", message: "query blew up" },
    });
    await expect(q).rejects.toBeInstanceOf(TransportError);
    await expect(q).rejects.toMatchObject({
      code: "boom",
      message: "query blew up",
    });
  });

  it("adds top-level origin only for agent dispatches", () => {
    const t = make();
    void t.dispatch({ cmd: "set_tempo", args: { bpm: 90 } });
    void t.dispatch(
      { cmd: "set_tempo", args: { bpm: 92 } },
      { origin: "agent" },
    );
    void t.dispatch(
      { cmd: "set_tempo", args: { bpm: 93 } },
      { origin: "user" },
    );
    const ws = FakeWebSocket.last();
    ws.open();
    expect(ws.sent.map((f) => JSON.parse(f))).toEqual([
      { id: 1, cmd: "set_tempo", args: { bpm: 90 } },
      { id: 2, cmd: "set_tempo", args: { bpm: 92 }, origin: "agent" },
      { id: 3, cmd: "set_tempo", args: { bpm: 93 } },
    ]);
  });

  it("rejects in-flight requests when the socket closes", async () => {
    const t = make();
    const p = t.query({ query: "get_context", args: {} });
    const ws = FakeWebSocket.last();
    ws.open();
    ws.close();
    await expect(p).rejects.toThrow("closed");
  });
});

describe("defaultWsUrl", () => {
  it("prefers the ?ws= query param, adding ws:// when missing", () => {
    window.history.pushState({}, "", "/?ws=127.0.0.1:9999");
    expect(defaultWsUrl()).toBe("ws://127.0.0.1:9999");
    window.history.pushState({}, "", "/?ws=wss://example.test/socket");
    expect(defaultWsUrl()).toBe("wss://example.test/socket");
    window.history.pushState({}, "", "/");
    expect(defaultWsUrl()).toBe("ws://127.0.0.1:8765");
  });
});
