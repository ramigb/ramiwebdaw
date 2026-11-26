// Node builtins used by e2e specs: the project ships no @types/node
// (every other spec runs entirely inside the page), so the handful of
// APIs arrangement.spec.ts's temp WAV writer needs are declared
// structurally — the same approach evals/types.ts takes for the
// transport.
declare module "node:fs" {
  export function writeFileSync(path: string, data: Uint8Array): void;
  export function rmSync(path: string, options?: { force?: boolean }): void;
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
