/** Tauri half of ui/src/agent/cli.ts (kept outside agent/, which must stay DOM-free). */
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { CliAgentInfo, CliRunner } from "./agent/cli";

export class TauriCliRunner implements CliRunner {
  async list(): Promise<CliAgentInfo[]> {
    const v = await invoke<unknown>("cli_agents");
    return (Array.isArray(v) ? v : [])
      .filter(
        (a) => typeof a?.id === "string" && typeof a?.label === "string" && typeof a?.installed === "boolean",
      )
      .map((a) => ({
        id: a.id,
        label: a.label,
        installed: a.installed,
        ...(Array.isArray(a.models) && a.models.length > 0
          ? { models: a.models.filter((m: unknown) => typeof m === "string") }
          : {}),
        ...(typeof a.default_model === "string" ? { defaultModel: a.default_model } : {}),
      }));
  }

  async start(
    o: { run: number; agent: string; prompt: string; system: string; model?: string; effort?: string },
    onLine: (line: string) => void,
  ): Promise<{ code: number | null; stderr: string }> {
    let resolve!: (r: { code: number | null; stderr: string }) => void;
    const done = new Promise<{ code: number | null; stderr: string }>((r) => (resolve = r));
    // Listen before starting so no early line is lost.
    const off = await listen<{ run?: unknown; line?: unknown; exit?: unknown; stderr?: unknown }>(
      "cli_agent",
      (e) => {
        const p = e.payload;
        if (p?.run !== o.run) return;
        if (typeof p.line === "string") onLine(p.line);
        else if ("exit" in p) {
          resolve({
            code: typeof p.exit === "number" ? p.exit : null,
            stderr: typeof p.stderr === "string" ? p.stderr : "",
          });
        }
      },
    );
    try {
      await invoke("cli_agent_start", { ...o, model: o.model ?? null, effort: o.effort ?? null });
      return await done;
    } finally {
      off();
    }
  }

  async stop(run: number): Promise<void> {
    await invoke("cli_agent_stop", { run });
  }
}

export function pickCliRunner(): CliRunner | null {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window
    ? new TauriCliRunner()
    : null;
}

