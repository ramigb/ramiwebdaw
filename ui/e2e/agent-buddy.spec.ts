import { expect, test, type Page } from "@playwright/test";
import { cleanup, engine, freshDefaultProject, WS_URL } from "./firstTime.helpers";

// Rami: "something cute that shows an agent is doing edits, built in or
// through MCP". The buddy naps next to the Agent button; an agent-origin
// edit (what an MCP client sends) wakes it, it says what happened and a
// violet glow lands on what changed. A person's own edit leaves it napping.

test.afterEach(async ({ page }) => cleanup(page));

/** One command over a fresh socket, tagged with an origin like MCP edits are. */
function dispatchAs(page: Page, origin: "agent" | "user", cmd: string, args: Record<string, unknown>) {
  return page.evaluate(
    ({ url, origin, cmd, args }) =>
      new Promise<unknown>((resolve, reject) => {
        const ws = new WebSocket(url);
        ws.onopen = () => ws.send(JSON.stringify({ id: 1, cmd, args, origin }));
        ws.onerror = () => reject(new Error("ws failed"));
        ws.onmessage = (ev) => {
          const m = JSON.parse(String(ev.data)) as { id?: number; ok?: boolean; value?: unknown };
          if (m.id !== 1) return;
          ws.close();
          if (m.ok === true) resolve(m.value);
          else reject(new Error(String(ev.data)));
        };
      }),
    { url: WS_URL, origin, cmd, args },
  );
}

test("the agent buddy wakes up for agent edits, not for mine", async ({ page }) => {
  await freshDefaultProject(page);
  await page.keyboard.press("F5");
  const buddy = page.getByTestId("agent-buddy");
  await expect(buddy).toHaveAttribute("data-state", "idle");

  const ctx = (await engine(page, { query: "get_context", args: {} })) as {
    project: { tracks: { id: string }[] };
  };
  const track = ctx.project.tracks[0].id;

  // My own edit: the buddy keeps napping.
  await dispatchAs(page, "user", "set_track_mute", { track, mute: true });
  await expect(page.getByTestId(`track-mute-${track}`)).toHaveAttribute("aria-pressed", "true");
  await page.waitForTimeout(400);
  await expect(buddy).toHaveAttribute("data-state", "idle");

  // An agent edit (an MCP client): it hops, says so, and the track glows.
  await dispatchAs(page, "agent", "rename_track", { track, name: "Agent Drums" });
  await expect(buddy).toHaveAttribute("data-state", "working");
  await expect(page.getByTestId("agent-buddy-say")).not.toBeEmpty();
  await expect(page.getByTestId("agent-touch").first()).toBeAttached();
  await page.waitForTimeout(700); // the glow lands just after the spark
  await page.screenshot({ path: "test-results/screens/agent/buddy-working.png" });
  // …and naps again a moment later.
  await expect(buddy).toHaveAttribute("data-state", "idle", { timeout: 6000 });

  // The buddy lives in the Agent button: it opens the panel; the empty
  // chat offers examples.
  await buddy.click();
  await expect(page.getByTestId("agent-panel")).toBeVisible();
  await expect(page.getByTestId("agent-empty")).toBeVisible();
  await page.getByTestId("agent-example").first().click();
  await expect(page.getByTestId("agent-prompt")).not.toHaveValue("");
  await page.screenshot({ path: "test-results/screens/agent/panel-empty.png" });
});
