import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import type { DispatchResult } from "./transport";
import AgentPanel from "./AgentPanel";
import App from "./App";
import { MemoryKeyStore } from "./keys";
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

  it("saves keys through the KeyStore and never renders the key back", async () => {
    const keyStore = new MemoryKeyStore();
    const { getByTestId } = openPanel(keyStore);

    const input = getByTestId("agent-key") as HTMLInputElement;
    fireEvent.input(input, { target: { value: "sk-secret-123" } });
    fireEvent.click(getByTestId("agent-key-save"));

    await waitFor(() => {
      expect(getByTestId("agent-key-state").textContent).toContain("Key saved");
    });
    await expect(keyStore.get("anthropic")).resolves.toBe("sk-secret-123");
    // The input is cleared and the key never appears anywhere in the DOM.
    expect(input.value).toBe("");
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
