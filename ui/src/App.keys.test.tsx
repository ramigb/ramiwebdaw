import { cleanup, fireEvent, render } from "@solidjs/testing-library";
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
