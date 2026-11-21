import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { FakeTransport } from "./transport/fake";

afterEach(cleanup);

const renderApp = () => {
  const transport = new FakeTransport();
  const utils = render(() => <App transport={transport} />);
  const input = utils.getByTestId("tempo-input") as HTMLInputElement;
  return { transport, input, ...utils };
};

const typeTempo = (input: HTMLInputElement, value: string) => {
  fireEvent.input(input, { target: { value } });
};

describe("tempo field", () => {
  it("shows the core's default tempo once the mirror loads", async () => {
    const { input } = renderApp();
    await waitFor(() => expect(input.value).toBe("90"));
  });

  it("dispatches set_tempo once on Enter, never per keystroke", async () => {
    const { transport, input } = renderApp();
    const spy = vi.spyOn(transport, "dispatch");
    await waitFor(() => expect(input.value).toBe("90"));

    typeTempo(input, "1");
    typeTempo(input, "12");
    typeTempo(input, "120");
    expect(spy).not.toHaveBeenCalled();

    fireEvent.keyDown(input, { key: "Enter" });
    // The history scrubber also refetches list_history on each change —
    // count the edit command only.
    expect(
      spy.mock.calls.filter(
        ([c]) => (c as { cmd?: string }).cmd === "set_tempo",
      ),
    ).toHaveLength(1);
    expect(spy).toHaveBeenCalledWith({ cmd: "set_tempo", args: { bpm: 120 } });

    // After the commit the field reads the mirror, not the draft.
    await waitFor(() => expect(input.value).toBe("120"));
  });

  it("commits on blur too", async () => {
    const { transport, input } = renderApp();
    const spy = vi.spyOn(transport, "dispatch");
    await waitFor(() => expect(input.value).toBe("90"));

    typeTempo(input, "150");
    fireEvent.focusOut(input);
    expect(spy).toHaveBeenCalledWith({ cmd: "set_tempo", args: { bpm: 150 } });
    await waitFor(() => expect(input.value).toBe("150"));
  });

  it("shows the core's error inline when a tempo is rejected", async () => {
    const { input, getByTestId, queryByTestId } = renderApp();
    await waitFor(() => expect(input.value).toBe("90"));

    typeTempo(input, "500");
    fireEvent.keyDown(input, { key: "Enter" });

    await waitFor(() =>
      expect(getByTestId("tempo-error").textContent).toContain("40"),
    );
    expect(getByTestId("tempo-error").textContent).toContain("300");
    // The field reverts to the mirror's tempo.
    await waitFor(() => expect(input.value).toBe("90"));

    // Typing again clears the message.
    typeTempo(input, "100");
    await waitFor(() => expect(queryByTestId("tempo-error")).toBeNull());
  });
});

describe("undo/redo", () => {
  it("Ctrl+Z undoes a tempo change; Ctrl+Shift+Z and Ctrl+Y redo it", async () => {
    const { input } = renderApp();
    await waitFor(() => expect(input.value).toBe("90"));

    typeTempo(input, "120");
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => expect(input.value).toBe("120"));

    fireEvent.keyDown(window, { key: "z", ctrlKey: true });
    await waitFor(() => expect(input.value).toBe("90"));

    fireEvent.keyDown(window, { key: "z", ctrlKey: true, shiftKey: true });
    await waitFor(() => expect(input.value).toBe("120"));

    fireEvent.keyDown(window, { key: "z", ctrlKey: true });
    await waitFor(() => expect(input.value).toBe("90"));

    fireEvent.keyDown(window, { key: "y", ctrlKey: true });
    await waitFor(() => expect(input.value).toBe("120"));
  });

  it("does not undo while focus is in an input", async () => {
    const { input } = renderApp();
    await waitFor(() => expect(input.value).toBe("90"));

    typeTempo(input, "120");
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => expect(input.value).toBe("120"));

    // Ctrl+Z targeted at the field is left for the browser, not the app.
    fireEvent.keyDown(input, { key: "z", ctrlKey: true });
    await Promise.resolve();
    expect(input.value).toBe("120");

    fireEvent.keyDown(window, { key: "z", ctrlKey: true });
    await waitFor(() => expect(input.value).toBe("90"));
  });

  it("buttons dispatch undo/redo and disable per can_undo/can_redo", async () => {
    const { input, getByTestId } = renderApp();
    const undo = getByTestId("undo-button") as HTMLButtonElement;
    const redo = getByTestId("redo-button") as HTMLButtonElement;

    await waitFor(() => expect(input.value).toBe("90"));
    expect(undo.disabled).toBe(true);
    expect(redo.disabled).toBe(true);

    typeTempo(input, "120");
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => expect(undo.disabled).toBe(false));

    fireEvent.click(undo);
    await waitFor(() => expect(input.value).toBe("90"));
    await waitFor(() => expect(redo.disabled).toBe(false));
    expect(undo.disabled).toBe(true);

    fireEvent.click(redo);
    await waitFor(() => expect(input.value).toBe("120"));
    expect(undo.disabled).toBe(false);
    expect(redo.disabled).toBe(true);
  });
});
