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
      // dir (C-268); the scratch dir is cleared before every run.
      command:
        'node -e "require(\'fs\').rmSync(\'target/e2e-taste\',{recursive:true,force:true})" && node ui/e2e/fixtures/make-capture-input.mjs && cargo run -q -p rdaw-headless -- --ws 127.0.0.1:8766 --fake-input target/e2e-capture-input.wav',
      cwd: "..",
      env: { RDAW_TASTE_DIR: "target/e2e-taste" },
      // Ready when it prints its listen line: the ws server rejects HTTP probes.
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
