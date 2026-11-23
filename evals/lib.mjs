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
