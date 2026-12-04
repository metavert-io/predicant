/**
 * Live end-to-end tests (npm run e2e:live): Chromium drives the deployed web app
 * (PREDICANT_E2E_URL, default https://predicant.metavert.io) with a test wallet
 * (e2e-live/wallet.ts) against devnet and the live gateway: real simulation,
 * real transactions, real confirmations. One fresh wallet per run, funded from
 * the e2e treasury and swept back at the end (e2e-live/global.ts). Serial, one
 * worker, no retries: the live site is never load-tested and a flaky send is a
 * finding, not noise.
 */
import { defineConfig, devices } from "@playwright/test";

const URL = (process.env.PREDICANT_E2E_URL ?? "https://predicant.metavert.io").replace(/\/+$/, "");

export default defineConfig({
  testDir: "e2e-live",
  outputDir: "test-results-live",
  fullyParallel: false,
  workers: 1,
  retries: 0,
  forbidOnly: !!process.env.CI,
  reporter: [["list"], ["html", { open: "never", outputFolder: "playwright-report-live" }]],
  // Devnet confirmations, batch clearing and the keeper take their time.
  timeout: 240_000,
  expect: { timeout: 30_000 },
  globalSetup: "./e2e-live/global-setup.ts",
  globalTeardown: "./e2e-live/global-teardown.ts",
  use: {
    baseURL: URL,
    // Always headless, in a throwaway profile, and never touching the OS keychain or password
    // store, so no window, keychain or permission prompt can appear on the machine running it.
    headless: true,
    launchOptions: { args: ["--use-mock-keychain", "--password-store=basic"] },
    timezoneId: "UTC",
    locale: "en-US",
    trace: "retain-on-failure",
    screenshot: "on",
    video: "retain-on-failure",
    actionTimeout: 30_000,
    navigationTimeout: 45_000,
  },
  projects: [{ name: "chromium", use: { ...devices["Desktop Chrome"], viewport: { width: 1440, height: 900 } } }],
});
