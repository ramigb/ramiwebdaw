import { defineConfig, devices } from "@playwright/test";

// Drives the real UI (Vite) against the real core (`rdaw-headless --ws`).
// Ports 8766/5174 keep clear of a dev session on 8765/5173. check.sh can
// shard this config: every shard gets its own ports and scratch suffix.
const wsPort = Number(process.env.RDAW_E2E_WS_PORT ?? 8766);
const wsBPort = Number(process.env.RDAW_E2E_WS_B_PORT ?? 8767);
const vitePort = Number(process.env.RDAW_E2E_VITE_PORT ?? 5174);
const scratchSuffix = process.env.RDAW_E2E_SCRATCH_SUFFIX ?? "";
const tasteDir = `target/e2e-taste${scratchSuffix}`;
const tasteBDir = `target/e2e-taste-b${scratchSuffix}`;
const settingsDir = `target/e2e-settings${scratchSuffix}`;
const settingsBDir = `target/e2e-settings-b${scratchSuffix}`;
const captureInput = `target/e2e-capture-input${scratchSuffix}.wav`;
const headless =
  process.env.RDAW_E2E_HEADLESS_BIN ?? "cargo run -q -p rdaw-headless --";

export default defineConfig({
  testDir: "e2e",
  workers: 1,
  retries: 0,
  reporter: "list",
  use: {
    baseURL: `http://127.0.0.1:${vitePort}`,
  },
  projects: [{ name: "chromium", use: { ...devices["Desktop Chrome"] } }],
  webServer: [
    {
      // --fake-input replays the generated take from frame 0 on every
      // capture (WSL has no mic): one WAV serves the hum + beatbox
      // stories (ui/e2e/capture.spec.ts). Generated, never committed.
      // RDAW_TASTE_DIR keeps the taste store out of the real app-data
      // dir (C-268); RDAW_SETTINGS_DIR does the same for settings.json
      // (C-334). Both scratch dirs are cleared before every run.
      command:
        `node -e "for (const d of ['${tasteDir}','${tasteBDir}','${settingsDir}','${settingsBDir}']) require('fs').rmSync(d,{recursive:true,force:true})" && ` +
        `node ui/e2e/fixtures/make-capture-input.mjs ${captureInput} && ` +
        `${headless} --ws 127.0.0.1:${wsPort} --fake-input ${captureInput} --net-local-only`,
      cwd: "..",
      env: {
        RDAW_TASTE_DIR: tasteDir,
        RDAW_SETTINGS_DIR: settingsDir,
      },
      // Ready when it prints its listen line: a TCP probe to a closed port can
      // hang for a minute inside WSL, and the ws server rejects HTTP probes.
      wait: { stdout: /listening ws:\/\// },
      timeout: 300_000,
      reuseExistingServer: false,
    },
    {
      // Second headless for the M15 multiplayer story: page B joins it
      // via ?ws=ws://127.0.0.1:8767 (ui/e2e/multiplayer.spec.ts).
      // --net-local-only keeps the iroh endpoint on 127.0.0.1 — no
      // relays, nothing leaves the machine.
      command: `${headless} --ws 127.0.0.1:${wsBPort} --net-local-only`,
      cwd: "..",
      env: {
        RDAW_TASTE_DIR: tasteBDir,
        RDAW_SETTINGS_DIR: settingsBDir,
      },
      wait: { stdout: /listening ws:\/\// },
      timeout: 300_000,
      reuseExistingServer: false,
    },
    {
      command: `npx vite --host 127.0.0.1 --port ${vitePort} --strictPort`,
      env: { VITE_RDAW_WS: `ws://127.0.0.1:${wsPort}` },
      // No url probe here either: closed-loopback connects hang inside WSL.
      wait: { stdout: /ready in/ },
      reuseExistingServer: false,
    },
  ],
});
