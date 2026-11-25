import { afterEach, expect, it, vi } from "vitest";
import { render } from "solid-js/web";
import PluginControls from "./PluginControls";
import type { Transport } from "./transport";

let dispose: (() => void) | undefined;
afterEach(() => {
  dispose?.();
  document.body.innerHTML = "";
});

const flush = () => new Promise((r) => setTimeout(r, 0));

function mount(reply: unknown) {
  const dispatch = vi.fn((_cmd: unknown) =>
    Promise.resolve({ ok: true, value: {} }),
  );
  const transport = {
    dispatch,
    query: () => Promise.resolve(reply),
  } as unknown as Transport;
  dispose = render(
    () => (
      <PluginControls
        transport={transport}
        id="e1"
        name="Squash"
        readOnly={false}
        version={1}
      />
    ),
    document.body,
  );
  return dispatch;
}

const byId = (id: string) =>
  document.querySelector<HTMLElement>(`[data-testid="${id}"]`);

it("a ready plugin opens its window and commits a slider on release", async () => {
  const dispatch = mount({
    status: "ready",
    message: "",
    has_window: true,
    total_params: 1,
    params: [
      { id: "7", name: "Gain", value: 1, display: "0 dB", default: 1 },
      "garbage",
    ],
  });
  await flush();
  byId("plugin-open-e1")!.click();
  expect(dispatch).toHaveBeenLastCalledWith({
    cmd: "open_plugin",
    args: { id: "e1" },
  });
  const slider = byId("plugin-param-e1-7") as HTMLInputElement;
  slider.value = "0.25";
  slider.dispatchEvent(new Event("input", { bubbles: true }));
  expect(dispatch).toHaveBeenCalledTimes(1);
  slider.dispatchEvent(new Event("change", { bubbles: true }));
  expect(dispatch).toHaveBeenLastCalledWith({
    cmd: "set_plugin_param",
    args: { id: "e1", param: "7", value: 0.25 },
  });
});

it("a peer's plugin offers Allow; a missing one only explains itself", async () => {
  const dispatch = mount({ status: "blocked", message: "Someone else added it." });
  await flush();
  byId("plugin-allow-e1")!.click();
  expect(dispatch).toHaveBeenLastCalledWith({
    cmd: "allow_plugin",
    args: { id: "e1" },
  });
  dispose?.();
  document.body.innerHTML = "";
  mount({ status: "missing", message: "Squash is not installed." });
  await flush();
  expect(byId("plugin-message-e1")!.textContent).toContain("not installed");
  expect(document.querySelector("button")).toBeNull();
});
