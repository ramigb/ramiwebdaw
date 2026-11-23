import { expect, test, type Page } from "@playwright/test";
import {
  engine,
  expectMenuInViewport,
  expectNoRawError,
} from "./firstTime.helpers";

// M15-9 story (done-when): two first-time users, each on their own
// headless peer in their own browser context. Page A rides the default
// peer (VITE_RDAW_WS → ws://127.0.0.1:8766), page B the second one via
// the ?ws= query param (ws.ts defaultWsUrl). A starts sharing through
// the Share panel, reads the ticket out of the ticket field like a
// user would; B pastes it under Join and confirms the "replaces your
// project" step. Then a step-cell click on either side must flip the
// same cell on the other page within 500 ms — remote imports push
// project_changed down the ws (crates/headless/src/ws.rs), the mirror
// re-queries, the cell's aria-pressed flips.
//
// Both headless run --net-local-only (playwright.config.ts): nothing
// leaves the machine. Peer B's engine() calls take the 8767 URL — the
// helper's optional third arg defaults to the shared WS_URL.
const WS_B_URL = "ws://127.0.0.1:8767";

/** Screenshot drop for this milestone: ui/test-results/screens/M15/. */
const M15_SCREEN_DIR = "test-results/screens/M15";

async function shotM15(page: Page, name: string): Promise<void> {
  await page.screenshot({ path: `${M15_SCREEN_DIR}/${name}.png` });
}

/** Reset one peer to its found state — no session, no tx, fresh
 * default project. Every step best-effort. */
async function resetPeer(page: Page, url: string): Promise<void> {
  await engine(page, { cmd: "leave", args: {} }, url).catch(() => {});
  await engine(page, { cmd: "end_tx", args: {} }, url).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} }, url).catch(() => {});
}

/** The avatar strip reports "(connecting…)" in the title until the
 * link is up — wait for the bare peer id. */
async function expectPeerConnected(page: Page): Promise<string> {
  const avatar = page.getByTestId("peer-avatar");
  await expect(avatar).toHaveCount(1, { timeout: 30_000 });
  await expect
    .poll(async () => (await avatar.getAttribute("title")) ?? "", {
      timeout: 30_000,
    })
    .not.toContain("connecting");
  const peer = await avatar.getAttribute("title");
  expect(peer, "peer avatar has a peer id title").toBeTruthy();
  return peer!;
}

/** Both pages must show the same aria-pressed on the cell before a
 * gesture is timed — the joiner's synced copy may still be filling. */
async function expectCellParity(
  a: Page,
  b: Page,
  testid: string,
): Promise<void> {
  await expect(async () => {
    const pa = await a.getByTestId(testid).getAttribute("aria-pressed");
    const pb = await b.getByTestId(testid).getAttribute("aria-pressed");
    expect(pa, `cell ${testid} exists on page A`).toBeTruthy();
    expect(pb, `cell ${testid} matches on page B`).toBe(pa);
  }).toPass({ timeout: 20_000, intervals: [50, 100, 250] });
}

test("two people jam: an edit in one browser shows up in the other within 500 ms", async ({
  browser,
}) => {
  test.setTimeout(120_000);
  const ctxA = await browser.newContext();
  const ctxB = await browser.newContext();
  const a = await ctxA.newPage();
  const b = await ctxB.newPage();
  try {
    // Clean slate on both peers — a crashed run may have left a
    // session or an open tx behind.
    await a.goto("/");
    await b.goto(`/?ws=${WS_B_URL}`);
    await resetPeer(a, "ws://127.0.0.1:8766");
    await resetPeer(b, WS_B_URL);
    await a.goto("/");
    await b.goto(`/?ws=${WS_B_URL}`);

    // A opens the Steps view through the visible tab (the default
    // view is the Playlist), then starts sharing from the Share
    // button and reads the ticket out of the field — UI only.
    await a.getByTestId("view-tab-steps").click();
    await expect(a.getByTestId("step-grid")).toBeVisible();
    await a.getByRole("button", { name: "Share project" }).click();
    await expect(a.getByTestId("share-popover")).toBeVisible();
    await expectMenuInViewport(a, a.getByTestId("share-popover"));
    await a.getByRole("button", { name: "Invite a friend" }).click();
    const ticketField = a.getByRole("textbox", { name: "Invite ticket" });
    await expect(ticketField).toBeVisible();
    await expect(ticketField).toHaveValue(/^rdaw1/, { timeout: 30_000 });
    const ticket = await ticketField.inputValue();
    await shotM15(a, "01-a-share-hosting-ticket");

    // B opens its own Share popover, pastes the ticket and confirms
    // the "replaces your project" step.
    await b.getByRole("button", { name: "Share project" }).click();
    await expect(b.getByTestId("share-popover")).toBeVisible();
    await expectMenuInViewport(b, b.getByTestId("share-popover"));
    await b.getByRole("textbox", { name: "Ticket to join" }).fill(ticket);
    await b.getByRole("button", { name: "Join session" }).click();
    await expect(b.getByTestId("join-confirm")).toBeVisible();
    await shotM15(b, "02-b-join-confirm");
    await b.getByRole("button", { name: "Join anyway" }).click();

    // Both pages now show the other peer's avatar — connected, not
    // "connecting…" — and each sees a different node id: each other.
    const peerSeenByA = await expectPeerConnected(a);
    const peerSeenByB = await expectPeerConnected(b);
    expect(
      peerSeenByA,
      "each page should see the other node, not itself",
    ).not.toBe(peerSeenByB);
    await shotM15(a, "03-a-session-peer");
    await shotM15(b, "04-b-session-peer");
    await expectNoRawError(a);
    await expectNoRawError(b);

    // Close the popovers (Esc) so nothing covers the grid, then B
    // opens Steps too — join reset its runtime view to the Playlist.
    await a.keyboard.press("Escape");
    await b.keyboard.press("Escape");
    await b.getByTestId("view-tab-steps").click();
    await expect(b.getByTestId("step-grid")).toBeVisible({
      timeout: 20_000,
    });

    // One cell, same on both pages (the synced doc is identical):
    // wait for parity, then time the gesture → remote DOM flip.
    const cellId = await a
      .locator(".seq-cell")
      .first()
      .getAttribute("data-testid");
    expect(cellId, "first step cell has a testid").toBeTruthy();
    await expectCellParity(a, b, cellId!);

    const beforeAB = await a.getByTestId(cellId!).getAttribute("aria-pressed");
    const wantAB = beforeAB === "true" ? "false" : "true";
    const t0 = Date.now();
    await a.getByTestId(cellId!).click();
    await b.waitForFunction(
      ([tid, want]) =>
        document
          .querySelector(`[data-testid="${tid}"]`)
          ?.getAttribute("aria-pressed") === want,
      [cellId!, wantAB],
      { timeout: 2_000, polling: 10 },
    );
    const dtAB = Date.now() - t0;
    console.log("M15 sync latency ms", dtAB);
    expect(dtAB).toBeLessThan(500);
    await shotM15(b, "05-b-sees-a-edit");

    // And the other direction: an edit on B lands on A just as fast.
    const cell2Id = await a
      .locator(".seq-cell")
      .nth(1)
      .getAttribute("data-testid");
    expect(cell2Id, "second step cell has a testid").toBeTruthy();
    await expectCellParity(a, b, cell2Id!);

    const beforeBA = await b.getByTestId(cell2Id!).getAttribute("aria-pressed");
    const wantBA = beforeBA === "true" ? "false" : "true";
    const t1 = Date.now();
    await b.getByTestId(cell2Id!).click();
    await a.waitForFunction(
      ([tid, want]) =>
        document
          .querySelector(`[data-testid="${tid}"]`)
          ?.getAttribute("aria-pressed") === want,
      [cell2Id!, wantBA],
      { timeout: 2_000, polling: 10 },
    );
    const dtBA = Date.now() - t1;
    console.log("M15 sync latency ms", dtBA);
    expect(dtBA).toBeLessThan(500);
    await shotM15(a, "06-a-sees-b-edit");

    // Follow: B presses Follow on A's peer row — the visible button
    // for the follow_peer command. A's view switches then carry B's
    // along; the same button stops following.
    await b.getByRole("button", { name: "Share project" }).click();
    const bPopover = b.getByTestId("share-popover");
    await expect(bPopover).toBeVisible();
    await expectMenuInViewport(b, bPopover);
    const bFollow = bPopover.getByTestId("peer-follow");
    await bFollow.click();
    await expect(bFollow).toHaveAttribute("aria-pressed", "true", {
      timeout: 5_000,
    });
    await b.keyboard.press("Escape");

    // A moves to the Mixer — B's view follows within a few presence
    // ticks (presence → apply_followed_view → project_changed push →
    // mirror re-queries get_context).
    await a.getByTestId("view-tab-mixer").click();
    await expect(async () => {
      await expect(b.getByTestId("view-tab-mixer")).toHaveAttribute(
        "aria-pressed",
        "true",
      );
    }).toPass({ timeout: 3_000 });
    await shotM15(b, "07-b-follows-a");

    // The same button stops following.
    await b.getByRole("button", { name: "Share project" }).click();
    await expect(bPopover).toBeVisible();
    await expectMenuInViewport(b, bPopover);
    await bFollow.click();
    await expect(bFollow).toHaveAttribute("aria-pressed", "false", {
      timeout: 5_000,
    });
    await b.keyboard.press("Escape");
    await expectNoRawError(a);
    await expectNoRawError(b);
  } finally {
    // Leave both headless as found — no session, no tx, a fresh
    // default project — even when the story failed halfway.
    await resetPeer(a, "ws://127.0.0.1:8766");
    await resetPeer(b, WS_B_URL);
    await ctxA.close().catch(() => {});
    await ctxB.close().catch(() => {});
  }
});
