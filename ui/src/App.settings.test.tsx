import { readFileSync } from "node:fs";
import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { afterEach, describe, expect, it } from "vitest";
import App from "./App";
import { FakeTransport } from "./transport/fake";

// The project ships no @types/node — the fs call is declared
// structurally, the same approach e2e/node.d.ts takes.
declare module "node:fs" {
  export function readFileSync(path: string, encoding: "utf8"): string;
}

// Vitest stubs CSS imports, so the dock geometry is read off the real
// stylesheet from disk (vitest's cwd is ui/) — jsdom has no layout to
// measure pixels anyway.
const appCss = readFileSync("src/app.css", "utf8");

afterEach(cleanup);

const renderApp = () => render(() => <App transport={new FakeTransport()} />);

const collapsed = (el: HTMLElement) => el.hasAttribute("data-collapsed");

/** The `.app` grid-template-areas rows, each as a list of area names —
 * jsdom has no layout, so the dock geometry is read off the sheet. */
const gridRows = () => {
  const block = /grid-template-areas:\s*([^;]+);/.exec(appCss)?.[1] ?? "";
  return [...block.matchAll(/"([^"]+)"/g)].map((m) => m[1].split(/\s+/));
};

describe("settings center dock", () => {
  it("settings opens as a docked center view inside main-view", () => {
    const { getByTestId, getByRole } = renderApp();
    const panel = getByTestId("settings-panel");

    fireEvent.click(getByRole("button", { name: "Settings" }));
    expect(collapsed(panel)).toBe(false);

    // Settings docks inside the center main-view (never a floating window).
    expect(panel.dataset.dock).toBe("main");
    expect(getByTestId("agent-panel").dataset.dock).toBe("side");
    expect(getByTestId("main-view").contains(panel)).toBe(true);

    // The grid keeps its standard docked layout (no separate settings row).
    const rows = gridRows();
    const mainRow = rows.find((r) => r.includes("main"));
    expect(mainRow).toBeTruthy();
    expect(mainRow).toContain("side");
    expect(rows.flat()).not.toContain("settings");
  });

  it("settings and agent panel can toggle independently and view tabs close settings", () => {
    const { getByTestId, getByRole } = renderApp();
    const agentPanel = getByTestId("agent-panel");
    const settingsPanel = getByTestId("settings-panel");
    const agentToggle = getByRole("button", { name: "Agent" });
    const settingsToggle = getByRole("button", { name: "Settings" });

    fireEvent.click(agentToggle);
    expect(collapsed(agentPanel)).toBe(false);
    expect(agentToggle.getAttribute("aria-expanded")).toBe("true");

    fireEvent.click(settingsToggle);
    expect(collapsed(settingsPanel)).toBe(false);
    expect(settingsToggle.getAttribute("aria-expanded")).toBe("true");
    // Agent lives in the right side dock, so it stays open.
    expect(collapsed(agentPanel)).toBe(false);

    // Pressing F6 / clicking a view tab closes Settings and shows the view.
    fireEvent.keyDown(window, { key: "F6" });
    expect(collapsed(settingsPanel)).toBe(true);
    expect(settingsToggle.getAttribute("aria-expanded")).toBe("false");
  });

  it("settings close button closes it", () => {
    const { getByTestId, getByRole } = renderApp();
    const panel = getByTestId("settings-panel");
    const toggle = getByRole("button", { name: "Settings" });

    fireEvent.click(toggle);
    expect(collapsed(panel)).toBe(false);

    fireEvent.click(getByRole("button", { name: "Close settings" }));
    expect(collapsed(panel)).toBe(true);
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
  });

  it("Escape inside the panel closes it and returns focus to the gear", () => {
    const { getByTestId, getByRole } = renderApp();
    const panel = getByTestId("settings-panel");
    const toggle = getByRole("button", { name: "Settings" });

    fireEvent.click(toggle);
    expect(collapsed(panel)).toBe(false);

    fireEvent.keyDown(panel, { key: "Escape" });
    expect(collapsed(panel)).toBe(true);
    expect(document.activeElement).toBe(toggle);
  });
});
