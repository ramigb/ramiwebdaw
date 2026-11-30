import { cleanup, fireEvent, render, waitFor, within } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { STUDIO_UI_PROMPT } from "./agent/a2ui";
import { FakeTransport } from "./transport/fake";

beforeEach(() => localStorage.clear());
afterEach(cleanup);

const block = STUDIO_UI_PROMPT.match(/```a2ui\n[\s\S]+?\n```/)![0];

describe("Agent Studio", () => {
  it("switches the mounted agent, retains its draft, and uses core playback", async () => {
    const transport = new FakeTransport();
    const dispatch = vi.spyOn(transport, "dispatch");
    const { getByTestId, getByRole, queryByTestId } = render(() => <App transport={transport} />);
    expect(queryByTestId("studio-session")).toBeNull();
    expect(getByTestId("agent-panel").hasAttribute("data-collapsed")).toBe(true);
    fireEvent.click(getByTestId("agent-buddy"));
    expect(within(getByTestId("agent-panel")).getByTestId("studio-mode-toggle")).toBeTruthy();
    fireEvent.click(getByTestId("studio-mode-toggle"));
    expect(getByTestId("studio-session")).toBeTruthy();
    expect(getByTestId("agent-panel").hasAttribute("data-collapsed")).toBe(false);
    const input = getByTestId("agent-prompt") as HTMLTextAreaElement;
    fireEvent.input(input, { target: { value: "Make a beat" } });
    fireEvent.click(getByTestId("studio-play"));
    await waitFor(() => expect(dispatch).toHaveBeenCalledWith({ cmd: "play", args: {} }));
    fireEvent.click(getByRole("button", { name: "Open full DAW" }));
    expect(queryByTestId("studio-session")).toBeNull();
    expect(getByTestId("agent-panel").hasAttribute("data-collapsed")).toBe(false);
    fireEvent.click(getByTestId("studio-mode-toggle"));
    expect(getByTestId("agent-prompt")).toBe(input);
    expect(input.value).toBe("Make a beat");
  });

  it("shows persisted assistant A2UI and only fills the composer on click", async () => {
    const transport = new FakeTransport();
    const dispatch = vi.spyOn(transport, "dispatch");
    await transport.dispatch({ cmd: "add_chat_message", args: { role: "assistant", text: "Choose the groove.\n" + block } });
    const { getByTestId, getByRole } = render(() => <App transport={transport} />);
    fireEvent.click(getByTestId("agent-buddy"));
    fireEvent.click(getByTestId("studio-mode-toggle"));
    await waitFor(() => expect(getByTestId("a2ui-surface")).toBeTruthy());
    const before = dispatch.mock.calls.length;
    fireEvent.click(getByRole("button", { name: "Laid back" }));
    expect((getByTestId("agent-prompt") as HTMLTextAreaElement).value).toBe("Make the drums more laid-back, keeping the melody.");
    expect(dispatch.mock.calls.length).toBe(before);
  });

  it("previews real history, prevents editing a preview, and returns to now", async () => {
    const transport = new FakeTransport();
    const dispatch = vi.spyOn(transport, "dispatch");
    await transport.dispatch({ cmd: "set_tempo", args: { bpm: 100 } });
    const { getByTestId, getByRole } = render(() => <App transport={transport} />);
    fireEvent.click(getByTestId("agent-buddy"));
    fireEvent.click(getByTestId("studio-mode-toggle"));
    const history = await transport.dispatch({ cmd: "list_history", args: { limit: 25 } });
    if (!history.ok) throw new Error("No history");
    const entry = (history.value as { entries: { id: string; message: string }[] }).entries[0];
    // Use the UI's actual history row rather than creating a synthetic version.
    const row = await waitFor(() => getByRole("button", { name: entry.message }));
    fireEvent.click(row);
    await waitFor(() => expect((getByTestId("agent-prompt") as HTMLTextAreaElement).disabled).toBe(true));
    expect(dispatch).toHaveBeenCalledWith({ cmd: "preview_moment", args: { moment: entry.id } });
    fireEvent.click(getByTestId("studio-mode-toggle"));
    expect((getByTestId("agent-prompt") as HTMLTextAreaElement).disabled).toBe(true);
    fireEvent.click(getByTestId("studio-mode-toggle"));
    fireEvent.click(within(getByTestId("studio-session")).getByRole("button", { name: "Back to now" }));
    await waitFor(() => expect((getByTestId("agent-prompt") as HTMLTextAreaElement).disabled).toBe(false));
  });
});
