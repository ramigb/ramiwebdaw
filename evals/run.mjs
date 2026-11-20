#!/usr/bin/env node
/**
 * Eval runner: drives the real agent loop (ui/src/agent/loop.ts + the
 * providers factory) against a real `rdaw-headless --ws` over WsTransport.
 * Plain Node — TS modules load through the installed Vite's SSR module
 * runner (resolved from ui/node_modules; no new dependencies).
 *
 *   node evals/run.mjs --eval <id|all> --provider <id> [--model <m>]
 *                      [--trials <n>] [--ws <url>] [--dry-run]
 *
 * `--provider scripted` needs no network and runs freely (tests use this).
 * Every other provider calls a real LLM: the runner prints the call
 * estimate and exits 2 unless RDAW_EVAL_OK=1 — these evals cost money and
 * need Rami's explicit OK. API keys come from env only, never argv/files.
 */
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { readdir, readFile } from "node:fs/promises";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";

const evalsDir = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(evalsDir, "..");
const uiDir = path.join(root, "ui");
const headlessBin = path.join(root, "target", "debug", "rdaw-headless");
const systemPath = path.join(uiDir, "src", "agent", "system.md");

const MAX_TOOL_CALLS = 50;
const KEY_ENV = {
  anthropic: "ANTHROPIC_API_KEY",
  openai: "OPENAI_API_KEY",
  google: "GOOGLE_GENERATIVE_AI_API_KEY",
};

const USAGE =
  "usage: run.mjs --eval <id|all> --provider <id> [--model <m>] " +
  "[--trials <n>] [--ws <url>] [--dry-run]";

const die = (msg, code = 1) => {
  console.error(`error: ${msg}`);
  process.exit(code);
};

function parseArgs(argv) {
  const args = {
    eval: null,
    provider: null,
    model: null,
    trials: 1,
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
  return args;
}

/** Vite dev server (middleware only) whose SSR module runner loads our TS. */
async function startLoader() {
  const require = createRequire(path.join(uiDir, "package.json"));
  const { createServer } = require("vite");
  const server = await createServer({
    root,
    configFile: false,
    logLevel: "error",
    server: { middlewareMode: true, fs: { allow: [root] } },
  });
  return { server, load: (url) => server.ssrLoadModule(url) };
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

/** Spawn `rdaw-headless --ws` on a free port; resolves {child, url}. */
function startHeadless() {
  if (!existsSync(headlessBin)) {
    die(
      `${path.relative(root, headlessBin)} not found — build it: ` +
        "cargo build -p rdaw-headless",
    );
  }
  const child = spawn(headlessBin, ["--ws", "127.0.0.1:0"], {
    stdio: ["ignore", "pipe", "inherit"],
  });
  return new Promise((resolve, reject) => {
    let buf = "";
    const timer = setTimeout(() => {
      reject(new Error("timed out waiting for rdaw-headless to listen"));
    }, 15000);
    child.stdout.on("data", (chunk) => {
      buf += String(chunk);
      const m = buf.match(/listening (ws:\/\/\S+)/);
      if (m) {
        clearTimeout(timer);
        resolve({ child, url: m[1] });
      }
    });
    child.on("error", (e) => {
      clearTimeout(timer);
      reject(e);
    });
    child.on("exit", (code) => {
      clearTimeout(timer);
      reject(new Error(`rdaw-headless exited (${code}) before listening`));
    });
  });
}

const args = parseArgs(process.argv.slice(2));
const { server, load } = await startLoader();
let headless = null;
try {
  const [{ runTurn }, { createModel }, { WsTransport }] = await Promise.all([
    load("/ui/src/agent/loop.ts"),
    load("/ui/src/agent/providers.ts"),
    load("/ui/src/transport/ws.ts"),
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

  if (args.provider !== "scripted") {
    console.log(
      `${evals.length} evals × ${args.trials} trials × ≤${MAX_TOOL_CALLS} ` +
        `tool calls, model ${modelId ?? "(provider default)"}`,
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

  const keyEnv = KEY_ENV[args.provider];
  const apiKey = keyEnv === undefined ? undefined : process.env[keyEnv];
  if (keyEnv !== undefined && (apiKey === undefined || apiKey === "")) {
    die(`provider "${args.provider}" needs a key: set ${keyEnv} in the env`);
  }

  let wsUrl = args.ws;
  if (wsUrl === null) {
    headless = await startHeadless();
    wsUrl = headless.url;
  }
  const kill = () => {
    if (headless !== null && !headless.child.killed)
      headless.child.kill("SIGTERM");
  };
  process.on("SIGINT", () => {
    kill();
    process.exit(130);
  });
  process.on("SIGTERM", () => {
    kill();
    process.exit(143);
  });

  const system = await readFile(systemPath, "utf8");
  const transport = new WsTransport(wsUrl);
  let allPass = true;

  for (const evalDef of evals) {
    const model = createModel({
      provider: args.provider,
      model: args.model ?? evalDef.plan,
      apiKey,
    });
    for (let t = 0; t < args.trials; t++) {
      const failures = [];
      let toolCalls = 0;
      try {
        await evalDef.setup(transport);
        await runTurn({
          transport,
          model,
          system,
          prompt: evalDef.prompt,
          onEvent: (ev) => {
            if (ev.type === "tool") toolCalls++;
            if (ev.type === "error")
              failures.push(`agent error: ${ev.message}`);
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
        failures.push(
          `eval error: ${e instanceof Error ? e.message : String(e)}`,
        );
      }
      const pass = failures.length === 0;
      if (!pass) allPass = false;
      console.log(
        JSON.stringify({
          eval: evalDef.id,
          trial: t + 1,
          pass,
          failures,
          tool_calls: toolCalls,
        }),
      );
    }
  }
  kill();
  process.exit(allPass ? 0 : 1);
} finally {
  if (headless !== null && !headless.child.killed) {
    headless.child.kill("SIGTERM");
  }
  await server.close();
}
