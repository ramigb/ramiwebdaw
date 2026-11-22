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

describe("F6 step sequencer focus", () => {
  it("focuses and scrolls to the step sequencer via show", () => {
    const { transport, scrollIntoView, getByTestId } = renderApp();
    const spy = vi.spyOn(transport, "dispatch");

    const seq = getByTestId("step-sequencer");
    expect(document.activeElement).not.toBe(seq);

    fireEvent.keyDown(window, { key: "F6" });
    expect(document.activeElement).toBe(seq);
    expect(scrollIntoView).toHaveBeenCalledWith({ block: "nearest" });
    // F6 focuses Steps through the `show` command (core view state).
    expect(spy).toHaveBeenCalledWith({
      cmd: "show",
      args: { view: "steps" },
    });
  });

  it("still fires while an editable control has focus", () => {
    const { transport, getByTestId } = renderApp();
    const spy = vi.spyOn(transport, "dispatch");

    const input = getByTestId("tempo-input");
    input.focus();
    const seq = getByTestId("step-sequencer");

    fireEvent.keyDown(input, { key: "F6" });
    expect(document.activeElement).toBe(seq);
    expect(spy).toHaveBeenCalledWith({
      cmd: "show",
      args: { view: "steps" },
    });
  });

  it("ignores F6 with modifiers", () => {
    const { transport, scrollIntoView, getByTestId } = renderApp();
    const spy = vi.spyOn(transport, "dispatch");
    const seq = getByTestId("step-sequencer");

    fireEvent.keyDown(window, { key: "F6", ctrlKey: true });
    expect(document.activeElement).not.toBe(seq);
    expect(scrollIntoView).not.toHaveBeenCalled();
    expect(spy).not.toHaveBeenCalled();
  });
});

describe("view F-keys (F5/F6/F7/F9) never reach the webview", () => {
  // F5 is reload in browsers, F7 caret browsing — WebView2 honors
  // preventDefault on keydown for accelerator keys, so the app-level
  // capture listener cancels them and switches views instead. The
  // real WebView2 check is Rami's Windows run.
  const CASES = [
    ["F5", "playlist", "playlist"],
    ["F6", "steps", "step-sequencer"],
    ["F7", "piano", "piano-roll"],
    ["F9", "mixer", "mixer"],
  ] as const;

  for (const [key, view, testid] of CASES) {
    it(`${key} preventDefaults and switches to ${view} while a text input has focus`, async () => {
      const { transport, getByTestId, findByTestId } = renderApp();
      const spy = vi.spyOn(transport, "dispatch");
      const input = getByTestId("tempo-input");
      input.focus();

      const event = new KeyboardEvent("keydown", {
        key,
        cancelable: true,
        bubbles: true,
      });
      input.dispatchEvent(event);

      expect(event.defaultPrevented).toBe(true);
      expect(spy).toHaveBeenCalledWith({ cmd: "show", args: { view } });
      const el = await findByTestId(testid);
      await waitFor(() => expect(document.activeElement).toBe(el));
    });
  }

  for (const mod of [{ ctrlKey: true }, { altKey: true }]) {
    it(`F-keys with ${Object.keys(mod)[0]} stay un-intercepted`, () => {
      const { transport, getByTestId } = renderApp();
      const spy = vi.spyOn(transport, "dispatch");
      for (const key of ["F5", "F6", "F7", "F9"]) {
        const event = new KeyboardEvent("keydown", {
          key,
          cancelable: true,
          bubbles: true,
          ...mod,
        });
        getByTestId("tempo-input").dispatchEvent(event);
        expect(event.defaultPrevented).toBe(false);
      }
      expect(spy).not.toHaveBeenCalledWith(
        expect.objectContaining({ cmd: "show" }),
      );
    });
  }
});
