/**
 * The first-run hint's "Steps" word is a real button that takes a
 * first-time user to Steps through the exact same `show` command the
 * Steps view tab and the F6 key use — view changes are core state,
 * never a local signal.
 */
import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { FakeTransport } from "./transport/fake";

afterEach(cleanup);
beforeEach(() => localStorage.clear());

describe("first-run hint Steps link", () => {
  it("sends the same view-change call the Steps view tab sends", async () => {
    const transport = new FakeTransport();
    const { getByTestId } = render(() => <App transport={transport} />);
    await waitFor(() => getByTestId("first-run-hint"));
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.click(getByTestId("first-run-hint-steps"));
    expect(spy).toHaveBeenCalledWith({
      cmd: "show",
      args: { view: "steps" },
    });

    // Parity check: the Steps view tab sends the identical call.
    spy.mockClear();
    fireEvent.click(getByTestId("view-tab-steps"));
    expect(spy).toHaveBeenCalledWith({
      cmd: "show",
      args: { view: "steps" },
    });
  });

  it("the Steps link is a labeled button, not a plain span", async () => {
    const { getByTestId } = render(() => (
      <App transport={new FakeTransport()} />
    ));
    await waitFor(() => getByTestId("first-run-hint"));
    const link = getByTestId("first-run-hint-steps");
    expect(link.tagName).toBe("BUTTON");
    expect(link.getAttribute("type")).toBe("button");
    expect(link.getAttribute("title")).toBe("Open the Steps view (F6)");
  });
});
