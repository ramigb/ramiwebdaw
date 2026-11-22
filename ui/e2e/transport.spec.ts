import { expect, test } from "@playwright/test";

// The transport story against the live engine: `rdaw-headless --ws` runs a
// wall-clock NullOutput, so `play` really advances playhead_ticks and the
// rAF `get_transport` poll drives the position readout + playhead marker.
// `stop` freezes both. Settings → audio device shows the real
// `list_audio_devices` reply — empty on this audio-out-less build.
test("transport play → playhead moves → stop freezes it", async ({ page }) => {
  await page.goto("/");

  const position = page.getByTestId("position");
  const playhead = page.getByTestId("playhead");
  const playButton = page.getByRole("button", { name: "Play", exact: true });
  const stopButton = page.getByRole("button", { name: "Stop" });

  const positionText = () => position.textContent();
  const playheadLeft = () =>
    playhead.evaluate((el) => (el as HTMLElement).style.left);

  // The mirror has connected once the readout shows the 1.1.1 default.
  await expect(position).toHaveText("1.1.1");

  // Click Play: the readout and the marker leave their start values.
  const initialPos = await positionText();
  const initialLeft = await playheadLeft();
  await playButton.click();
  await expect(stopButton).toBeVisible();
  await expect.poll(positionText, { timeout: 5_000 }).not.toBe(initialPos);
  await expect.poll(playheadLeft, { timeout: 5_000 }).not.toBe(initialLeft);

  // Click Stop: the readout freezes (two reads ~300 ms apart are equal).
  await stopButton.click();
  await expect(playButton).toBeVisible();
  const frozenPos = await positionText();
  await page.waitForTimeout(300);
  expect(await positionText()).toBe(frozenPos);

  // Space toggles play/stop too — move focus off the button first so the
  // app-level shortcut (not native button activation) does the work.
  await page.getByTestId("main-view").click();
  await page.keyboard.press(" ");
  await expect(stopButton).toBeVisible();
  await expect.poll(positionText, { timeout: 5_000 }).not.toBe(frozenPos);

  await page.getByTestId("main-view").click();
  await page.keyboard.press(" ");
  await expect(playButton).toBeVisible();
  const frozenAgain = await positionText();
  await page.waitForTimeout(300);
  expect(await positionText()).toBe(frozenAgain);

  // Settings → audio device: this headless build has no audio-out, so the
  // real list_audio_devices reply is an empty list.
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await expect(page.getByTestId("audio-devices-empty")).toBeVisible();
});
