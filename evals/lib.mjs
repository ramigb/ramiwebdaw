/**
 * Shared eval plumbing for `run.mjs` and `turns.mjs`: repo paths, the
 * Vite SSR module loader that lets plain Node import the agent's TS
 * modules, `rdaw-headless --ws` spawning, and WsTransport creation.
 * Plain Node — no new dependencies; Vite resolves from ui/node_modules.
 */
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync } from "node:fs";
import { createRequire } from "node:module";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

export const evalsDir = path.dirname(fileURLToPath(import.meta.url));
export const root = path.resolve(evalsDir, "..");
export const uiDir = path.join(root, "ui");
export const headlessBin = path.join(root, "target", "debug", "rdaw-headless");
export const systemPath = path.join(uiDir, "src", "agent", "system.md");

/** Vite dev server (middleware only) whose SSR module runner loads our TS. */
export async function startLoader() {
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

/** Spawn `rdaw-headless --ws` on a free port; resolves {child, url}. */
export function startHeadless() {
  if (!existsSync(headlessBin)) {
    return Promise.reject(
      new Error(
        `${path.relative(root, headlessBin)} not found — build it: ` +
          "cargo build -p rdaw-headless",
      ),
    );
  }
  // C-268: an eval headless must never write into the real user taste
  // dir — a fresh mkdtemp per spawn unless the caller set the env var.
  const env = { ...process.env };
  if (!env.RDAW_TASTE_DIR) {
    env.RDAW_TASTE_DIR = mkdtempSync(path.join(os.tmpdir(), "rdaw-taste-"));
  }
  // Same for app settings: the user's real settings.json could seed
  // library folders/devices the eval then sees in command replies.
  if (!env.RDAW_SETTINGS_DIR) {
    env.RDAW_SETTINGS_DIR = mkdtempSync(
      path.join(os.tmpdir(), "rdaw-settings-"),
    );
  }
  const child = spawn(headlessBin, ["--ws", "127.0.0.1:0"], {
    stdio: ["ignore", "pipe", "inherit"],
    env,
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

/**
 * True when `baseUrl` points at OpenRouter over https: hostname
 * `openrouter.ai` or a subdomain (`api.openrouter.ai`, …), scheme
 * `https:`. OPENROUTER_API_KEY may only ever be sent to such a URL —
 * false here means no key is read.
 */
export const isOpenRouterUrl = (baseUrl) => {
  try {
    const url = new URL(String(baseUrl));
    return (
      url.protocol === "https:" &&
      (url.hostname === "openrouter.ai" ||
        url.hostname.endsWith(".openrouter.ai"))
    );
  } catch {
    return false;
  }
};

const BATCH_STOP_RE =
  /\b(401|402|403|429)\b|unauthorized|forbidden|authentication|invalid api key|incorrect api key|x-api-key|api.?key|billing|balance|\bcredit|insufficient.?credits?|insufficient.?quota|rate.?limit|quota|usage.?limit|payment required|too many requests|organization.*disabled/i;

/**
 * Whether an eval-run error means the whole batch must stop now: an
 * auth failure or a usage/credit limit (HTTP 401, 402, 403 or 429, or
 * the usual provider phrasings). Every further call would fail the same
 * way while burning spend on retries, so run.mjs exits 3 on the first
 * hit. Pure — tests exercise it without any network.
 */
export const isBatchStopper = (message) =>
  BATCH_STOP_RE.test(String(message ?? ""));

/**
 * Whether an HTTP status carried by an error means the batch must
 * stop: ANY 4xx, fail closed — providers report a bad key, a missing
 * balance, or a disabled account as 400 or 403, and a 500 may still
 * be worth retrying while a 4xx never is. The structured statusCode
 * is checked before the message regex.
 */
export const isBatchStopStatus = (code) =>
  typeof code === "number" && code >= 400 && code <= 499;

/**
 * The HTTP status a thrown error carries: `statusCode` on an
 * `APICallError` or `StreamProviderError`, or on the last attempt
 * inside a `RetryError` (`lastError.statusCode`). Duck-typed so this
 * file stays dependency-free; null when absent.
 */
export const errorStatusCode = (e) => {
  if (e === null || typeof e !== "object") return null;
  const inner =
    typeof e.statusCode === "number"
      ? e
      : e.lastError !== null && typeof e.lastError === "object"
        ? e.lastError
        : e;
  return typeof inner.statusCode === "number" ? inner.statusCode : null;
};

/**
 * The --max-usd gate at a trial boundary: `baseline` is the run's
 * first GET /key reading (USD, taken before the first model call),
 * `after` the reading just taken. Fails closed — a null on either side
 * means the run's cost is unknowable, and a paid batch must not
 * continue blind. Checked between trials, so one trial can overshoot.
 */
export const spendDecision = (baseline, after, maxUsd) =>
  baseline === null || after === null || after - baseline > maxUsd
    ? "stop"
    : "go";

/**
 * Whether a provider can burn real money: everything except
 * `scripted` and local openai-compatible servers (a non-OpenRouter
 * base URL takes no key — LM Studio, Ollama, …). Paid providers whose
 * spend isn't tracked get no dollar cap: run.mjs refuses when
 * --max-usd was asked for, warns once otherwise.
 */
export const isPaidProvider = (provider, baseUrl) =>
  provider !== "scripted" &&
  !(provider === "openai_compatible" && !isOpenRouterUrl(baseUrl));

/**
 * OpenRouter's running spend on this API key, in USD — `GET
 * <baseUrl>/key` with the key as a bearer token (never logged; callers
 * gate on isOpenRouterUrl so it only ever goes to OpenRouter). Returns
 * null on any failure or unexpected shape: the response field names
 * are unverified, so a surprise is just "usd: unknown" — and run.mjs
 * treats unknown spend as a stop, never as "go on".
 */
export const openRouterUsageUsd = async (baseUrl, apiKey) => {
  try {
    const base = String(baseUrl);
    const url = new URL("key", base.endsWith("/") ? base : `${base}/`);
    const res = await fetch(url, {
      headers: { authorization: `Bearer ${apiKey}` },
      // The bearer key must never follow a redirect off OpenRouter,
      // and a hung read must not stall the batch.
      redirect: "error",
      signal: AbortSignal.timeout(15000),
    });
    if (!res.ok) return null;
    const body = await res.json();
    const usage =
      typeof body?.data?.usage === "number"
        ? body.data.usage
        : typeof body?.usage === "number"
          ? body.usage
          : null;
    return usage !== null && Number.isFinite(usage) ? usage : null;
  } catch {
    return null;
  }
};

/** SIGTERM the spawned headless if it is still running. */
export function killHeadless(headless) {
  if (headless !== null && !headless.child.killed) {
    headless.child.kill("SIGTERM");
  }
}

/**
 * Load the real WsTransport through the Vite loader and connect it to
 * `url`. Node ≥ 22 provides the global WebSocket it uses.
 */
export async function connectWs(load, url) {
  const { WsTransport } = await load("/ui/src/transport/ws.ts");
  return new WsTransport(url);
}
