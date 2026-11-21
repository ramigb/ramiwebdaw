/**
 * Minimal ambient typings for the Node builtins the hero-2 eval uses.
 * The workspace has no @types/node — ui/ is a browser target — but the
 * evals run under plain Node where these modules exist. Only the slice
 * eval.ts touches is declared, so `tsc --noEmit` stays honest. This
 * file has no imports/exports on purpose: that keeps it a script whose
 * `declare module` blocks register as ambient declarations, and it
 * emits nothing for the eval loader to trip over.
 */
declare module "node:crypto" {
  export function createHash(algorithm: string): {
    update(data: Uint8Array): { digest(encoding: "hex"): string };
  };
}
declare module "node:fs/promises" {
  export function mkdtemp(prefix: string): Promise<string>;
  export function writeFile(path: string, data: Uint8Array): Promise<void>;
  export function readFile(path: string): Promise<Uint8Array>;
}
declare module "node:os" {
  export function tmpdir(): string;
}
declare module "node:path" {
  export function join(...parts: string[]): string;
}
