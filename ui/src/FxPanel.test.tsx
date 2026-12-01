import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { FakeTransport } from "./transport/fake";
import type { Command } from "./transport";

afterEach(cleanup);

const dispatch = async (
  transport: FakeTransport,
  cmd: { cmd: string; args: Record<string, unknown> },
) => {
  const r = await transport.dispatch(cmd as Command);
  if (!r.ok) throw new Error(`seed dispatch failed: ${r.error.message}`);
  return r.value as Record<string, unknown>;
};

describe("tabbed detail strip and FX inspector", () => {
  it("switches between Instrument and FX tabs and opens an FX in the bottom dock", async () => {
    const transport = new FakeTransport();
    const { track_id } = await dispatch(transport, {
      cmd: "add_track",
      args: { kind: "instrument", name: "Massive" },
    });
    const track = track_id as string;
    const { effect_id: eqId } = await dispatch(transport, {
      cmd: "add_effect",
      args: { track, kind: "eq" },
    });
    const { effect_id: compId } = await dispatch(transport, {
      cmd: "add_effect",
      args: { track, kind: "compressor" },
    });
    const eq = eqId as string;
    const comp = compId as string;

    const { getByTestId, queryByTestId } = render(() => (
      <App transport={transport} />
    ));
    await dispatch(transport, { cmd: "show", args: { view: "mixer" } });
    await waitFor(() => getByTestId("mixer"));

    // Starts on Instrument tab.
    expect(
      getByTestId("detail-tab-instrument").getAttribute("aria-selected"),
    ).toBe("true");
    expect(getByTestId("detail-tab-fx").getAttribute("aria-selected")).toBe(
      "false",
    );
    expect(queryByTestId("fx-panel")).toBeNull();

    // Clicking FX edit button in Mixer opens it in the bottom detail strip's FX tab.
    fireEvent.click(getByTestId(`fx-edit-${eq}`));
    await waitFor(() => getByTestId(`fx-inspector-${eq}`));
    expect(getByTestId("detail-tab-fx").getAttribute("aria-selected")).toBe(
      "true",
    );
    expect(getByTestId("detail-tab-fx-name").textContent).toBe("EQ");
    // Controls live inside detail-strip, not inside the narrow mixer strip.
    expect(
      getByTestId("detail-strip").contains(
        getByTestId(`fx-param-${eq}-hpf_hz`),
      ),
    ).toBe(true);
    expect(
      getByTestId(`strip-${track}`).contains(
        getByTestId(`fx-param-${eq}-hpf_hz`),
      ),
    ).toBe(false);

    // Chain pill switches directly to Compressor on the same strip.
    fireEvent.click(getByTestId(`fx-chain-pill-${comp}`));
    await waitFor(() => getByTestId(`fx-inspector-${comp}`));
    expect(getByTestId("detail-tab-fx-name").textContent).toBe("Compressor");
    expect(getByTestId(`fx-sidechain-${comp}`)).toBeTruthy();

    // Switching to Instrument tab hides FX panel while preserving selection badge.
    fireEvent.click(getByTestId("detail-tab-instrument"));
    expect(
      getByTestId("detail-tab-instrument").getAttribute("aria-selected"),
    ).toBe("true");
    expect(queryByTestId("fx-panel")).toBeNull();
    expect(getByTestId("detail-tab-fx-name").textContent).toBe("Compressor");

    // Switching back to FX tab restores Compressor inspector.
    fireEvent.click(getByTestId("detail-tab-fx"));
    await waitFor(() => getByTestId(`fx-inspector-${comp}`));
  });

  it("an EQ knob drag previews through preview_param and commits once", async () => {
    const transport = new FakeTransport();
    const { track_id } = await dispatch(transport, {
      cmd: "add_track",
      args: { kind: "instrument", name: "Keys" },
    });
    const track = track_id as string;
    const { effect_id } = await dispatch(transport, {
      cmd: "add_effect",
      args: { track, kind: "eq" },
    });
    const eq = effect_id as string;

    const { getByTestId } = render(() => <App transport={transport} />);
    await dispatch(transport, { cmd: "show", args: { view: "mixer" } });
    await waitFor(() => getByTestId("mixer"));
    fireEvent.click(getByTestId(`fx-edit-${eq}`));
    const knob = (await waitFor(() =>
      getByTestId(`fx-param-${eq}-hpf_hz`),
    )) as HTMLInputElement;
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.input(knob, { target: { value: "120" } });
    fireEvent.input(knob, { target: { value: "180" } });
    const previews = spy.mock.calls.filter(
      ([c]) => (c as { cmd?: string }).cmd === "preview_param",
    );
    expect(previews.length).toBeGreaterThan(0);
    expect(previews[0][0]).toEqual({
      cmd: "preview_param",
      args: {
        target: {
          kind: "effect_param",
          track,
          effect: eq,
          param: "hpf_hz",
        },
        value: 120,
      },
    });
    expect(
      spy.mock.calls.filter(
        ([c]) => (c as { cmd?: string }).cmd === "set_effect_param",
      ),
    ).toHaveLength(0);

    fireEvent.change(knob, { target: { value: "180" } });
    // Held through the command round-trip instead of bouncing back to the
    // stale mirrored hpf_hz value first.
    expect(knob.value).toBe("180");
    expect(knob.closest(".knob-control")?.textContent).toContain("180 Hz");
    await waitFor(() =>
      expect(
        spy.mock.calls.filter(
          ([c]) => (c as { cmd?: string }).cmd === "set_effect_param",
        ),
      ).toHaveLength(1),
    );
  });

  it("shows quick-pick FX pills when opening the FX tab with no FX selected", async () => {
    const transport = new FakeTransport();
    const { getByTestId } = render(() => <App transport={transport} />);
    await waitFor(() => getByTestId("detail-tab-fx"));

    fireEvent.click(getByTestId("detail-tab-fx"));
    await waitFor(() => getByTestId("fx-panel-empty"));

    // Default project has Reverb, Delay, and Master Limiter quick-pick pills.
    const quickBtn = getByTestId("fx-panel-empty").querySelector(
      "[data-testid^='fx-quick-']",
    );
    expect(quickBtn).not.toBeNull();
    fireEvent.click(quickBtn!);
    await waitFor(() =>
      expect(
        getByTestId("fx-panel").querySelector("[data-testid^='fx-inspector-']"),
      ).not.toBeNull(),
    );
  });
});
