import { defineConfig, devices } from "@playwright/test";

const ADDRESS = "http://localhost:4199";

export default defineConfig({
  testDir: "screenshots",
  outputDir: "test-results/screenshots",
  reporter: "line",
  use: {
    ...devices["Desktop Chrome"],
    channel: "chrome",
    baseURL: ADDRESS,
    viewport: { width: 1280, height: 800 },
    deviceScaleFactor: 1.5,
    timezoneId: "Europe/Warsaw",
  },
  webServer: { command: "npx vite preview --port 4199 --strictPort", url: ADDRESS },
});
