/**
 * Tier 2 smoke tests (npm run e2e:wallets): the live site with the real Phantom, Solflare and
 * Backpack extensions, one project per wallet (--project phantom|solflare|backpack). See
 * flows.spec.ts and the README's Testing section. Not part of CI: it spends devnet SOL from the
 * e2e treasury and runs on the Mac, always headless (no window, no prompt, no person needed).
 *
 * PREDICANT_WALLETS_OUT: where reports, traces, screenshots and summaries go
 * (default test-results/e2e-wallets).
 */
import { defineConfig } from "@playwright/test";
import { join } from "node:path";

// Lets the tests see the extensions' own service-worker requests (their simulation calls).
process.env.PW_EXPERIMENTAL_SERVICE_WORKER_NETWORK_EVENTS = "1";

const OUT = process.env.PREDICANT_WALLETS_OUT ?? join(import.meta.dirname, "..", "test-results", "e2e-wallets");

export default defineConfig({
  testDir: ".",
  testMatch: /\.spec\.ts$/,
  outputDir: join(OUT, "artifacts"),
  // One wallet at a time: each project funds its own wallet and drives its own browser.
  workers: 1,
  fullyParallel: false,
  retries: 0,
  timeout: 240_000,
  expect: { timeout: 15_000 },
  reporter: [
    ["list"],
    ["json", { outputFile: join(OUT, "report.json") }],
    ["html", { outputFolder: join(OUT, "html"), open: "never" }],
  ],
  use: { actionTimeout: 30_000, screenshot: "only-on-failure" },
  projects: [{ name: "phantom" }, { name: "solflare" }, { name: "backpack" }],
});
