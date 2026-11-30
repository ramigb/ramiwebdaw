/**
 * Host key store — where provider API keys live.
 *
 * This file is deliberately OUTSIDE `ui/src/agent/`: agent tools and the
 * scripted provider can never import it, so a key cannot leak into a tool
 * dispatch or a chat transcript. Keys go through the OS keychain in the
 * desktop app (Tauri commands backed by `keyring` in src-tauri) and stay
 * in memory everywhere else — never localStorage.
 *
 * The provider/model CHOICE (not the key) is a host preference, not
 * project state: it persists in localStorage under "rdaw.agent.model".
 */
import { invoke } from "@tauri-apps/api/core";
import { createSignal } from "solid-js";

// Settings saves keys, the agent panel reads them: both watch this.
const [keysVersion, setKeysVersion] = createSignal(0);
export { keysVersion };
export const keysChanged = () => setKeysVersion((v) => v + 1);

export interface KeyStore {
  get(provider: string): Promise<string | null>;
  set(provider: string, key: string): Promise<void>;
  delete(provider: string): Promise<void>;
}

/** OS keychain via src-tauri's `*_api_key` commands. */
export class TauriKeyStore implements KeyStore {
  get(provider: string): Promise<string | null> {
    return invoke<string | null>("get_api_key", { provider });
  }

  set(provider: string, key: string): Promise<void> {
    return invoke<void>("set_api_key", { provider, key });
  }

  delete(provider: string): Promise<void> {
    return invoke<void>("delete_api_key", { provider });
  }
}

/**
 * Browser dev / tests: keys live only for the session. Deliberately NOT
 * localStorage — a persisted key would survive and outlive its host.
 */
export class MemoryKeyStore implements KeyStore {
  private readonly keys = new Map<string, string>();

  get(provider: string): Promise<string | null> {
    return Promise.resolve(this.keys.get(provider) ?? null);
  }

  set(provider: string, key: string): Promise<void> {
    this.keys.set(provider, key);
    return Promise.resolve();
  }

  delete(provider: string): Promise<void> {
    this.keys.delete(provider);
    return Promise.resolve();
  }
}

/**
 * Tauri IPC inside the desktop app, in-memory elsewhere — mirrors how
 * `ui/src/transport/index.ts` picks TauriTransport vs WsTransport.
 */
let shared: KeyStore | undefined;
export function pickKeyStore(): KeyStore {
  // One instance: a MemoryKeyStore saved from Settings must be the one the agent panel reads.
  shared ??=
    typeof window !== "undefined" && "__TAURI_INTERNALS__" in window
      ? new TauriKeyStore()
      : new MemoryKeyStore();
  return shared;
}

// ---------------------------------------------------------------------------
// Persisted provider/model choice (a host preference, not project state).

const MODEL_CHOICE_KEY = "rdaw.agent.model";

export interface AgentModelChoice {
  provider: string;
  model: string;
  baseURL?: string;
  /** CLI agents only; absent = the CLI's own default. */
  effort?: string;
}

/** The saved provider/model choice, or null if unset or unreadable. */
export function loadModelChoice(): AgentModelChoice | null {
  try {
    const raw = localStorage.getItem(MODEL_CHOICE_KEY);
    if (raw === null) return null;
    const parsed = JSON.parse(raw) as Partial<AgentModelChoice>;
    if (
      typeof parsed.provider !== "string" ||
      typeof parsed.model !== "string"
    ) {
      return null;
    }
    return {
      provider: parsed.provider,
      model: parsed.model,
      baseURL: typeof parsed.baseURL === "string" ? parsed.baseURL : undefined,
      effort: typeof parsed.effort === "string" ? parsed.effort : undefined,
    };
  } catch {
    return null;
  }
}

export function saveModelChoice(choice: AgentModelChoice): void {
  try {
    localStorage.setItem(MODEL_CHOICE_KEY, JSON.stringify(choice));
  } catch {
    // No localStorage (Node, private mode): the choice just won't persist.
  }
}
