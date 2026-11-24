/**
 * Declarations for the exports ui/src/agent/batchStop.test.ts imports
 * from evals/lib.mjs — keep in sync with that file.
 */

/** True only for `https:` `openrouter.ai` or a subdomain of it. */
export function isOpenRouterUrl(baseUrl: unknown): boolean;

/**
 * True when an error message is an auth failure or usage/credit limit
 * that must stop the whole eval batch (HTTP 401/402/403/429, or text
 * like "insufficient credits", "rate limit", "quota").
 */
export function isBatchStopper(message: unknown): boolean;

/** True for any 4xx status — fail closed on auth/billing errors. */
export function isBatchStopStatus(code: unknown): boolean;

/** HTTP status on a thrown error (unwraps RetryError), or null. */
export function errorStatusCode(e: unknown): number | null;

/**
 * The --max-usd gate: "stop" when either read is null (cost unknown)
 * or `after - baseline` passes `maxUsd`; "go" otherwise.
 */
export function spendDecision(
  baseline: number | null,
  after: number | null,
  maxUsd: number,
): "stop" | "go";

/**
 * True when the provider can burn real money — not `scripted`, not a
 * local openai-compatible server (a non-OpenRouter base URL).
 */
export function isPaidProvider(provider: string, baseUrl: unknown): boolean;

/** OpenRouter spend on this key in USD, or null when unknown. */
export function openRouterUsageUsd(
  baseUrl: string,
  apiKey: string,
): Promise<number | null>;
