import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { FakeTransport } from "./transport/fake";

afterEach(cleanup);

const renderApp = () => {
  const scrollIntoView = vi.fn();
  Element.prototype.scrollIntoView = scrollIntoView;
  const transport = new FakeTransport();
  const utils = render(() => <App transport={transport} />);
  return { transport, scrollIntoView, ...utils };
};

/** view id → key hint on its tab → data-testid of the view root. */
const TABS = [
  { view: "playlist", key: "F5", target: "playlist" },
  { view: "steps", key: "F6", target: "step-sequencer" },
  { view: "piano", key: "F7", target: "piano-roll" },
  { view: "mixer", key: "F9", target: "mixer" },
] as const;

describe("view tabs", () => {
  it("shows one docked tab per main view, each tooltip naming its key", () => {
    const { getByTestId } = renderApp();
    for (const { view, key } of TABS) {
      const tab = getByTestId(`view-tab-${view}`);
      expect(tab.tagName).toBe("BUTTON");
      expect(tab.title).toContain(key);
    }
  });

  it("marks the default view's tab pressed before any show", () => {
    // The fake reports no `view` until the first `show`; the main view
    // falls back to Steps, so the Steps tab is the pressed one.
    const { getByTestId } = renderApp();
    expect(getByTestId("view-tab-steps").getAttribute("aria-pressed")).toBe(
      "true",
    );
  });

  it("clicking each tab dispatches show, renders the view and presses its tab", async () => {
    const { transport, getByTestId, findByTestId } = renderApp();
    const spy = vi.spyOn(transport, "dispatch");

    for (const { view, target } of TABS) {
      fireEvent.click(getByTestId(`view-tab-${view}`));
      expect(spy).toHaveBeenCalledWith({
        cmd: "show",
        args: { view },
      });
      // The mirror re-queries get_context after `show` reports changed —
      // the view and the pressed tab both follow it, never local state.
      await findByTestId(target);
      await waitFor(() =>
        expect(
          getByTestId(`view-tab-${view}`).getAttribute("aria-pressed"),
        ).toBe("true"),
      );
    }
  });

  it("moves focus to the activated view like the F-keys do", async () => {
    const { getByTestId, findByTestId } = renderApp();

    fireEvent.click(getByTestId("view-tab-mixer"));
    const mixer = await findByTestId("mixer");
    await waitFor(() => expect(document.activeElement).toBe(mixer));
  });
});
