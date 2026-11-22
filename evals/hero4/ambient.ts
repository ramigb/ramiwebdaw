/**
 * Minimal ambient typings for the Node builtins the hero-4 eval uses
 * beyond what evals/hero2/ambient.ts already declares (crypto +
 * fs/promises + os + path — ambient declarations merge, so this file
 * only adds the one new slice). The workspace has no @types/node —
 * ui/ is a browser target — but the evals run under plain Node where
 * `readFileSync` exists. No imports/exports on purpose: that keeps it
 * a script whose `declare module` blocks register as ambient
 * declarations, and it emits nothing for the eval loader to trip over.
 */
declare module "node:fs" {
  export function readFileSync(path: string | URL): Uint8Array;
}
