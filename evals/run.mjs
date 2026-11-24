#!/usr/bin/env node
/**
 * Eval runner: drives the real agent loop (ui/src/agent/loop.ts + the
 * providers factory) against a real `rdaw-headless --ws` over WsTransport.
 * Plain Node — TS modules load through the installed Vite's SSR module
 * runner (resolved from ui/node_modules; no new dependencies).
 *
 *   node evals/run.mjs --eval <id|all> --provider <id> [--model <m>]
 *                      [--base-url <url>] [--trials <n>] [--max-usd <usd>]
 *                      [--ws <url>] [--dry-run]
 *
 * `--provider scripted` needs no network and runs freely (tests use this).
 * Every other provider calls a real LLM: the runner prints the call
 * estimate and exits 2 unless RDAW_EVAL_OK=1 — these evals cost money and
 * need Rami's explicit OK. API keys come from env only, never argv/files.
 */
import { readdir, readFile } from "node:fs/promises";
import path from "node:path";
import {
  connectWs,
  errorStatusCode,
  evalsDir,
  isBatchStopStatus,
  isBatchStopper,
  isOpenRouterUrl,
  isPaidProvider,
  killHeadless,
  openRouterUsageUsd,
  root,
  spendDecision,
  startHeadless,
  startLoader,
  systemPath,
} from "./lib.mjs";

const MAX_TOOL_CALLS = 50;
const KEY_ENV = {
  anthropic: "ANTHROPIC_API_KEY",
  openai: "OPENAI_API_KEY",
  google: "GOOGLE_GENERATIVE_AI_API_KEY",
  // Read only when --base-url is *.openrouter.ai — never sent elsewhere.
  openai_compatible: "OPENROUTER_API_KEY",
};

const USAGE =
  "usage: run.mjs --eval <id|all> --provider <id> [--model <m>] " +
  "[--base-url <url>] [--trials <n>] [--max-usd <usd>] [--ws <url>] " +
  "[--dry-run]";

const die = (msg, code = 1) => {
  console.error(`error: ${msg}`);
  process.exit(code);
};

function parseArgs(argv) {
  const args = {
    eval: null,
    provider: null,
    model: null,
    baseUrl: null,
    trials: 1,
    maxUsd: 1,
    maxUsdSet: false,
    ws: null,
    dryRun: false,
  };
  for (let i = 0; i < argv.length; i++) {
    const take = () => {
      const v = argv[++i];
      if (v === undefined) die(`missing value for ${argv[i - 1]}\n${USAGE}`);
      return v;
    };
    switch (argv[i]) {
      case "--eval":
        args.eval = take();
        break;
      case "--provider":
        args.provider = take();
        break;
      case "--model":
        args.model = take();
        break;
      case "--base-url":
        args.baseUrl = take();
        break;
      case "--max-usd": {
        const n = Number(take());
        if (!Number.isFinite(n) || n <= 0)
          die("--max-usd must be a positive number");
        args.maxUsd = n;
        args.maxUsdSet = true;
        break;
      }
      case "--trials": {
        const n = Number(take());
        if (!Number.isInteger(n) || n < 1)
          die("--trials must be a positive integer");
        args.trials = n;
        break;
      }
      case "--ws":
        args.ws = take();
        break;
      case "--dry-run":
        args.dryRun = true;
        break;
      case "--help":
      case "-h":
        console.log(USAGE);
        process.exit(0);
        break;
      default:
        die(`unknown argument "${argv[i]}"\n${USAGE}`);
    }
  }
  if (args.eval === null) die(`missing --eval <id|all>\n${USAGE}`);
  if (args.provider === null) die(`missing --provider <id>\n${USAGE}`);
  if (args.provider === "openai_compatible" && args.baseUrl === null) {
    die(
      'provider "openai_compatible" needs --base-url <url> — e.g. ' +
        "--base-url http://localhost:1234/v1 (LM Studio/Ollama) or " +
        "--base-url https://openrouter.ai/api/v1 (OpenRouter)",
    );
  }
  return args;
}

/** Every .ts module under evals/ that exports an EvalDefinition as default. */
async function loadEvals(load) {
  const evals = [];
  const entries = await readdir(evalsDir, {
    recursive: true,
    withFileTypes: true,
  });
  for (const entry of entries) {
    if (!entry.isFile() || !entry.name.endsWith(".ts")) continue;
    const dir = entry.parentPath ?? entry.path;
    const rel = path
      .relative(root, path.join(dir, entry.name))
      .split(path.sep)
      .join("/");
    const mod = await load(`/${rel}`);
    const def = mod.default;
    if (def !== null && typeof def === "object" && typeof def.id === "string") {
      evals.push(def);
    }
  }
  return evals.sort((a, b) => a.id.localeCompare(b.id));
}

const args = parseArgs(process.argv.slice(2));
const { server, load } = await startLoader();
let headless = null;
try {
  const [{ runTurn }, { createModel }] = await Promise.all([
    load("/ui/src/agent/loop.ts"),
    load("/ui/src/agent/providers.ts"),
  ]);

  const allEvals = await loadEvals(load);
  const evals =
    args.eval === "all" ? allEvals : allEvals.filter((e) => e.id === args.eval);
  if (evals.length === 0) {
    die(
      `unknown eval "${args.eval}". Valid evals: ` +
        `${allEvals.map((e) => e.id).join(", ") || "(none found)"}, all`,
    );
  }

  const modelId = args.model ?? evals[0].plan;

  // The provider host, for the estimate line: the --base-url hostname
  // when one is configured (LM Studio, OpenRouter, …), never userinfo.
  let providerHost = null;
  if (args.baseUrl !== null) {
    try {
      providerHost = new URL(args.baseUrl).hostname;
    } catch {
      providerHost = args.baseUrl; // createModel will report the bad URL
    }
  }

  if (args.provider !== "scripted") {
    console.log(
      `${evals.length} evals × ${args.trials} trials × ≤${MAX_TOOL_CALLS} ` +
        `tool calls, provider ${args.provider}` +
        (providerHost !== null ? ` @ ${providerHost}` : "") +
        `, model ${modelId ?? "(provider default)"}`,
    );
    if (process.env.RDAW_EVAL_OK !== "1") {
      console.error(
        "refusing to call a real LLM: evals cost money and need Rami's " +
          "explicit OK — rerun with RDAW_EVAL_OK=1 to allow",
      );
      process.exit(2);
    }
  }
  if (args.dryRun) {
    for (const e of evals) {
      console.log(`would run ${e.id}: "${e.prompt}"`);
    }
    process.exit(0);
  }

  let keyEnv = KEY_ENV[args.provider];
  if (args.provider === "openai_compatible" && !isOpenRouterUrl(args.baseUrl)) {
    // A local openai-compatible server (LM Studio, Ollama, …) takes no
    // key — and the OpenRouter key must never be sent to another host.
    keyEnv = undefined;
  }
  const apiKey = keyEnv === undefined ? undefined : process.env[keyEnv];
  if (keyEnv !== undefined && (apiKey === undefined || apiKey === "")) {
    die(`provider "${args.provider}" needs a key: set ${keyEnv} in the env`);
  }

  // Spend tracking only exists for OpenRouter (its /key endpoint).
  // --max-usd is a promise: asked for explicitly but untrackable here,
  // refuse before anything spins up. An untracked PAID provider gets
  // one warning line — the batch then runs without a dollar cap.
  const trackSpend =
    args.provider === "openai_compatible" &&
    isOpenRouterUrl(args.baseUrl) &&
    apiKey !== undefined;
  if (!trackSpend && args.maxUsdSet) {
    die(
      "no dollar cap for this provider: drop --max-usd or use " +
        "--provider openai_compatible --base-url https://openrouter.ai/api/v1",
      2,
    );
  }
  if (!trackSpend && isPaidProvider(args.provider, args.baseUrl)) {
    console.log("no dollar cap for this provider");
  }

  let wsUrl = args.ws;
  if (wsUrl === null) {
    try {
      headless = await startHeadless();
    } catch (e) {
      die(e instanceof Error ? e.message : String(e));
    }
    wsUrl = headless.url;
  }
  const kill = () => killHeadless(headless);
  process.on("SIGINT", () => {
    kill();
    process.exit(130);
  });
  process.on("SIGTERM", () => {
    kill();
    process.exit(143);
  });

  const system = await readFile(systemPath, "utf8");
  const transport = await connectWs(load, wsUrl);
  let allPass = true;

  const stop3 = async (why) => {
    console.log(`stop: ${why}`);
    killHeadless(headless);
    await server.close();
    process.exit(3);
  };

  // OpenRouter spend tracking: GET <base-url>/key once before the first
  // model call and once after each trial, usd_spent per JSON line, exit
  // 3 once the run's total passes --max-usd. It fails closed: a failed
  // or oddly-shaped read prints "usd: unknown" and STOPS the batch — a
  // paid run must never continue when its cost is unknown.
  let spendBaseline = null; // first /key reading, USD — the run's zero
  let spendBefore = null; // boundary reading the current trial started at
  const readUsage = () => openRouterUsageUsd(args.baseUrl, apiKey);
  if (trackSpend) {
    // Before the first model call — if spend can't be read at all, the
    // batch must not start.
    spendBaseline = await readUsage();
    if (spendBaseline === null) {
      await stop3(
        "could not read OpenRouter spend (GET <base-url>/key failed or " +
          "its shape was unexpected) — refusing to run a paid batch " +
          "with unknown cost",
      );
    }
    spendBefore = spendBaseline;
  }

  for (const evalDef of evals) {
    const model = createModel({
      provider: args.provider,
      model: args.model ?? evalDef.plan,
      apiKey,
      baseURL: args.baseUrl ?? undefined,
    });
    for (let t = 0; t < args.trials; t++) {
      const failures = [];
      let toolCalls = 0;
      let stopWhy = null;
      try {
        await evalDef.setup(transport);
        await runTurn({
          transport,
          model,
          system,
          prompt: evalDef.prompt,
          onEvent: (ev) => {
            if (ev.type === "tool") toolCalls++;
            if (ev.type === "error") {
              failures.push(`agent error: ${ev.message}`);
              if (
                isBatchStopStatus(ev.statusCode) ||
                isBatchStopper(ev.message)
              ) {
                stopWhy ??= `usage-limit/auth failure: ${ev.message}`;
              }
            }
          },
        });
        const context = await transport.query({
          query: "get_context",
          args: {},
        });
        const project =
          context !== null && typeof context === "object"
            ? context.project
            : null;
        const patterns =
          project !== null && typeof project === "object"
            ? project.patterns
            : {};
        const result = evalDef.check(context, patterns);
        failures.push(...result.failures);
        if (evalDef.afterTurn !== undefined) {
          failures.push(...(await evalDef.afterTurn(transport)));
        }
      } catch (e) {
        const msg = e instanceof Error ? e.message : String(e);
        failures.push(`eval error: ${msg}`);
        if (isBatchStopStatus(errorStatusCode(e)) || isBatchStopper(msg)) {
          stopWhy ??= `usage-limit/auth failure: ${msg}`;
        }
      }
      const spendAfter = trackSpend ? await readUsage() : null;
      const usdSpent =
        spendBefore !== null && spendAfter !== null
          ? Number((spendAfter - spendBefore).toFixed(6))
          : null;
      const pass = failures.length === 0;
      if (!pass) allPass = false;
      console.log(
        JSON.stringify({
          eval: evalDef.id,
          trial: t + 1,
          pass,
          failures,
          tool_calls: toolCalls,
          ...(trackSpend ? { usd_spent: usdSpent ?? "unknown" } : {}),
        }),
      );
      if (trackSpend && usdSpent === null) {
        console.log("usd: unknown");
      }
      if (stopWhy !== null) {
        await stop3(stopWhy);
      }
      if (
        trackSpend &&
        spendDecision(spendBaseline, spendAfter, args.maxUsd) === "stop"
      ) {
        await stop3(
          spendAfter === null
            ? "could not read OpenRouter spend after the trial — " +
                "stopping the batch (cost unknown)"
            : `spend cap: $${(spendAfter - spendBaseline).toFixed(4)} ` +
                `used this run exceeds --max-usd ${args.maxUsd}`,
        );
      }
      spendBefore = spendAfter;
    }
  }
  kill();
  process.exit(allPass ? 0 : 1);
} finally {
  killHeadless(headless);
  await server.close();
}
