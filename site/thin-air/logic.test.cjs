// Run: node site/thin-air/logic.test.cjs
const assert = require("node:assert");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
vm.runInThisContext(fs.readFileSync(path.join(__dirname, "logic.js"), "utf8"));
const { INSTRUMENTS, makeOrder, clipFor, score } = globalThis.ThinAir;

// Deterministic rand: order follows it.
const seq = (vals) => { let i = 0; return () => vals[i++ % vals.length]; };
assert.deepStrictEqual(makeOrder(seq([0.1, 0.9, 0.4])), { clarinet: "A", violin: "B", guitar: "A" });

// Both slots occur over many visitors (random order per visitor).
let seen = new Set();
for (let i = 0; i < 200; i++) seen.add(makeOrder(Math.random).clarinet);
assert.deepStrictEqual([...seen].sort(), ["A", "B"]);

// The two slots of an instrument are always one agent and one flat clip.
const order = { clarinet: "B", violin: "A", guitar: "B" };
for (const inst of INSTRUMENTS) {
  const a = clipFor(inst, order, "A"), b = clipFor(inst, order, "B");
  assert.notStrictEqual(a, b);
  assert.ok([a, b].some((f) => f.endsWith("_agent.mp3")) && [a, b].some((f) => f.endsWith("_flat.mp3")));
}
assert.strictEqual(clipFor(INSTRUMENTS[0], order, "B"), "balkan_clarinet_agent.mp3");

// Scoring counts picks of the agent slot.
assert.strictEqual(score(order, { clarinet: "B", violin: "A", guitar: "B" }), 3);
assert.strictEqual(score(order, { clarinet: "A", violin: "A", guitar: "A" }), 1);
assert.strictEqual(score(order, {}), 0);
console.log("thin-air logic: ok");
