import { defineConfig, devices } from "@playwright/test";

export default defineConfig({
  testDir: "e2e",
  outputDir: "test-results",
  timeout: 240_000,
  expect: { timeout: 60_000 },
  workers: 1,
  reporter: "line",
  use: {
    actionTimeout: 15_000,
    ...devices["Desktop Chrome"],
    channel: "chrome",
    baseURL: process.env.DEPLY_E2E_URL ?? "",
    locale: "en-GB",
    viewport: { width: 1360, height: 900 },
    screenshot: "only-on-failure",
    launchOptions: { args: ["--host-resolver-rules=MAP *.localhost 127.0.0.1"] },
  },
});
