import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { withBusyLock } from "./busyLock";
import { FakeTransport } from "./transport/fake";
import type { DispatchResult, Transport } from "./transport";

afterEach(cleanup);

describe("lock-down", () => {
  it("shows the banner and swallows keys until the job ends", async () => {
    const transport = new FakeTransport();
    const { getByTestId, queryByTestId } = render(() => <App transport={transport} />);
    const spy = vi.spyOn(transport, "dispatch");

    // A heavy command still running (the lock signal is app-wide).
    let finish!: (r: DispatchResult) => void;
    const slow: Transport = {
      dispatch: () => new Promise((r) => (finish = r)),
      query: () => Promise.resolve(null),
      onChange: () => () => {},
    };
    const done = withBusyLock(slow).dispatch({ cmd: "export_mix", args: {} } as never);
    expect(getByTestId("busy-lock-label").textContent).toBe("Exporting the mix…");

    fireEvent.keyDown(window, { key: "z", ctrlKey: true });
    expect(spy).not.toHaveBeenCalled();

    finish({ ok: true, value: {}, changed: false });
    await done;
    expect(queryByTestId("busy-lock")).toBeNull();
    fireEvent.keyDown(window, { key: "z", ctrlKey: true });
    expect(spy).toHaveBeenCalledWith({ cmd: "undo", args: {} });
  });
});
