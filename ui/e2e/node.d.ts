// Node builtins used by e2e specs: the project ships no @types/node
// (every other spec runs entirely inside the page), so the handful of
// APIs arrangement.spec.ts's temp WAV writer needs are declared
// structurally — the same approach evals/types.ts takes for the
// transport.
declare module "node:fs" {
  export function writeFileSync(path: string, data: Uint8Array): void;
  export function rmSync(path: string, options?: { force?: boolean }): void;
}
// vite.config.ts: the splash's version + build number.
declare module "node:child_process" {
  export function execSync(cmd: string, options: { encoding: "utf8" }): string;
}
declare module "node:fs" {
  export function readFileSync(path: string | URL, encoding: "utf8"): string;
}
declare module "node:os" {
  export function tmpdir(): string;
}
declare module "node:path" {
  export function join(...parts: string[]): string;
}

declare const process: {
  env: Record<string, string | undefined>;
};
