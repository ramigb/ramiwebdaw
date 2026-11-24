/**
 * Declarations for the exports ui/src/agent/batchStop.test.ts imports
 * from evals/lib.mjs — keep in sync with that file.
 */

/** True only for `openrouter.ai` or a subdomain of it. */
export function isOpenRouterUrl(baseUrl: unknown): boolean;

/**
 * True when an error message is an auth failure or usage/credit limit
 * that must stop the whole eval batch (HTTP 401/402/403/429, or text
 * like "insufficient credits", "rate limit", "quota").
 */
export function isBatchStopper(message: unknown): boolean;

/** OpenRouter spend on this key in USD, or null when unknown. */
export function openRouterUsageUsd(
  baseUrl: string,
  apiKey: string,
): Promise<number | null>;
