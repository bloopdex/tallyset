import { defineConfig, devices } from "@playwright/test";

const port = Number(process.env.TALLYSET_E2E_PORT ?? 18470);
process.env.TALLYSET_E2E_PORT = String(port);

// Needs `npm run build` (web/dist) and `cargo build -p tallyset-cli` first; e2e/server.ts starts the server.
export default defineConfig({
  testDir: "e2e",
  globalSetup: "./e2e/server.ts",
  timeout: 120_000,
  retries: 0,
  workers: 1,
  reporter: process.env.CI ? [["list"], ["html", { open: "never" }]] : "list",
  use: { baseURL: `http://127.0.0.1:${port}`, trace: "retain-on-failure", actionTimeout: 15_000, ...devices["Desktop Chrome"] },
});
