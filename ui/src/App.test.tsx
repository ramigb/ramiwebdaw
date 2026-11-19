import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { afterEach, describe, expect, it } from "vitest";
import App from "./App";
import { FakeTransport } from "./transport/fake";

afterEach(cleanup);

// FakeTransport keeps the shell tests deterministic: no real socket.
const renderApp = () => render(() => <App transport={new FakeTransport()} />);

describe("docked shell", () => {
  it("renders all six regions with the agent panel collapsed", () => {
    const { getByTestId } = renderApp();
    for (const id of [
      "transport-bar",
      "browser-panel",
      "main-view",
      "detail-strip",
      "history-scrubber",
      "agent-panel",
    ]) {
      expect(getByTestId(id)).toBeTruthy();
    }
    expect(getByTestId("agent-panel").hasAttribute("data-collapsed")).toBe(
      true,
    );
  });

  it("toggles the agent panel with the button and with Ctrl+K", () => {
    const { getByTestId, getByRole } = renderApp();
    const collapsed = () =>
      getByTestId("agent-panel").hasAttribute("data-collapsed");
    const toggle = getByRole("button", { name: "Agent" });

    fireEvent.click(toggle);
    expect(collapsed()).toBe(false);
    expect(toggle.getAttribute("aria-expanded")).toBe("true");

    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    expect(collapsed()).toBe(true);

    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    expect(collapsed()).toBe(false);
  });
});
