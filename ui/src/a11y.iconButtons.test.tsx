/**
 * The tooltips sweep, proven: every icon-only <button> (its visible
 * content is only an icon, so textContent is empty) carries BOTH a
 * non-empty aria-label and a non-empty title. The rule lives in
 * test/iconButtonScan.ts so the Playwright first-run stories reuse it.
 * The scan renders the whole shell on FakeTransport and visits each
 * docked view plus the open agent/settings panels — the instrument
 * panel in the detail strip is covered on every pass.
 */
import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import App from "./App";
import { findUnlabeledIconButtons } from "./test/iconButtonScan";
import { FakeTransport } from "./transport/fake";
import type { Command } from "./transport";

afterEach(cleanup);
beforeEach(() => localStorage.clear());

const dispatch = async (
  transport: FakeTransport,
  cmd: { cmd: string; args: Record<string, unknown> },
) => {
  const r = await transport.dispatch(cmd as Command);
  if (!r.ok) throw new Error(`seed dispatch failed: ${r.error.message}`);
  return r.value as Record<string, unknown>;
};

const scan = (where: string) => {
  const bad = findUnlabeledIconButtons(document.body);
  expect(
    bad,
    `${where}: ${bad.length} icon-only button(s) missing aria-label/title:\n${bad.join("\n")}`,
  ).toEqual([]);
};

describe("icon-only buttons are labeled", () => {
  it("every view, the agent and settings panels pass the scan", async () => {
    const transport = new FakeTransport();
    // The default project's Drums track — the instrument panel shows it.
    await dispatch(transport, {
      cmd: "add_track",
      args: { kind: "instrument", instrument_preset: "starter_kit" },
    });
    const utils = render(() => <App transport={transport} />);
    const { getByTestId, getByRole } = utils;

    // Steps is the default view — the first scan also covers the
    // transport bar, browser, instrument panel and history bar.
    await waitFor(() => getByTestId("step-sequencer"));
    scan("Steps view");

    for (const [view, testid] of [
      ["piano", "piano-roll"],
      ["playlist", "playlist"],
      ["mixer", "mixer"],
    ] as const) {
      await dispatch(transport, { cmd: "show", args: { view } });
      await waitFor(() => getByTestId(testid));
      scan(`${view} view`);
    }

    // Bottom detail strip FX tab: empty quick-pick state + active inspector.
    fireEvent.click(getByTestId("detail-tab-fx"));
    await waitFor(() => getByTestId("fx-panel-empty"));
    scan("FX tab empty");
    const firstQuick = getByTestId("fx-panel-empty").querySelector<HTMLElement>(
      "[data-testid^='fx-quick-']",
    );
    expect(firstQuick).not.toBeNull();
    fireEvent.click(firstQuick!);
    await waitFor(() =>
      getByTestId("fx-panel").querySelector("[data-testid^='fx-inspector-']"),
    );
    scan("FX tab active");
    fireEvent.click(getByTestId("detail-tab-instrument"));

    // Playlist's docked pickers: the "+ Automation" target list and
    // the color palette hide more icon-only buttons until opened.
    await dispatch(transport, { cmd: "show", args: { view: "playlist" } });
    await waitFor(() => getByTestId("playlist"));
    const addLane = document.querySelector<HTMLElement>(
      "[data-testid^='track-add-lane-']",
    );
    const swatch = document.querySelector<HTMLElement>(
      "[data-testid^='track-color-']",
    );
    expect(addLane).not.toBeNull();
    expect(swatch).not.toBeNull();
    fireEvent.click(addLane!);
    await waitFor(() =>
      document.querySelector("[data-testid^='track-lane-picker-']"),
    );
    fireEvent.click(swatch!);
    await waitFor(() =>
      document.querySelector("[data-testid^='track-palette-'][data-color]"),
    );
    scan("Playlist pickers open");

    // The agent panel (Ctrl+K) and the Settings panel (gear) share
    // the right dock — scan each while open.
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    await waitFor(() =>
      expect(getByTestId("agent-panel").hasAttribute("data-collapsed")).toBe(
        false,
      ),
    );
    scan("Agent panel open");
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });

    fireEvent.click(getByRole("button", { name: "Settings" }));
    await waitFor(() =>
      expect(getByTestId("settings-panel").hasAttribute("data-collapsed")).toBe(
        false,
      ),
    );
    scan("Settings panel open");
  });
});

describe("first-run hint", () => {
  it("shows by default and dismiss hides it + sets localStorage", async () => {
    const utils = render(() => <App transport={new FakeTransport()} />);
    const { getByTestId, queryByTestId } = utils;
    await waitFor(() => getByTestId("step-sequencer"));

    const hint = getByTestId("first-run-hint");
    expect(hint.textContent).toContain(
      "Open Steps (F6) and click steps to make a beat · Shift+D to roll the dice · Ctrl+K to ask the agent",
    );

    fireEvent.click(getByTestId("first-run-hint-dismiss"));
    expect(queryByTestId("first-run-hint")).toBeNull();
    expect(localStorage.getItem("rdaw.hint.dismissed")).toBe("1");

    // Dismissal is a UI preference: a remount stays hidden.
    utils.unmount();
    const again = render(() => <App transport={new FakeTransport()} />);
    await waitFor(() => again.getByTestId("step-sequencer"));
    expect(again.queryByTestId("first-run-hint")).toBeNull();
    again.unmount();
  });
});
