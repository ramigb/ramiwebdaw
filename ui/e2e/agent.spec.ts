import { expect, test, type Page } from "@playwright/test";
import { hero3Plan } from "../src/agent/plans/hero3";
import type { ScriptedStepContext } from "../src/agent/scripted";

// The M3 Windows-check story, automated end to end against the real
// headless core with the scripted provider (no network): Ctrl+K opens
// the agent panel, provider "scripted" + model "hero3" replays the
// boom-bap plan — the beat lands on the Drums pattern inside ONE
// "Agent:" undo step — and a single Ctrl+Z takes the whole turn back
// while the chat (non-undoable origin) stays.
//
// The headless ws URL must match playwright.config.ts's VITE_RDAW_WS —
// the app's own transport resolves the same value.
const WS_URL = process.env.RDAW_E2E_WS_URL ?? "ws://127.0.0.1:8766";
const STEP_TICKS = 240;

const PROMPT = "Give me a dusty boom-bap drum pattern at 90 BPM with swing.";

// The starter kit's GM keys, same constants hero3.ts uses.
const KICK = 36;
const SNARE = 38;
const HAT_CLOSED = 42;

// What hero3 writes (0-based steps): kick on 1 and the "and" of 3 plus
// a ghost on step 11, snare on beats 2/4, closed hat on every 8th —
// 13 cells in all.
const BEAT: Array<[number, number]> = [
  [KICK, 0],
  [KICK, 8],
  [KICK, 10], // ghost
  [SNARE, 4],
  [SNARE, 12],
  ...[0, 2, 4, 6, 8, 10, 12, 14].map((s): [number, number] => [HAT_CLOSED, s]),
];

interface EngineFrame {
  id?: number;
  ok?: boolean;
  value?: unknown;
  error?: { message?: string };
}

/**
 * One request → one reply over a fresh WebSocket opened inside the page,
 * using the same frame shape WsTransport sends ({id, cmd|query, args}).
 * Lets the story ask the engine for truth without touching prod code.
 */
function engine(
  page: Page,
  req: { cmd?: string; query?: string; args: Record<string, unknown> },
): Promise<unknown> {
  return page.evaluate(
    ({ url, req }) =>
      new Promise<unknown>((resolve, reject) => {
        const ws = new WebSocket(url);
        const timer = setTimeout(() => {
          ws.close();
          reject(new Error("engine reply timeout"));
        }, 10_000);
        ws.onopen = () => ws.send(JSON.stringify({ id: 1, ...req }));
        ws.onerror = () => {
          clearTimeout(timer);
          reject(new Error(`websocket to ${url} failed`));
        };
        ws.onmessage = (ev) => {
          let msg: EngineFrame;
          try {
            msg = JSON.parse(String(ev.data)) as EngineFrame;
          } catch {
            return; // untrusted frame: ignore
          }
          if (msg.id !== 1) return; // pushes and other replies: not ours
          clearTimeout(timer);
          ws.close();
          if (msg.ok === true) resolve(msg.value);
          else reject(new Error(msg.error?.message ?? "engine error"));
        };
      }),
    { url: WS_URL, req },
  );
}

/**
 * The tool calls the scripted hero3 plan
 * (ui/src/agent/plans/hero3.ts) emits for this project — every call
 * becomes exactly one chip, so this is the exact count the turn must
 * render. Counted from the plan itself, not a literal, so a plan
 * change moves the expectation with it. The plan's dynamic steps read
 * the previous step's tool results; the real pre-turn get_context
 * reply stands in for them.
 */
const hero3ToolCalls = (contextReply: unknown): number => {
  const ctx: ScriptedStepContext = {
    lastToolResults: [contextReply],
    prompt: PROMPT,
  };
  return hero3Plan.reduce((total, step) => {
    const out = typeof step === "function" ? step(ctx) : step;
    return total + (out.toolCalls?.length ?? 0);
  }, 0);
};

test("agent boom-bap: Ctrl+K → scripted hero3 → beat appears → one Ctrl+Z removes it", async ({
  page,
}) => {
  await page.goto("/");

  // All specs share the run's one headless server: close any tx a
  // crashed turn left open (ignored when none is — new_project refuses
  // under an open tx), reset to the default project, and reload so the
  // mirror re-reads it.
  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} });
  await page.goto("/");

  // A fresh project opens on the Playlist home view — F6 for Steps.
  await page.keyboard.press("F6");
  await expect(page.getByTestId("step-grid")).toBeVisible();

  // Ctrl+K opens the docked panel straight into the prompt.
  await page.keyboard.press("Control+k");
  await expect(page.getByTestId("agent-panel")).toBeVisible();
  const prompt = page.getByTestId("agent-prompt");
  await expect(prompt).toBeFocused();

  // The scripted provider loads lazily (dev builds only) — wait for it
  // to join the picker, then pick the hero3 plan as the "model".
  const provider = page.getByTestId("agent-provider");
  await provider
    .locator('option[value="scripted"]')
    .waitFor({ state: "attached" });
  await provider.selectOption("scripted");
  const model = page.getByTestId("agent-model");
  await model.locator('option[value="hero3"]').waitFor({ state: "attached" });
  await model.selectOption("hero3");

  // The pre-turn snapshot the post-undo project must match exactly.
  const preTurn = (await engine(page, {
    query: "get_context",
    args: { full: true },
  })) as { project: unknown };

  await prompt.fill(PROMPT);
  await prompt.press("Enter");

  // The turn ends with the assistant reply persisted into the doc's
  // chat — the live draft carries data-live, the stored one doesn't.
  const reply = page.locator(
    '[data-testid="agent-message"][data-role="assistant"]:not([data-live])',
  );
  await expect(reply).toContainText("Laid down a boom-bap", {
    timeout: 30_000,
  });

  // Every tool call the plan emitted is exactly one chip — the count
  // comes from the plan itself so it can't drift — and none may be an
  // error (live errors carry .error; persisted error text starts "✗").
  const chips = reply.getByTestId("agent-chip");
  expect(await chips.count()).toBe(hero3ToolCalls(preTurn));
  await expect(page.locator('[data-testid="agent-chip"].error')).toHaveCount(0);
  await page.screenshot({ path: "test-results/screens/agent/chat-reply.png" });
  await expect(chips.filter({ hasText: "✗" })).toHaveCount(0);
  await expect(page.getByTestId("agent-error")).toHaveCount(0);

  // Engine truth: the one pattern now holds exactly the 13 hero3 notes.
  const ctx = (await engine(page, { query: "get_context", args: {} })) as {
    project: { patterns: Record<string, unknown> };
  };
  const patternIds = Object.keys(ctx.project.patterns ?? {});
  expect(patternIds).toHaveLength(1);
  const pat = (await engine(page, {
    query: "get_pattern",
    args: { pattern: patternIds[0] },
  })) as { pattern: { notes: Array<{ key: number; start: number }> } };
  const want = BEAT.map(([key, step]) => `${key}:${step * STEP_TICKS}`).sort();
  const got = pat.pattern.notes.map((n) => `${n.key}:${n.start}`).sort();
  expect(got).toEqual(want);

  // And the mirror drew them: exactly those cells are pressed.
  const activeCells = page.locator('.seq-cell[aria-pressed="true"]');
  await expect(activeCells).toHaveCount(BEAT.length);
  for (const [key, step] of BEAT) {
    await expect(page.getByTestId(`step-${key}-${step}`)).toHaveAttribute(
      "aria-pressed",
      "true",
    );
  }

  // The whole turn — every tool call inside begin_tx…end_tx — is ONE
  // undo step labeled "Agent:".
  const history = (await engine(page, {
    query: "undo_history",
    args: { limit: 20 },
  })) as { undo?: Array<{ label?: unknown }> };
  expect(String(history.undo?.[0]?.label ?? "")).toMatch(/^Agent:/);
  await expect(page.getByTestId("undo-button")).toBeEnabled();

  // Move focus off the prompt so Ctrl+Z is the app's undo, not the
  // textarea's — one press reverts the entire turn.
  await page.getByTestId("step-sequencer").focus();
  await page.keyboard.press("Control+z");

  await expect(activeCells).toHaveCount(0);
  const postUndo = (await engine(page, {
    query: "get_context",
    args: { full: true },
  })) as { project: unknown };
  expect(postUndo.project).toEqual(preTurn.project);
  await expect(page.getByTestId("undo-button")).toBeDisabled();

  // Chat commits under a non-undoable origin: the exchange survives.
  await expect(page.getByTestId("agent-message")).toHaveCount(2);
  await expect(reply).toContainText("Laid down a boom-bap");

  // The context gauge shows real token use after a turn; details open inline.
  await page.getByTestId("agent-context-toggle").click();
  await expect(page.getByTestId("agent-context-details")).toContainText("Chat (2 messages)");
  await page.getByTestId("agent-panel").screenshot({ path: "test-results/screens/agent/context.png" });
  // "Clear chat" (same as /clear) empties the chat in the core; the beat's undo stays.
  await page.getByTestId("agent-clear").click();
  await expect(page.getByTestId("agent-message")).toHaveCount(0);
  await expect(page.getByTestId("agent-empty")).toBeVisible();
  const chat = (await engine(page, { query: "get_chat", args: {} })) as { messages: unknown[] };
  expect(chat.messages).toHaveLength(0);

  // Leave the shared engine as found — fresh default project — so
  // later specs see their clean slate.
  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} });
});
