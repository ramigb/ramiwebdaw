import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import type { DispatchResult } from "./transport";
import AgentPanel from "./AgentPanel";
import App from "./App";
import { keysChanged, MemoryKeyStore } from "./keys";
import type { CliRunner } from "./agent/cli";
import { FakeTransport } from "./transport/fake";

afterEach(cleanup);
beforeEach(() => localStorage.clear());

type WireCmd = { cmd: string; args: Record<string, unknown> };

const openPanel = (keyStore = new MemoryKeyStore()) => {
  const transport = new FakeTransport();
  const utils = render(() => (
    <AgentPanel transport={transport} open={() => true} keyStore={keyStore} />
  ));
  return { transport, keyStore, ...utils };
};

/** Poll until `cond` stops throwing (async transport + streaming). */
const waitFor = async (cond: () => void, tries = 400): Promise<void> => {
  for (let i = 0; i < tries; i++) {
    try {
      cond();
      return;
    } catch {
      await new Promise((r) => setTimeout(r, 5));
    }
  }
  cond();
};

const chatDispatches = (transport: FakeTransport, role?: string) =>
  vi
    .mocked(transport.dispatch)
    .mock.calls.filter(
      ([c]) => (c as unknown as WireCmd).cmd === "add_chat_message",
    )
    .map(([c]) => (c as unknown as WireCmd).args)
    .filter((a) => role === undefined || a.role === role);

describe("Ctrl+K", () => {
  it("opens the panel and focuses the prompt, then closes it", () => {
    const { getByTestId } = render(() => (
      <App transport={new FakeTransport()} />
    ));
    const panel = () => getByTestId("agent-panel");
    expect(panel().hasAttribute("data-collapsed")).toBe(true);

    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    expect(panel().hasAttribute("data-collapsed")).toBe(false);
    expect(document.activeElement).toBe(getByTestId("agent-prompt"));

    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    expect(panel().hasAttribute("data-collapsed")).toBe(true);
  });

  it("still closes from the prompt but does nothing inside other inputs", () => {
    const { getByTestId } = render(() => (
      <App transport={new FakeTransport()} />
    ));
    const collapsed = () =>
      getByTestId("agent-panel").hasAttribute("data-collapsed");

    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    expect(collapsed()).toBe(false);

    // Typing in the tempo field: Ctrl+K must not toggle the panel.
    const tempo = getByTestId("tempo-input");
    tempo.focus();
    fireEvent.keyDown(tempo, { key: "k", ctrlKey: true });
    expect(collapsed()).toBe(false);

    // In the agent prompt itself Ctrl+K still closes the panel.
    const prompt = getByTestId("agent-prompt");
    prompt.focus();
    fireEvent.keyDown(prompt, { key: "k", ctrlKey: true });
    expect(collapsed()).toBe(true);
  });
});

describe("agent panel", () => {
  it("runs the scripted demo plan: chips, streamed text, chat in the doc", async () => {
    const { transport, getByTestId, getAllByTestId } = openPanel();
    const dispatch = vi.spyOn(transport, "dispatch");

    // The scripted provider loads asynchronously (dev-only dynamic import).
    const provider = getByTestId("agent-provider") as HTMLSelectElement;
    await waitFor(() => {
      expect(
        [...provider.options].map((o) => o.value).includes("scripted"),
      ).toBe(true);
    });
    fireEvent.change(provider, { target: { value: "scripted" } });
    expect((getByTestId("agent-model") as HTMLSelectElement).value).toBe(
      "demo",
    );

    const prompt = getByTestId("agent-prompt") as HTMLTextAreaElement;
    fireEvent.input(prompt, { target: { value: "set it to 100" } });
    fireEvent.click(getByTestId("agent-send"));

    // The streamed assistant reply lands as a message; the set_tempo tool
    // call is a chip under it.
    await waitFor(() => {
      const texts = getAllByTestId("agent-message").map(
        (m) => m.textContent ?? "",
      );
      expect(texts.some((t) => t.includes("Tempo set to 100."))).toBe(true);
    });
    await waitFor(() => {
      const chips = getAllByTestId("agent-chip").map(
        (c) => c.textContent ?? "",
      );
      expect(
        chips.some((c) => c.includes("set tempo") || c.includes("100")),
      ).toBe(true);
    });

    // Both halves of the exchange went through add_chat_message.
    await waitFor(() => {
      expect(chatDispatches(transport)).toHaveLength(2);
    });
    expect(chatDispatches(transport, "user")).toHaveLength(1);
    expect(chatDispatches(transport, "assistant")).toHaveLength(1);
    expect(chatDispatches(transport, "user")[0].text).toBe("set it to 100");

    // The user prompt is a message too (chat lives in the doc).
    const texts = getAllByTestId("agent-message").map(
      (m) => m.textContent ?? "",
    );
    expect(texts.some((t) => t.includes("set it to 100"))).toBe(true);

    // The turn is over: Send is back and nothing is running.
    expect(getByTestId("agent-send")).toBeTruthy();
    expect(
      dispatch.mock.calls.some(
        ([c]) => (c as unknown as WireCmd).cmd === "begin_tx",
      ),
    ).toBe(true);
    expect(
      dispatch.mock.calls.some(
        ([c]) => (c as unknown as WireCmd).cmd === "end_tx",
      ),
    ).toBe(true);
  });

  it("loads chat history from the doc on open", async () => {
    const { transport, getAllByTestId } = openPanel();
    await transport.dispatch({
      cmd: "add_chat_message",
      args: { role: "user", text: "older question" },
    });
    await transport.dispatch({
      cmd: "add_chat_message",
      args: {
        role: "assistant",
        text: "older answer",
        chips: ["Set tempo to 90 BPM"],
      },
    });
    await waitFor(() => {
      const texts = getAllByTestId("agent-message").map(
        (m) => m.textContent ?? "",
      );
      expect(texts.some((t) => t.includes("older question"))).toBe(true);
      expect(texts.some((t) => t.includes("older answer"))).toBe(true);
    });
  });

  it("Stop aborts a running turn and the panel returns to idle", async () => {
    const { transport, getByTestId, queryByTestId } = openPanel();
    const original = transport.dispatch.bind(transport);
    let release!: () => void;
    const gate = new Promise<DispatchResult>((res) => {
      release = () => res({ ok: true, value: {}, changed: true });
    });
    vi.spyOn(transport, "dispatch").mockImplementation((cmd, opts) =>
      (cmd as unknown as WireCmd).cmd === "set_tempo"
        ? gate
        : original(cmd, opts),
    );

    const provider = getByTestId("agent-provider") as HTMLSelectElement;
    await waitFor(() => {
      expect(
        [...provider.options].map((o) => o.value).includes("scripted"),
      ).toBe(true);
    });
    fireEvent.change(provider, { target: { value: "scripted" } });
    fireEvent.input(getByTestId("agent-prompt"), {
      target: { value: "go" },
    });
    fireEvent.click(getByTestId("agent-send"));

    // The turn is running while the set_tempo dispatch hangs.
    await waitFor(() => {
      expect(getByTestId("agent-stop")).toBeTruthy();
    });
    fireEvent.click(getByTestId("agent-stop"));

    // Let the in-flight tool dispatch settle so the loop can close its tx.
    release();
    await waitFor(() => {
      expect(queryByTestId("agent-stop")).toBeNull();
    });
    expect(getByTestId("agent-send")).toBeTruthy();
  });

  it("points to Settings when no key is saved, and notices a key saved there", async () => {
    const keyStore = new MemoryKeyStore();
    const onOpenSettings = vi.fn();
    const transport = new FakeTransport();
    const { getByTestId, queryByTestId } = render(() => (
      <AgentPanel transport={transport} open={() => true} keyStore={keyStore} onOpenSettings={onOpenSettings} />
    ));
    await waitFor(() => {
      expect(getByTestId("agent-key-state").textContent).toContain("No Anthropic key yet");
    });
    expect(queryByTestId("agent-key")).toBeNull();
    fireEvent.click(getByTestId("agent-open-keys"));
    expect(onOpenSettings).toHaveBeenCalled();

    await keyStore.set("anthropic", "sk-secret-123");
    keysChanged();
    await waitFor(() => {
      expect(queryByTestId("agent-key-state")).toBeNull();
    });
    expect(document.body.innerHTML).not.toContain("sk-secret-123");
  });

  it("shows an inline error when a key-needing provider has no key", async () => {
    const { transport, getByTestId } = openPanel(new MemoryKeyStore());
    const dispatch = vi.spyOn(transport, "dispatch");

    fireEvent.input(getByTestId("agent-prompt"), {
      target: { value: "make a beat" },
    });
    fireEvent.click(getByTestId("agent-send"));

    await waitFor(() => {
      expect(getByTestId("agent-error").textContent).toContain("Couldn't");
      // The raw provider hint (apiKey field name) stays on the
      // title tooltip only — never rendered.
      expect(getByTestId("agent-error").title).toMatch(/apiKey/);
    });
    // The turn never started: no chat message was appended.
    expect(chatDispatches(transport)).toHaveLength(0);
    expect(getByTestId("agent-send")).toBeTruthy();
  });
});

describe("CLI agents (Claude Code / Codex on this computer)", () => {
  const runner = (installed: boolean): CliRunner => ({
    list: async () => [
      { id: "claude", label: "Claude Code", installed },
      { id: "codex", label: "Codex CLI", installed: false },
    ],
    start: async (_o, onLine) => {
      onLine(JSON.stringify({ type: "assistant", message: { content: [{ type: "tool_use", id: "t1", name: "mcp__rdaw__set_tempo", input: { bpm: 85 } }] } }));
      onLine(JSON.stringify({ type: "user", message: { content: [{ type: "tool_result", tool_use_id: "t1", content: "{}" }] } }));
      onLine(JSON.stringify({ type: "assistant", message: { content: [{ type: "text", text: "Tempo set." }] } }));
      return { code: 0, stderr: "" };
    },
    stop: async () => {},
  });

  it("picks Claude Code, needs no key, and saves its reply in the chat", async () => {
    const transport = new FakeTransport();
    vi.spyOn(transport, "dispatch");
    const r = runner(true);
    const start = vi.spyOn(r, "start");
    const { getByTestId, queryByTestId } = render(() => (
      <AgentPanel transport={transport} open={() => true} keyStore={new MemoryKeyStore()} cliRunner={r} />
    ));
    const select = getByTestId("agent-provider") as HTMLSelectElement;
    await waitFor(() => expect(select.querySelector('option[value="cli:claude"]')).not.toBeNull());
    fireEvent.change(select, { target: { value: "cli:claude" } });
    await waitFor(() => expect(getByTestId("agent-cli-note").textContent).toContain("your own subscription"));
    expect(queryByTestId("agent-key-state")).toBeNull();
    expect((getByTestId("agent-model") as HTMLInputElement).value).toBe("sonnet");
    expect((getByTestId("agent-effort") as HTMLSelectElement).value).toBe("");
    fireEvent.change(getByTestId("agent-effort"), { target: { value: "high" } });

    fireEvent.input(getByTestId("agent-prompt"), { target: { value: "slower please" } });
    fireEvent.click(getByTestId("agent-send"));
    await waitFor(() => expect(chatDispatches(transport, "assistant")).toHaveLength(1));
    expect(chatDispatches(transport, "assistant")[0]).toMatchObject({
      text: "Tempo set.",
      chips: ["Set tempo to 85 BPM"],
    });
    expect(start.mock.calls[0][0]).toMatchObject({ model: "sonnet", effort: "high" });
  });

  it("says plainly when the CLI is not installed", async () => {
    const { getByTestId } = render(() => (
      <AgentPanel transport={new FakeTransport()} open={() => true} keyStore={new MemoryKeyStore()} cliRunner={runner(false)} />
    ));
    const select = getByTestId("agent-provider") as HTMLSelectElement;
    await waitFor(() => expect(select.querySelector('option[value="cli:codex"]')).not.toBeNull());
    fireEvent.change(select, { target: { value: "cli:codex" } });
    await waitFor(() => expect(getByTestId("agent-cli-note").textContent).toContain("isn't installed"));
    expect(getByTestId("agent-status").textContent).toBe("Not installed");
  });

  it("Codex's own model list fills the model dropdown, its default picked", async () => {
    const r: CliRunner = {
      ...runner(true),
      list: async () => [
        { id: "codex", label: "Codex CLI", installed: true, models: ["gpt-a", "gpt-b"], defaultModel: "gpt-b" },
      ],
    };
    const { getByTestId } = render(() => (
      <AgentPanel transport={new FakeTransport()} open={() => true} keyStore={new MemoryKeyStore()} cliRunner={r} />
    ));
    const select = getByTestId("agent-provider") as HTMLSelectElement;
    await waitFor(() => expect(select.querySelector('option[value="cli:codex"]')).not.toBeNull());
    fireEvent.change(select, { target: { value: "cli:codex" } });
    await waitFor(() => expect(getByTestId("agent-model").tagName).toBe("SELECT"));
    const model = getByTestId("agent-model") as HTMLSelectElement;
    expect([...model.options].map((o) => o.value)).toEqual(["gpt-a", "gpt-b"]);
    expect(model.value).toBe("gpt-b");
  });

  it("finds a CLI installed after the app started (Check again)", async () => {
    let installed = false;
    const r: CliRunner = { ...runner(true), list: async () => [{ id: "claude", label: "Claude Code", installed }] };
    const { getByTestId } = render(() => (
      <AgentPanel transport={new FakeTransport()} open={() => true} keyStore={new MemoryKeyStore()} cliRunner={r} />
    ));
    const select = getByTestId("agent-provider") as HTMLSelectElement;
    await waitFor(() => expect(select.querySelector('option[value="cli:claude"]')).not.toBeNull());
    fireEvent.change(select, { target: { value: "cli:claude" } });
    await waitFor(() => expect(getByTestId("agent-status").textContent).toBe("Not installed"));
    installed = true;
    fireEvent.click(getByTestId("agent-cli-recheck"));
    await waitFor(() => expect(getByTestId("agent-cli-note").textContent).toContain("your own subscription"));
  });
});


describe("context gauge and /clear", () => {
  it("/clear empties the chat without sending anything to the model", async () => {
    const { transport } = openPanel();
    await transport.dispatch({ cmd: "add_chat_message", args: { role: "user", text: "make a beat" } } as never);
    await transport.dispatch({ cmd: "add_chat_message", args: { role: "assistant", text: "Done." } } as never);
    // Reopen so the panel reads the seeded chat.
    cleanup();
    const utils = render(() => (
      <AgentPanel transport={transport} open={() => true} keyStore={new MemoryKeyStore()} />
    ));
    await waitFor(() => expect(utils.queryAllByTestId("agent-message")).toHaveLength(2));
    const dispatch = vi.spyOn(transport, "dispatch");

    const prompt = utils.getByTestId("agent-prompt") as HTMLTextAreaElement;
    fireEvent.input(prompt, { target: { value: "/clear" } });
    fireEvent.click(utils.getByTestId("agent-send"));

    await waitFor(() => expect(utils.queryAllByTestId("agent-message")).toHaveLength(0));
    const cmds = dispatch.mock.calls.map(([c]) => (c as unknown as WireCmd).cmd);
    expect(cmds).toEqual(["clear_chat"]);
    expect(prompt.value).toBe("");
  });

  it("shows an estimated context size and its breakdown", async () => {
    const { getByTestId } = openPanel();
    const toggle = getByTestId("agent-context-toggle");
    expect(toggle.textContent).toMatch(/Context ~[\d.]+k tokens/);
    fireEvent.click(toggle);
    const details = getByTestId("agent-context-details").textContent ?? "";
    expect(details).toContain("Instructions");
    expect(details).toContain("Tools");
    expect(details).toContain("Chat (0 messages)");
    expect((getByTestId("agent-clear") as HTMLButtonElement).disabled).toBe(true);
  });
});
