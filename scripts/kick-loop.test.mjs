// `node --test scripts/kick-loop.test.mjs` — spawns a real
// `target/debug/rdaw-headless --ws` on an ephemeral port, runs the
// kick-loop script against it, then verifies the pattern and transport
// on a fresh connection. Build the binary first:
//   cargo build -p rdaw-headless
import { after, test } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { createInterface } from "node:readline";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { connect, kickLoop } from "./kick-loop.mjs";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const candidates = [
  join(root, "target", "debug", "rdaw-headless"),
  join(root, "target", "debug", "rdaw-headless.exe"),
];
const bin = candidates.find((p) => existsSync(p));

const child = bin
  ? spawn(bin, ["--ws", "127.0.0.1:0"], { stdio: ["ignore", "pipe", "inherit"] })
  : null;
after(() => {
  if (child) child.kill("SIGKILL");
});

function waitListening(proc) {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(
      () => reject(new Error("rdaw-headless never printed a 'listening ws://' line")),
      15000,
    );
    proc.on("exit", (code) => {
      clearTimeout(timer);
      reject(new Error(`rdaw-headless exited (${code}) before listening`));
    });
    createInterface({ input: proc.stdout }).on("line", (line) => {
      const m = line.match(/^listening (ws:\/\/\S+)/);
      if (m) {
        clearTimeout(timer);
        resolve(m[1]);
      }
    });
  });
}

test(
  "kick-loop.mjs builds and plays a 1-bar 4-on-the-floor loop",
  { timeout: 30000 },
  async () => {
    assert.ok(bin, "missing target/debug/rdaw-headless — run cargo build -p rdaw-headless");

    const url = await waitListening(child);
    const { track_id, pattern_id, clip_id } = await kickLoop(url);
    assert.ok(track_id, "add_track returned a track_id");
    assert.ok(pattern_id, "create_pattern returned a pattern_id");
    assert.ok(clip_id, "add_pattern_clip returned a clip_id");

    // Fresh connection: the project + engine live in the server.
    const client = await connect(url);
    try {
      const { pattern } = await client.query("get_pattern", { pattern: pattern_id });
      assert.equal(pattern.notes.length, 4, `pattern has 4 notes: ${JSON.stringify(pattern)}`);
      assert.deepEqual(
        pattern.notes.map((n) => n.start).sort((a, b) => a - b),
        [0, 960, 1920, 2880],
        "kicks land on the four beats",
      );
      assert.ok(
        pattern.notes.every((n) => n.key === 36),
        "every note is the GM kick",
      );

      const transport = await client.query("get_transport", {});
      assert.equal(transport.playing, true, `still playing after disconnect: ${JSON.stringify(transport)}`);
      assert.deepEqual(
        transport.loop_region,
        { start: 0, end: 3840 },
        `loop region is one bar: ${JSON.stringify(transport)}`,
      );
    } finally {
      await client.close();
    }
  },
);
