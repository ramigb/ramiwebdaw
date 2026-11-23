#!/usr/bin/env node
/**
 * Agent-vs-headless turn checks (M3-9): drives the real agent loop
 * (ui/src/agent/loop.ts `runTurn`) with the scripted provider over a real
 * `rdaw-headless --ws` via WsTransport, and proves every turn — finished
 * or stopped mid-flight — lands as exactly ONE undo step, plus that the
 * scripted hero-3-part-1 plan passes its eval checks. The
 * fake_matches_headless case also replays one fixed command/query list
 * on FakeTransport and the real headless and compares every reply, so
 * the fake the vitest stories run against cannot drift from the core.
 *
 *   node evals/turns.mjs        (from ui/: `node ../evals/turns.mjs`)
 *
 * Prints one PASS/FAIL line per case and exits 0 only when every case
 * passes. No real provider, no network, no RDAW_EVAL_OK — the scripted
 * model replays fixed plans. Always kills headless and closes the Vite
 * loader on the way out.
 */
import { mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { readFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import {
  connectWs,
  evalsDir,
  killHeadless,
  startHeadless,
  startLoader,
  systemPath,
} from "./lib.mjs";

const obj = (v) => (typeof v === "object" && v !== null ? v : {});

/** Structural equality for the JSON-shaped project snapshot. */
const deepEqual = (a, b) => {
  if (a === b) return true;
  if (a === null || b === null || typeof a !== typeof b) return false;
  if (Array.isArray(a) || Array.isArray(b)) {
    return (
      Array.isArray(a) &&
      Array.isArray(b) &&
      a.length === b.length &&
      a.every((x, i) => deepEqual(x, b[i]))
    );
  }
  if (typeof a === "object") {
    const ka = Object.keys(a);
    const kb = Object.keys(b);
    return (
      ka.length === kb.length &&
      ka.every((k) => Object.hasOwn(b, k) && deepEqual(a[k], b[k]))
    );
  }
  return false;
};

/** end_tx (a stale open tx is fine to fail) + new_project: a clean slate. */
const resetProject = async (transport) => {
  await transport.dispatch({ cmd: "end_tx", args: {} }).catch(() => undefined);
  const r = await transport.dispatch({ cmd: "new_project", args: {} });
  if (!r.ok) throw new Error(`new_project failed: ${r.error.message}`);
};

/** `undo_history` reduced to what the cases need. */
const undoState = async (transport) => {
  const h = obj(
    await transport.query({ query: "undo_history", args: { limit: 200 } }),
  );
  const undo = Array.isArray(h.undo) ? h.undo : [];
  return {
    canUndo: h.can_undo === true,
    labels: undo.map((e) => obj(e).label),
  };
};

const projectSnapshot = async (transport) =>
  obj(
    obj(await transport.query({ query: "get_context", args: { full: true } }))
      .project,
  );

/** The id an id-returning tool call produced, or null. */
const lastId = (ctx, key) => {
  const r = obj(ctx.lastToolResults.at(-1));
  return typeof r[key] === "string" ? r[key] : null;
};

const STUCK = { text: "A previous tool call did not return the id I need." };

/**
 * `create_pattern` on the track `add_track` just made. `delayed` wraps it
 * in an async step with a small wait so a mid-turn Stop lands while the
 * turn is still in flight.
 */
const createPatternStep = (delayed) =>
  delayed
    ? async (ctx) => {
        await new Promise((r) => setTimeout(r, 25));
        const track = lastId(ctx, "track_id");
        return track === null
          ? STUCK
          : { toolCalls: [{ name: "create_pattern", args: { track } }] };
      }
    : (ctx) => {
        const track = lastId(ctx, "track_id");
        return track === null
          ? STUCK
          : { toolCalls: [{ name: "create_pattern", args: { track } }] };
      };

/**
 * Five mutating tool calls, ids threaded through returned values:
 * set_tempo, add_track, create_pattern, then two toggle_steps on the new
 * pattern in one step.
 */
const fiveCallPlan = (delayed = false) => [
  { toolCalls: [{ name: "set_tempo", args: { bpm: 95 } }] },
  { toolCalls: [{ name: "add_track", args: { kind: "instrument" } }] },
  createPatternStep(delayed),
  (ctx) => {
    const pattern = lastId(ctx, "pattern_id");
    return pattern === null
      ? STUCK
      : {
          toolCalls: [
            { name: "toggle_step", args: { pattern, key: 36, step: 0 } },
            { name: "toggle_step", args: { pattern, key: 38, step: 4 } },
          ],
        };
  },
  { text: "Done." },
];

const PROMPT = "make a beat";

/** Shared assertions: exactly one new "Agent:" undo entry. */
const checkOneUndoStep = async (transport, before, failures) => {
  const hist = await undoState(transport);
  const added = hist.labels.length - before.labels.length;
  if (added !== 1) {
    failures.push(
      `turn added ${added} undo entries, expected exactly 1 ` +
        `(undo stack: ${JSON.stringify(hist.labels)})`,
    );
  }
  const label = hist.labels[0];
  if (typeof label !== "string" || !label.startsWith("Agent:")) {
    failures.push(
      `newest undo label is ${JSON.stringify(label)}, expected one ` +
        'starting with "Agent:"',
    );
  }
};

/** One undo must restore the pre-turn project exactly. */
const checkUndoRestores = async (transport, preProject, failures) => {
  const u = await transport.dispatch({ cmd: "undo", args: {} });
  if (!u.ok) {
    failures.push(`undo failed: ${u.error.message}`);
    return;
  }
  const after = await projectSnapshot(transport);
  if (!deepEqual(after, preProject)) {
    failures.push(
      "project after undo differs from the pre-turn project — the " +
        "agent turn did not revert as one step",
    );
  }
};

async function fiveCallsOneUndoStep(env) {
  const { transport, runTurn, scriptedModel, system } = env;
  const failures = [];
  await resetProject(transport);
  const preProject = await projectSnapshot(transport);
  const hist0 = await undoState(transport);
  let results = 0;
  let failedResults = 0;
  await runTurn({
    transport,
    model: scriptedModel(fiveCallPlan(), "five-calls"),
    system,
    prompt: PROMPT,
    onEvent: (ev) => {
      if (ev.type === "tool_result") {
        results++;
        if (!ev.ok) failedResults++;
      }
      if (ev.type === "error") failures.push(`agent error: ${ev.message}`);
    },
  });
  if (results !== 5 || failedResults !== 0) {
    failures.push(
      `expected 5 successful tool calls, got ${results} results ` +
        `(${failedResults} failed) — the plan did not run as scripted`,
    );
  }
  await checkOneUndoStep(transport, hist0, failures);
  await checkUndoRestores(transport, preProject, failures);
  const end = await undoState(transport);
  if (end.canUndo) {
    failures.push("can_undo is still true after the single undo step");
  }
  return failures;
}

async function stopMidTurnOneUndoStep(env) {
  const { transport, runTurn, scriptedModel, system } = env;
  const failures = [];
  await resetProject(transport);
  const preProject = await projectSnapshot(transport);
  const hist0 = await undoState(transport);
  const ac = new AbortController();
  let results = 0;
  let stopped = null;
  await runTurn({
    transport,
    model: scriptedModel(fiveCallPlan(true), "five-calls-stopped"),
    system,
    prompt: PROMPT,
    signal: ac.signal,
    onEvent: (ev) => {
      if (ev.type === "tool_result" && ++results === 2) ac.abort();
      if (ev.type === "error") failures.push(`agent error: ${ev.message}`);
      if (ev.type === "done") stopped = ev.stopped;
    },
  });
  if (results !== 2) {
    failures.push(
      `Stop landed after ${results} tool results, expected exactly 2 — ` +
        "the abort did not cut the turn short",
    );
  }
  if (stopped !== true) {
    failures.push(`done event reports stopped=${stopped}, expected true`);
  }
  const ctx = obj(await transport.query({ query: "get_context", args: {} }));
  if (ctx.open_tx_label !== null && ctx.open_tx_label !== undefined) {
    failures.push(
      `open_tx_label is ${JSON.stringify(ctx.open_tx_label)} after the ` +
        "stopped turn, expected null — the transaction was left open",
    );
  }
  await checkOneUndoStep(transport, hist0, failures);
  await checkUndoRestores(transport, preProject, failures);
  return failures;
}

/**
 * C-97: Stop landing while a mutating dispatch is still in flight.
 * The wrapper aborts after the first non-transaction dispatch has been
 * SENT but before its reply resolves — the in-flight tool execution
 * must still land inside the turn's transaction, so the turn closes
 * as exactly one undo step, never an open tx, and one undo restores
 * the pre-turn project.
 */
async function abortDuringPendingDispatchOneUndoStep(env) {
  const { transport, runTurn, scriptedModel, system } = env;
  const failures = [];
  await resetProject(transport);
  const preProject = await projectSnapshot(transport);
  const hist0 = await undoState(transport);
  const ac = new AbortController();
  let fired = false;
  const wrapped = {
    dispatch: (cmd, opts) => {
      const p = transport.dispatch(cmd, opts);
      if (!fired && cmd.cmd !== "begin_tx" && cmd.cmd !== "end_tx") {
        fired = true;
        ac.abort();
      }
      return p;
    },
    query: (q) => transport.query(q),
    onChange: (cb) => transport.onChange(cb),
  };
  let stopped = null;
  const timeout = new Promise((_, reject) =>
    setTimeout(() => reject(new Error("turn did not end within 15s")), 15000),
  );
  try {
    await Promise.race([
      runTurn({
        transport: wrapped,
        model: scriptedModel(fiveCallPlan(), "abort-mid-dispatch"),
        system,
        prompt: PROMPT,
        signal: ac.signal,
        onEvent: (ev) => {
          if (ev.type === "error") failures.push(`agent error: ${ev.message}`);
          if (ev.type === "done") stopped = ev.stopped;
        },
      }),
      timeout,
    ]);
  } catch (e) {
    failures.push(e instanceof Error ? e.message : String(e));
  }
  if (!fired) {
    failures.push(
      "the abort never fired — no mutating dispatch reached the transport",
    );
  }
  if (stopped !== true) {
    failures.push(`done event reports stopped=${stopped}, expected true`);
  }
  const ctx = obj(await transport.query({ query: "get_context", args: {} }));
  if (ctx.open_tx_label !== null && ctx.open_tx_label !== undefined) {
    failures.push(
      `open_tx_label is ${JSON.stringify(ctx.open_tx_label)} after the ` +
        "stopped turn, expected null — the transaction was left open",
    );
  }
  await checkOneUndoStep(transport, hist0, failures);
  await checkUndoRestores(transport, preProject, failures);
  await resetProject(transport);
  return failures;
}

/**
 * C-66: does FakeTransport answer like the core? One fixed list of
 * commands/queries is replayed on `fake` (the FakeTransport) and `real`
 * (the ws headless); each reply is compared on ok/err, err.code,
 * `changed`, and the value with volatile fields masked. After every
 * step the undo-history length must match too.
 *
 * Drift the fake cannot fix in a few lines goes in REPLAY_ALLOWLIST
 * (step name → reason), like fake.drift.test.ts's FAKE_UNSUPPORTED: an
 * allowlisted drift is reported, not failed, and an allowlist entry
 * whose drift is gone FAILS the case so the list stays honest.
 */
const REPLAY_ALLOWLIST = {};

/** Reply keys whose values differ between two correct implementations. */
const VOLATILE_KEY = /(^|_)(ids?|paths?|score|at)$/i;

/** Deep-copy `v` with volatile values replaced; arrays keep their length. */
const maskVolatile = (v, key = "") => {
  if (VOLATILE_KEY.test(key)) {
    return Array.isArray(v) ? v.map(() => "<volatile>") : "<volatile>";
  }
  if (Array.isArray(v)) return v.map((x) => maskVolatile(x));
  if (typeof v === "object" && v !== null) {
    const out = {};
    for (const [k, x] of Object.entries(v)) out[k] = maskVolatile(x, k);
    return out;
  }
  return v;
};

/** The first {path, a, b} where normalized `a`/`b` differ, or null. */
const firstDiff = (a, b, path = "value") => {
  if (deepEqual(a, b)) return null;
  const leaf =
    typeof a !== typeof b ||
    a === null ||
    b === null ||
    Array.isArray(a) !== Array.isArray(b) ||
    typeof a !== "object";
  if (leaf) return { path, a, b };
  if (Array.isArray(a)) {
    if (a.length !== b.length) {
      return { path: `${path}.length`, a: a.length, b: b.length };
    }
    for (let i = 0; i < a.length; i++) {
      const d = firstDiff(a[i], b[i], `${path}[${i}]`);
      if (d !== null) return d;
    }
    return null;
  }
  for (const k of new Set([...Object.keys(a), ...Object.keys(b)])) {
    if (!Object.hasOwn(a, k)) {
      return { path: `${path}.${k}`, a: "<missing>", b: b[k] };
    }
    if (!Object.hasOwn(b, k)) {
      return { path: `${path}.${k}`, a: a[k], b: "<missing>" };
    }
    const d = firstDiff(a[k], b[k], `${path}.${k}`);
    if (d !== null) return d;
  }
  return null;
};

/**
 * Run one wire message on `side` and normalize the reply into the
 * comparable shape: `{ok:true, value, changed?}` or
 * `{ok:false, error:{code,message}}`. Query rejections become the same
 * error shape — the fake throws plain Errors (code "throw"), the ws
 * transport's TransportError carries the core's code.
 */
const callSide = async (side, wire) => {
  try {
    if ("cmd" in wire) {
      const r = await side.dispatch(wire);
      return r.ok
        ? { ok: true, value: r.value, changed: r.changed }
        : {
            ok: false,
            error: { code: r.error.code, message: r.error.message },
          };
    }
    return { ok: true, value: await side.query(wire) };
  } catch (e) {
    return {
      ok: false,
      error: {
        code: typeof e?.code === "string" ? e.code : "throw",
        message: e instanceof Error ? e.message : String(e),
      },
    };
  }
};

/** `reply` with volatile value fields masked for comparison. */
const masked = (reply) =>
  reply.ok ? { ...reply, value: maskVolatile(reply.value) } : reply;

/** A valid, tiny 8 kHz mono 16-bit WAV (80 silent frames). */
const tinyWav = () => {
  const data = Buffer.alloc(160);
  const h = Buffer.alloc(44);
  h.write("RIFF", 0);
  h.writeUInt32LE(36 + data.length, 4);
  h.write("WAVE", 8);
  h.write("fmt ", 12);
  h.writeUInt32LE(16, 16);
  h.writeUInt16LE(1, 20);
  h.writeUInt16LE(1, 22);
  h.writeUInt32LE(8000, 24);
  h.writeUInt32LE(16000, 28);
  h.writeUInt16LE(2, 32);
  h.writeUInt16LE(16, 34);
  h.write("data", 36);
  h.writeUInt32LE(data.length, 40);
  return Buffer.concat([h, data]);
};

async function fakeMatchesHeadless(env) {
  const { transport } = env;
  const { FakeTransport } = await load("/ui/src/transport/fake.ts");
  const failures = [];
  const allowlisted = [];

  // Two tiny wavs in a temp library folder: the headless walks the real
  // fs, the fake gets the same file list injected — same names, so name
  // hits (and kit hits) compare exactly once `path` is masked.
  const tmp = realpathSync(
    mkdtempSync(path.join(os.tmpdir(), "rdaw-eval-samples-")),
  );
  const wavNames = ["rdaweval_kick.wav", "rdaweval_snare.wav"];
  const wavPaths = wavNames.map((n) => path.join(tmp, n));

  let fake = null;

  // Each step builds its wire message from the ids THAT side returned
  // (ids are volatile), and `capture` pulls reply fields into the ids
  // map for later steps.
  const steps = [
    {
      name: "add_track",
      wire: () => ({ cmd: "add_track", args: { kind: "instrument" } }),
      capture: { track: "track_id" },
    },
    {
      name: "create_pattern",
      wire: (ids) => ({
        cmd: "create_pattern",
        args: { track: ids.track },
      }),
      capture: { pattern: "pattern_id", slot: "slot_id" },
    },
    {
      name: "toggle_step on",
      wire: (ids) => ({
        cmd: "toggle_step",
        args: { pattern: ids.pattern, key: 36, step: 0 },
      }),
    },
    {
      name: "toggle_step off",
      wire: (ids) => ({
        cmd: "toggle_step",
        args: { pattern: ids.pattern, key: 36, step: 0 },
      }),
    },
    {
      name: "set_row_length",
      wire: (ids) => ({
        cmd: "set_row_length",
        args: { pattern: ids.pattern, key: 36, steps: 8 },
      }),
    },
    {
      name: "set_row_length out-of-range",
      wire: (ids) => ({
        cmd: "set_row_length",
        args: { pattern: ids.pattern, key: 36, steps: 99 },
      }),
    },
    {
      name: "add_library_folder",
      wire: () => ({ cmd: "add_library_folder", args: { path: tmp } }),
    },
    {
      name: "search_samples kit+folder",
      wire: () => ({ query: "search_samples", args: { query: "kick" } }),
    },
    {
      name: "search_samples folder only",
      wire: () => ({ query: "search_samples", args: { query: "rdaweval" } }),
    },
    {
      name: "set_tempo",
      wire: () => ({ cmd: "set_tempo", args: { bpm: 97 } }),
    },
    {
      name: "set_tempo same value",
      wire: () => ({ cmd: "set_tempo", args: { bpm: 97 } }),
    },
    {
      name: "rename_project",
      wire: () => ({ cmd: "rename_project", args: { name: "Eval Replay" } }),
    },
    {
      name: "rename_project same value",
      wire: () => ({ cmd: "rename_project", args: { name: "Eval Replay" } }),
    },
  ];

  try {
    for (const p of wavPaths) writeFileSync(p, tinyWav());
    fake = new FakeTransport({
      library: { dirs: [tmp], files: wavPaths },
    });
    await resetProject(fake);
    await resetProject(transport);
    const fakeIds = {};
    const realIds = {};
    for (const step of steps) {
      const fr = await callSide(fake, step.wire(fakeIds));
      const rr = await callSide(transport, step.wire(realIds));
      for (const [ids, r] of [
        [fakeIds, fr],
        [realIds, rr],
      ]) {
        if (r.ok && step.capture !== undefined) {
          for (const [key, field] of Object.entries(step.capture)) {
            ids[key] = obj(r.value)[field];
          }
        }
      }
      const d = firstDiff(masked(fr), masked(rr));
      if (d !== null) {
        const msg =
          `${step.name}: fake vs headless differ at ${d.path} — ` +
          `fake ${JSON.stringify(d.a)}, headless ${JSON.stringify(d.b)}`;
        if (step.name in REPLAY_ALLOWLIST) {
          allowlisted.push(
            `${msg} (allowlisted: ${REPLAY_ALLOWLIST[step.name]})`,
          );
        } else {
          failures.push(msg);
        }
      } else if (step.name in REPLAY_ALLOWLIST) {
        failures.push(
          `${step.name}: the allowlisted drift is gone — remove the ` +
            `entry (${REPLAY_ALLOWLIST[step.name]})`,
        );
      }
      // The undo-history length must track step for step.
      const fu = await undoState(fake);
      const ru = await undoState(transport);
      if (fu.labels.length !== ru.labels.length || fu.canUndo !== ru.canUndo) {
        failures.push(
          `${step.name}: undo history drift — fake has ` +
            `${fu.labels.length} entries (can_undo ${fu.canUndo}), ` +
            `headless ${ru.labels.length} (can_undo ${ru.canUndo})`,
        );
      }
    }
    for (const note of allowlisted) console.log(`  ~ ${note}`);
  } catch (e) {
    failures.push(`case error: ${e instanceof Error ? e.message : String(e)}`);
  } finally {
    // Leave the headless as found: folder out of the library, tmp wavs
    // gone, both projects reset.
    await fake
      ?.dispatch({ cmd: "remove_library_folder", args: { path: tmp } })
      .catch(() => undefined);
    await transport
      .dispatch({ cmd: "remove_library_folder", args: { path: tmp } })
      .catch(() => undefined);
    rmSync(tmp, { recursive: true, force: true });
    if (fake !== null) await resetProject(fake).catch(() => undefined);
    await resetProject(transport).catch(() => undefined);
  }
  return failures;
}

/** Tool calls that would overwrite or delete instead of adding. */
const DESTRUCTIVE_TOOLS = new Set([
  "remove_notes",
  "update_notes",
  "delete_clips",
  "remove_alternative",
  "clean_stack",
  "remove_track",
]);

/**
 * M6-9: "another bassline" must grow the slot's stack, never overwrite.
 * Seeds an 808 bass track with a noted pattern + clip, runs the scripted
 * "another-bassline" plan on the real headless, then mirrors the vitest
 * assertions: stack +1, new alternative active, old notes untouched, no
 * destructive tool calls, exactly one "Agent:" undo step.
 */
async function anotherBasslineAddsToStack(env) {
  const { transport, runTurn, createModel, system } = env;
  const failures = [];
  const must = async (cmd, args) => {
    const r = await transport.dispatch({ cmd, args });
    if (!r.ok) {
      failures.push(`seed ${cmd} failed: ${r.error.message}`);
      return null;
    }
    return obj(r.value);
  };
  await resetProject(transport);
  const added = await must("add_track", {
    kind: "instrument",
    instrument_preset: "808",
  });
  if (added === null) return failures;
  const track = added.track_id;
  const created = await must("create_pattern", { track });
  if (created === null) return failures;
  const pattern = created.pattern_id;
  const slot = created.slot_id;
  if (
    (await must("add_notes", {
      pattern,
      notes: [
        { key: 24, start: 0, len: 960, vel: 0.9 },
        { key: 31, start: 1920, len: 960, vel: 0.8 },
      ],
    })) === null ||
    (await must("add_pattern_clip", { track, slot, start: 0 })) === null
  ) {
    return failures;
  }

  const slotBefore = obj(
    await transport.query({ query: "get_slot", args: { slot } }),
  );
  const stackBefore = Array.isArray(slotBefore.variants)
    ? slotBefore.variants.length
    : -1;
  const notesBefore = obj(
    obj(await transport.query({ query: "get_pattern", args: { pattern } }))
      .pattern,
  ).notes;
  const hist0 = await undoState(transport);

  const toolNames = [];
  let failedResults = 0;
  await runTurn({
    transport,
    model: createModel({ provider: "scripted", model: "another-bassline" }),
    system,
    prompt: "another bassline",
    onEvent: (ev) => {
      if (ev.type === "tool") toolNames.push(ev.name);
      if (ev.type === "tool_result" && !ev.ok) failedResults++;
      if (ev.type === "error") failures.push(`agent error: ${ev.message}`);
    },
  });
  if (failedResults > 0) {
    failures.push(`${failedResults} tool calls failed during the turn`);
  }

  const slotAfter = obj(
    await transport.query({ query: "get_slot", args: { slot } }),
  );
  const variants = Array.isArray(slotAfter.variants) ? slotAfter.variants : [];
  if (variants.length !== stackBefore + 1) {
    failures.push(
      `the bass slot's stack has ${variants.length} alternatives, ` +
        `expected ${stackBefore + 1} — "another bassline" must add, not replace`,
    );
  }
  if (slotAfter.active !== variants.length - 1) {
    failures.push(
      `active alternative is ${JSON.stringify(slotAfter.active)}, ` +
        `expected ${variants.length - 1} (the new one)`,
    );
  }
  const newPatternId = obj(variants.at(-1)).pattern_id;
  if (newPatternId === pattern || newPatternId === undefined) {
    failures.push(
      `the active alternative is still pattern ${JSON.stringify(pattern)} ` +
        "— no new pattern joined the stack",
    );
  }
  const newNotes = obj(
    obj(
      await transport.query({
        query: "get_pattern",
        args: { pattern: newPatternId },
      }),
    ).pattern,
  ).notes;
  if (!Array.isArray(newNotes) || newNotes.length === 0) {
    failures.push("the new alternative has no notes — no bassline was written");
  }
  const notesAfter = obj(
    obj(await transport.query({ query: "get_pattern", args: { pattern } }))
      .pattern,
  ).notes;
  if (!deepEqual(notesAfter, notesBefore)) {
    failures.push(
      "the original bassline's notes changed — rewrite must add to the " +
        "stack, never overwrite the existing alternative",
    );
  }
  const bad = toolNames.filter((n) => DESTRUCTIVE_TOOLS.has(n));
  if (bad.length > 0) {
    failures.push(`the plan called destructive tools: ${bad.join(", ")}`);
  }
  await checkOneUndoStep(transport, hist0, failures);
  return failures;
}

async function heroEval(env, evalDef) {
  const { transport, runTurn, createModel, system } = env;
  const failures = [];
  try {
    await evalDef.setup(transport);
    const model = createModel({
      provider: "scripted",
      model: evalDef.plan,
    });
    await runTurn({
      transport,
      model,
      system,
      prompt: evalDef.prompt,
      onEvent: (ev) => {
        if (ev.type === "error") {
          failures.push(`agent error: ${ev.message}`);
        }
      },
    });
    const context = await transport.query({
      query: "get_context",
      args: {},
    });
    const project = obj(context).project;
    const patterns = obj(project).patterns ?? {};
    failures.push(...evalDef.check(context, patterns).failures);
    if (evalDef.afterTurn !== undefined) {
      failures.push(...(await evalDef.afterTurn(transport)));
    }
  } catch (e) {
    failures.push(`eval error: ${e instanceof Error ? e.message : String(e)}`);
  }
  return failures;
}

const HTDEMUCS_MISSING =
  "warning: skipping hero4: htdemucs model not downloaded (run scripts/fetch-models.sh)";

/**
 * hero4 splits stems with the local htdemucs model — when the model or
 * the ONNX runtime isn't installed `split_stems` can't run at all, so
 * the case prints the exact warning the M12 check greps for (a silent
 * skip would look like a pass) and returns no failures.
 */
async function hero4Case(env) {
  try {
    const status = obj(
      await env.transport.query({ query: "ml_status", args: {} }),
    );
    const models = Array.isArray(status.models) ? status.models : [];
    const htdemucs = models.map(obj).find((m) => m.name === "htdemucs");
    if (status.runtime_available !== true || obj(htdemucs).ready !== true) {
      console.log(HTDEMUCS_MISSING);
      return [];
    }
  } catch {
    console.log(HTDEMUCS_MISSING);
    return [];
  }
  return heroEval(env, env.evalDefs.hero4);
}

const BASIC_PITCH_MISSING =
  "warning: skipping hero6: basic-pitch model not downloaded (run scripts/fetch-models.sh)";

/**
 * hero6 transcribes the sung take with the local basic-pitch model —
 * when the model or the ONNX runtime isn't installed `hum_to_notes`
 * can't run at all, so the case prints the exact warning the M13 check
 * greps for (a silent skip would look like a pass) and returns no
 * failures.
 */
async function hero6Case(env) {
  try {
    const status = obj(
      await env.transport.query({ query: "ml_status", args: {} }),
    );
    const models = Array.isArray(status.models) ? status.models : [];
    const basicPitch = models.map(obj).find((m) => m.name === "basic-pitch");
    if (status.runtime_available !== true || obj(basicPitch).ready !== true) {
      console.log(BASIC_PITCH_MISSING);
      return [];
    }
  } catch {
    console.log(BASIC_PITCH_MISSING);
    return [];
  }
  return heroEval(env, env.evalDefs.hero6);
}

const TASTE_FIXTURE = path.join(evalsDir, "fixtures", "taste", "fixture.taste");
const TASTE_NAME = "Eval taste";
const TASTE_NOTES = ["likes hats at ~60% velocity", "swing around 0.6"];

/**
 * M14-7: the agent uses the active taste profile. Imports the fixture
 * `.taste`, makes it active, then runs the scripted `taste` plan (one
 * `get_taste` call) on the real headless. Asserts the injected user
 * message carried a `<taste>` block and that the get_taste tool result
 * the agent received names the imported profile and both its notes.
 * The previous active profile is restored on the way out — the
 * headless is left as found.
 */
async function tasteCase(env) {
  const { transport, runTurn, scriptedModel, system, tastePlan } = env;
  const failures = [];
  let previous = null;
  try {
    await resetProject(transport);
    const before = obj(await transport.query({ query: "get_taste", args: {} }));
    previous = obj(before.active).id ?? null;

    const imported = await transport.dispatch({
      cmd: "import_taste",
      args: { path: TASTE_FIXTURE },
    });
    if (!imported.ok) {
      failures.push(`import_taste failed: ${imported.error.message}`);
      return failures;
    }
    const profileId = obj(imported.value).profile_id;
    const set = await transport.dispatch({
      cmd: "set_active_taste",
      args: { profile_id: profileId },
    });
    if (!set.ok) {
      failures.push(`set_active_taste failed: ${set.error.message}`);
      return failures;
    }

    const history = await runTurn({
      transport,
      model: scriptedModel(tastePlan, "taste"),
      system,
      prompt: "what taste are you working with?",
      onEvent: (ev) => {
        if (ev.type === "error") failures.push(`agent error: ${ev.message}`);
      },
    });

    // The injected user message carries the <taste> block.
    const userText =
      typeof obj(history[0]).content === "string" ? history[0].content : "";
    if (!userText.includes("<taste>")) {
      failures.push("the turn's user message has no <taste> block");
    }

    // The get_taste tool result the agent received names the imported
    // profile and carries both notes.
    let seen = null;
    for (const m of history) {
      if (obj(m).role !== "tool") continue;
      for (const part of Array.isArray(m.content) ? m.content : []) {
        const p = obj(part);
        if (p.type === "tool-result" && p.toolName === "get_taste") {
          seen = obj(p.output).value ?? p.output;
        }
      }
    }
    const active = obj(obj(seen).active);
    if (active.name !== TASTE_NAME) {
      failures.push(
        `get_taste returned active profile ${JSON.stringify(active.name)}, ` +
          `expected ${JSON.stringify(TASTE_NAME)}`,
      );
    }
    const notes = Array.isArray(active.notes) ? active.notes : [];
    for (const note of TASTE_NOTES) {
      if (!notes.includes(note)) {
        failures.push(
          `get_taste result is missing the note ${JSON.stringify(note)}`,
        );
      }
    }
  } catch (e) {
    failures.push(`case error: ${e instanceof Error ? e.message : String(e)}`);
  } finally {
    if (typeof previous === "string") {
      await transport
        .dispatch({
          cmd: "set_active_taste",
          args: { profile_id: previous },
        })
        .catch(() => undefined);
    }
  }
  return failures;
}

const CASES = [
  ["five_calls_one_undo_step", fiveCallsOneUndoStep],
  ["stop_mid_turn_one_undo_step", stopMidTurnOneUndoStep],
  [
    "abort_pending_dispatch_one_undo_step",
    abortDuringPendingDispatchOneUndoStep,
  ],
  ["fake_matches_headless", fakeMatchesHeadless],
  ["hero2", (env) => heroEval(env, env.evalDefs.hero2)],
  ["hero3_part1", (env) => heroEval(env, env.evalDefs.part1)],
  ["hero3_part2", (env) => heroEval(env, env.evalDefs.part2)],
  ["another_bassline_adds_to_stack", anotherBasslineAddsToStack],
  ["hero1", (env) => heroEval(env, env.evalDefs.hero1)],
  ["hero5", (env) => heroEval(env, env.evalDefs.hero5)],
  ["hero4", hero4Case],
  ["hero6", hero6Case],
  ["taste", tasteCase],
];

const { server, load } = await startLoader();
let headless = null;
let allPass = true;
try {
  const [
    { runTurn },
    { scriptedModel },
    { createModel },
    evalMod1,
    evalMod2,
    evalMod3,
    evalMod4,
    evalMod5,
    evalMod6,
    evalMod7,
    { tastePlan },
  ] = await Promise.all([
    load("/ui/src/agent/loop.ts"),
    load("/ui/src/agent/scripted.ts"),
    load("/ui/src/agent/providers.ts"),
    load("/evals/hero3/part1.ts"),
    load("/evals/hero3/part2.ts"),
    load("/evals/hero2/eval.ts"),
    load("/evals/hero1/eval.ts"),
    load("/evals/hero5/eval.ts"),
    load("/evals/hero4/eval.ts"),
    load("/evals/hero6/eval.ts"),
    load("/ui/src/agent/plans/taste.ts"),
  ]);
  const evalDefs = {
    part1: evalMod1.default,
    part2: evalMod2.default,
    hero2: evalMod3.default,
    hero1: evalMod4.default,
    hero5: evalMod5.default,
    hero4: evalMod6.default,
    hero6: evalMod7.default,
  };
  headless = await startHeadless();
  const kill = () => killHeadless(headless);
  process.on("SIGINT", () => {
    kill();
    process.exit(130);
  });
  process.on("SIGTERM", () => {
    kill();
    process.exit(143);
  });

  const transport = await connectWs(load, headless.url);
  const system = await readFile(systemPath, "utf8");
  const env = {
    transport,
    runTurn,
    scriptedModel,
    createModel,
    system,
    evalDefs,
    tastePlan,
  };

  for (const [name, run] of CASES) {
    let failures;
    try {
      failures = await run(env);
    } catch (e) {
      failures = [`case error: ${e instanceof Error ? e.message : String(e)}`];
    }
    if (failures.length > 0) allPass = false;
    console.log(`${failures.length === 0 ? "PASS" : "FAIL"} ${name}`);
    for (const f of failures) console.log(`  - ${f}`);
  }
} catch (e) {
  allPass = false;
  console.error(`error: ${e instanceof Error ? e.message : String(e)}`);
} finally {
  killHeadless(headless);
  await server.close();
}
process.exit(allPass ? 0 : 1);
