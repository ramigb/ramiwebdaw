#!/usr/bin/env node
// M1 Windows-check aid: drive a running `rdaw-headless --ws` over the
// command wire to build a 1-bar 4-on-the-floor kick loop and play it.
// The engine lives in the server, so playback continues after the
// socket closes — stop the server to stop the sound.
//
// Usage: node scripts/kick-loop.mjs [ws-url]   (default ws://127.0.0.1:8765)
import { pathToFileURL } from "node:url";

const TIMEOUT_MS = 5000;
// PPQ 960, 4/4: 1 bar = 3840 ticks, quarter note = 960, 16th = 240.
const BAR = 3840;
const KICKS = [0, 960, 1920, 2880];

function deadServer(url) {
  return `is rdaw-headless --ws running at ${url}?`;
}

// Open a WebSocket and return a request/reply client. Replies are
// matched by id; `{"event":"project_changed"}` pushes are skipped.
export async function connect(url) {
  const ws = new WebSocket(url);
  await new Promise((resolve, reject) => {
    const timer = setTimeout(
      () => reject(new Error(`no connection within ${TIMEOUT_MS}ms — ${deadServer(url)}`)),
      TIMEOUT_MS,
    );
    ws.addEventListener(
      "open",
      () => {
        clearTimeout(timer);
        resolve();
      },
      { once: true },
    );
    ws.addEventListener(
      "error",
      () => {
        clearTimeout(timer);
        reject(new Error(`websocket connect failed — ${deadServer(url)}`));
      },
      { once: true },
    );
  });

  const pending = new Map();
  let nextId = 0;
  ws.addEventListener("message", (ev) => {
    if (typeof ev.data !== "string") return;
    let msg;
    try {
      msg = JSON.parse(ev.data);
    } catch {
      return;
    }
    const resolve = pending.get(msg.id);
    if (resolve) {
      pending.delete(msg.id);
      resolve(msg);
    }
  });
  ws.addEventListener("close", () => {
    for (const [id, resolve] of pending) {
      resolve({ __closed: true });
      pending.delete(id);
    }
  });

  function request(kind, name, args) {
    const id = nextId++;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        pending.delete(id);
        reject(new Error(`'${name}' got no reply within ${TIMEOUT_MS}ms — ${deadServer(url)}`));
      }, TIMEOUT_MS);
      pending.set(id, (msg) => {
        clearTimeout(timer);
        if (msg.__closed) {
          reject(new Error(`server closed the connection during '${name}'`));
        } else if (msg.ok !== true) {
          const text = typeof msg.error === "string" ? msg.error : JSON.stringify(msg.error);
          reject(new Error(`'${name}' failed: ${text}`));
        } else {
          resolve(msg.value);
        }
      });
      ws.send(JSON.stringify({ id, [kind]: name, args }));
    });
  }

  return {
    cmd: (name, args = {}) => request("cmd", name, args),
    query: (name, args = {}) => request("query", name, args),
    close() {
      ws.close();
      return new Promise((resolve) => {
        ws.addEventListener("close", resolve, { once: true });
        setTimeout(resolve, 1000);
      });
    },
  };
}

// Build and start the kick loop. Returns {track_id, pattern_id, clip_id}.
export async function kickLoop(url = "ws://127.0.0.1:8765") {
  const client = await connect(url);
  try {
    await client.cmd("set_tempo", { bpm: 120 });
    console.log("tempo 120");
    const { track_id } = await client.cmd("add_track", { kind: "instrument" });
    console.log(`track ${track_id}`);

    const { pattern_id } = await client.cmd("create_pattern", {
      track: track_id,
      length_ticks: BAR,
    });
    console.log(`pattern ${pattern_id} (1 bar)`);

    await client.cmd("add_notes", {
      pattern: pattern_id,
      notes: KICKS.map((start) => ({ key: 36, start, len: 240, vel: 0.9 })),
    });
    console.log("4 kicks on the beats (key 36)");

    const { clip_id } = await client.cmd("add_pattern_clip", {
      track: track_id,
      pattern: pattern_id,
      start: 0,
    });
    console.log(`clip ${clip_id} at tick 0`);

    await client.cmd("set_loop", { start: 0, end: BAR });
    console.log("loop 0–3840 (1 bar)");

    await client.cmd("play", {});
    console.log("play");

    return { track_id, pattern_id, clip_id };
  } finally {
    await client.close();
  }
}

const invoked = process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href;
if (invoked) {
  try {
    await kickLoop(process.argv[2] ?? "ws://127.0.0.1:8765");
    console.log("kick loop playing — Ctrl+C the server to stop");
  } catch (err) {
    console.error(err.message);
    process.exit(1);
  }
}
