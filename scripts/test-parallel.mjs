#!/usr/bin/env node
// Runs the test executables Cargo just compiled, bounded in parallel.
// Input is `cargo test --workspace --no-run --message-format json` output.
import { spawn } from "node:child_process";
import { readFileSync } from "node:fs";
import path from "node:path";

const args = process.argv.slice(2);
const artifactsPath = args[0];
if (artifactsPath === undefined) {
  console.error(
    "usage: node scripts/test-parallel.mjs <cargo-artifacts.jsonl> [--only=<label>] [--only-prefix=<prefix>] [--exclude=<label>] [--exclude-prefix=<prefix>] [--test-threads=<n>]",
  );
  process.exit(2);
}
const only = new Set();
const onlyPrefixes = [];
const exclude = new Set();
const excludePrefixes = [];
let testThreads = null;
for (const arg of args.slice(1)) {
  if (arg.startsWith("--only-prefix=")) {
    onlyPrefixes.push(arg.slice("--only-prefix=".length));
  } else if (arg.startsWith("--only=")) only.add(arg.slice("--only=".length));
  else if (arg.startsWith("--exclude-prefix=")) {
    excludePrefixes.push(arg.slice("--exclude-prefix=".length));
  } else if (arg.startsWith("--exclude=")) exclude.add(arg.slice("--exclude=".length));
  else if (arg.startsWith("--test-threads=")) {
    testThreads = Number.parseInt(arg.slice("--test-threads=".length), 10);
    if (!Number.isFinite(testThreads) || testThreads < 1) {
      console.error(`--test-threads must be a positive integer, got: ${arg}`);
      process.exit(2);
    }
  } else {
    console.error(`unknown argument: ${arg}`);
    process.exit(2);
  }
}

const jobsEnv = process.env.RDAW_TEST_JOBS ?? "4";
const concurrency = Number.parseInt(jobsEnv, 10);
if (!Number.isFinite(concurrency) || concurrency < 1) {
  console.error(`RDAW_TEST_JOBS must be a positive integer, got: ${jobsEnv}`);
  process.exit(2);
}

const packageName = (packageId, manifestPath) => {
  const m = /#([^@]+)@/.exec(packageId);
  if (m !== null) return m[1];
  return path.basename(path.dirname(manifestPath));
};

const seen = new Set();
const jobs = [];
for (const line of readFileSync(artifactsPath, "utf8").split("\n")) {
  if (line.trim() === "") continue;
  let msg;
  try {
    msg = JSON.parse(line);
  } catch {
    continue;
  }
  if (
    msg.reason !== "compiler-artifact" ||
    typeof msg.executable !== "string" ||
    msg.profile?.test !== true
  ) {
    continue;
  }
  if (seen.has(msg.executable)) continue;
  seen.add(msg.executable);
  const pkg = packageName(msg.package_id ?? "", msg.manifest_path ?? "");
  const label = `${pkg}/${msg.target?.name ?? path.basename(msg.executable)}`;
  const wanted =
    only.size === 0 && onlyPrefixes.length === 0
      ? true
      : only.has(label) || onlyPrefixes.some((prefix) => label.startsWith(prefix));
  if (!wanted) continue;
  if (exclude.has(label) || excludePrefixes.some((prefix) => label.startsWith(prefix))) {
    continue;
  }
  jobs.push({
    label,
    executable: msg.executable,
    cwd: path.dirname(msg.manifest_path),
  });
}

const startPriority = new Map([
  ["rdaw-ml/drums", 100],
  ["rdaw-net/sync", 90],
  ["rdaw-ml/clap", 80],
  ["rdaw-core/rdaw_core", 70],
  ["rdaw-analysis/truth", 60],
  ["rdaw-engine/no_alloc", 50],
]);
jobs.sort(
  (a, b) =>
    (startPriority.get(b.label) ?? 0) - (startPriority.get(a.label) ?? 0),
);

if (jobs.length === 0) {
  console.error(`no test executables found in ${artifactsPath}`);
  process.exit(1);
}

console.log(
  `rust tests: ${jobs.length} test binaries, concurrency ${concurrency}`,
);

const children = new Set();
const stop = (signal) => {
  for (const child of children) child.kill("SIGTERM");
  process.exit(signal === "SIGINT" ? 130 : 143);
};
process.on("SIGINT", () => stop("SIGINT"));
process.on("SIGTERM", () => stop("SIGTERM"));

const runJob = (job) =>
  new Promise((resolve) => {
    const testArgs =
      testThreads === null ? [] : ["--test-threads", String(testThreads)];
    const child = spawn(job.executable, testArgs, {
      cwd: job.cwd,
      env: process.env,
      stdio: ["ignore", "pipe", "pipe"],
    });
    children.add(child);
    let output = "";
    child.stdout.on("data", (chunk) => {
      output += String(chunk);
    });
    child.stderr.on("data", (chunk) => {
      output += String(chunk);
    });
    child.on("error", (err) => {
      children.delete(child);
      resolve({ code: 1, signal: null, output: `${err.message}\n` });
    });
    child.on("close", (code, signal) => {
      children.delete(child);
      resolve({ code, signal, output });
    });
  });

const resultSummary = (output) => {
  const matches = [
    ...output.matchAll(/test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed/g),
  ];
  const last = matches.at(-1);
  if (last === undefined) return "no test-result line";
  return `${last[1]} passed, ${last[2]} failed`;
};

let next = 0;
let completed = 0;
const failures = [];

async function worker() {
  for (;;) {
    const i = next;
    next += 1;
    if (i >= jobs.length) return;
    const job = jobs[i];
    const started = performance.now();
    const r = await runJob(job);
    const seconds = ((performance.now() - started) / 1000).toFixed(1);
    completed += 1;
    if (r.code === 0) {
      console.log(
        `ok ${completed}/${jobs.length} ${job.label} ` +
          `(${seconds}s, ${resultSummary(r.output)})`,
      );
    } else {
      const why =
        r.signal !== null && r.signal !== undefined
          ? `signal ${r.signal}`
          : `exit ${r.code}`;
      console.log(`FAIL ${completed}/${jobs.length} ${job.label} (${why})`);
      failures.push({ job, result: r });
    }
  }
}

await Promise.all(
  Array.from({ length: Math.min(concurrency, jobs.length) }, () => worker()),
);

if (failures.length > 0) {
  for (const { job, result } of failures) {
    console.log(`\n----- failing test binary: ${job.label} -----`);
    process.stdout.write(result.output);
    if (!result.output.endsWith("\n")) console.log();
  }
  console.error(`rust tests: ${failures.length} test binaries failed`);
  process.exit(1);
}

console.log(`rust tests: all ${jobs.length} test binaries passed`);
