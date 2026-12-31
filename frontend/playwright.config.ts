import { defineConfig } from "@playwright/test";
import { existsSync } from "node:fs";
const systemChrome = "C:/Program Files/Google/Chrome/Application/chrome.exe";
export default defineConfig({
  testDir: "tests",
  workers: 1,
  timeout: 20000,
  use: {
    headless: true,
    serviceWorkers: "block",
    launchOptions: {
      executablePath:
        process.env.CHROME_BIN ||
        (existsSync(systemChrome) ? systemChrome : undefined),
    },
  },
});
