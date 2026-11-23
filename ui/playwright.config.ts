import { defineConfig, devices } from "@playwright/test";

// Drives the real UI (Vite) against the real core (`rdaw-headless --ws`).
// Ports 8766/5174 keep clear of a dev session on 8765/5173.
export default defineConfig({
  testDir: "e2e",
  workers: 1,
  retries: 0,
  reporter: "list",
  use: {
    baseURL: "http://127.0.0.1:5174",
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
        "node -e \"for (const d of ['target/e2e-taste','target/e2e-taste-b','target/e2e-settings','target/e2e-settings-b']) require('fs').rmSync(d,{recursive:true,force:true})\" && node ui/e2e/fixtures/make-capture-input.mjs && cargo run -q -p rdaw-headless -- --ws 127.0.0.1:8766 --fake-input target/e2e-capture-input.wav --net-local-only",
      cwd: "..",
      env: {
        RDAW_TASTE_DIR: "target/e2e-taste",
        RDAW_SETTINGS_DIR: "target/e2e-settings",
      },
      // Ready when it prints its listen line: the ws server rejects HTTP probes.
      wait: { stdout: /listening ws:\/\// },
      timeout: 300_000,
      reuseExistingServer: false,
    },
    {
      // Second headless for the M15 multiplayer story: page B joins it
      // via ?ws=ws://127.0.0.1:8767 (ui/e2e/multiplayer.spec.ts).
      // --net-local-only keeps the iroh endpoint on 127.0.0.1 — no
      // relays, nothing leaves the machine.
      command:
        "cargo run -q -p rdaw-headless -- --ws 127.0.0.1:8767 --net-local-only",
      cwd: "..",
      env: {
        RDAW_TASTE_DIR: "target/e2e-taste-b",
        RDAW_SETTINGS_DIR: "target/e2e-settings-b",
      },
      wait: { stdout: /listening ws:\/\// },
      timeout: 300_000,
      reuseExistingServer: false,
    },
    {
      command: "npx vite --port 5174 --strictPort",
      env: { VITE_RDAW_WS: "ws://127.0.0.1:8766" },
      url: "http://127.0.0.1:5174",
      reuseExistingServer: false,
    },
  ],
});
