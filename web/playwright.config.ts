/**
 * End-to-end tests (npm run e2e): Chromium against the demo build (VITE_MOCK=1,
 * fixtures and a simulated keeper, no network), served by vite preview. Each test
 * freezes the clock (e2e/fixtures.ts), so prices, countdowns and screenshots
 * repeat exactly. Screenshot baselines are Linux renders: see e2e/docker.sh.
 */
import { defineConfig, devices } from "@playwright/test";

const PORT = Number(process.env.PREDICANT_E2E_PORT ?? 4797);
const CI = !!process.env.CI;

export default defineConfig({
  testDir: "e2e",
  snapshotPathTemplate: "{testDir}/__screenshots__/{testFileName}/{arg}{ext}",
  fullyParallel: true,
  forbidOnly: CI,
  retries: CI ? 1 : 0,
  workers: CI ? 2 : undefined,
  reporter: CI ? [["list"], ["html", { open: "never" }]] : [["list"]],
  timeout: 45_000,
  // Renders in the pinned image repeat pixel for pixel, so the allowance is small: a new
  // button on a dark ground changes only ~1,000 pixels, which a ratio of the page would miss.
  expect: { toHaveScreenshot: { maxDiffPixels: 200, animations: "disabled", caret: "hide" } },
  use: {
    baseURL: `http://127.0.0.1:${PORT}`,
    // Dates on the page are in the viewer's zone and locale: pin both.
    timezoneId: "UTC",
    locale: "en-US",
    trace: "retain-on-failure",
    screenshot: "only-on-failure",
  },
  projects: [{ name: "chromium", use: { ...devices["Desktop Chrome"], viewport: { width: 1440, height: 900 } } }],
  webServer: {
    // PREDICANT_E2E_PREBUILT=1: dist-e2e is already built (e2e/docker.sh builds it outside the container).
    command: `${process.env.PREDICANT_E2E_PREBUILT ? "" : "npx vite build --outDir dist-e2e --emptyOutDir && "}node e2e/serve.mjs dist-e2e ${PORT}`,
    env: { VITE_MOCK: "1" },
    url: `http://127.0.0.1:${PORT}`,
    reuseExistingServer: !CI,
    timeout: 180_000,
  },
});
