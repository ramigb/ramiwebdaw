#!/usr/bin/env node
/**
 * Agent-vs-headless turn checks (M3-9): drives the real agent loop
 * (ui/src/agent/loop.ts `runTurn`) with the scripted provider over a real
 * `rdaw-headless --ws` via WsTransport, and proves every turn — finished
 * or stopped mid-flight — lands as exactly ONE undo step, plus that the
 * scripted hero-3-part-1 plan passes its eval checks.
 *
 *   node evals/turns.mjs        (from ui/: `node ../evals/turns.mjs`)
 *
 * Prints one PASS/FAIL line per case and exits 0 only when every case
 * passes. No real provider, no network, no RDAW_EVAL_OK — the scripted
 * model replays fixed plans. Always kills headless and closes the Vite
 * loader on the way out.
 */
import { readFile } from "node:fs/promises";
import {
  connectWs,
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

const CASES = [
  ["five_calls_one_undo_step", fiveCallsOneUndoStep],
  ["stop_mid_turn_one_undo_step", stopMidTurnOneUndoStep],
  ["hero3_part1", (env) => heroEval(env, env.evalDefs.part1)],
  ["hero3_part2", (env) => heroEval(env, env.evalDefs.part2)],
];

const { server, load } = await startLoader();
let headless = null;
let allPass = true;
try {
  const [{ runTurn }, { scriptedModel }, { createModel }, evalMod1, evalMod2] =
    await Promise.all([
      load("/ui/src/agent/loop.ts"),
      load("/ui/src/agent/scripted.ts"),
      load("/ui/src/agent/providers.ts"),
      load("/evals/hero3/part1.ts"),
      load("/evals/hero3/part2.ts"),
    ]);
  const evalDefs = { part1: evalMod1.default, part2: evalMod2.default };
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
