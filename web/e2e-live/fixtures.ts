/**
 * Fixtures for the live tests. Every test gets a page with the test wallet
 * registered (connected on load unless the test says otherwise) and, when it
 * ends, these checks, whatever the flow:
 *   - no uncaught error in the page;
 *   - no browser error report: POST /v1/telemetry/client is intercepted (and
 *     answered here, so a test's failure never lands on the live Health page);
 *   - no failed send: every POST /v1/tx/send answered 2xx;
 *   - no error toast or error panel left on screen.
 * Each test's network use (gateway requests, the browser's RPC calls) is added
 * to a per-run tally that teardown prints as the run's cost.
 */
import { appendFileSync, mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { expect, test as base, type Page, type Request } from "@playwright/test";
import { Keypair, PublicKey } from "@solana/web3.js";
import { fundCash, ledger, loadTreasury, rpcCalls, rpcUrl, runWalletAt } from "./fund";
import { gw } from "./live";
import { loadState, STATE_FILE, type RunState } from "./run-state";
import { installTestWallet, type TestWallet } from "./wallet";

export const TALLY_FILE = join(dirname(STATE_FILE), "tally.jsonl");

export interface ClientReport {
  action?: string;
  phase?: string;
  error?: string;
  error_name?: string;
}

export interface Watch {
  pageErrors: string[];
  reports: ClientReport[];
  failedSends: string[];
  /** Signatures sent through the gateway's relay. */
  sends: number;
  /** Relay refusals with 422 ("send it through RPC yourself"): the app's designed fallback, not a failure. */
  declined: string[];
  /** Failures a test recognised as a known bug and tolerated (it annotates them). */
  knownSeen: number;
}

interface Fixtures {
  run: RunState;
  runKeypair: Keypair;
  /** Set before `page` is first used to start disconnected. */
  autoConnect: boolean;
  wallet: TestWallet;
  watch: Watch;
}

const RPC_HOST = (() => {
  try {
    return new URL(process.env.PREDICANT_E2E_PAGE_RPC ?? "https://api.devnet.solana.com").host;
  } catch {
    return "api.devnet.solana.com";
  }
})();

export const test = base.extend<Fixtures>({
  run: async ({}, use) => use(loadState()),
  runKeypair: async ({ run }, use) => use(runWalletAt(loadTreasury(), run.lane, run.index)),
  autoConnect: [true, { option: true }],
  watch: async ({}, use) => use({ pageErrors: [], reports: [], failedSends: [], sends: 0, declined: [], knownSeen: 0 }),
  wallet: [
    async ({ page, runKeypair, autoConnect }, use) => {
      const w = await installTestWallet(page, runKeypair, { rpcUrl: rpcUrl(), autoConnect });
      // The first-visit welcome has a test of its own (01-connect); elsewhere it's already been seen.
      if (autoConnect) await page.addInitScript((a) => localStorage.setItem("predicant.seenWallets", JSON.stringify([a])), w.address);
      await use(w);
    },
    { auto: true },
  ],
  page: async ({ page, watch }, use, testInfo) => {
    // The operator's token lifts the gateway's per-address rate limits for test traffic
    // (every run from the operator's machine shares one address). It goes only to this
    // site's own gateway routes, never to the RPC or any other host.
    const opsToken = process.env.PREDICANT_OPS_TOKEN?.trim();
    if (opsToken) {
      const origin = new URL(process.env.PREDICANT_E2E_URL ?? "https://predicant.metavert.io").origin;
      await page.route(
        (u) => u.origin === origin && /^\/(v1|witness)\//.test(u.pathname),
        (route) => route.fallback({ headers: { ...route.request().headers(), "x-ops-token": opsToken } }),
      );
    }
    const tally = { gateway: 0, gatewayByPath: {} as Record<string, number>, browserRpc: 0, browserRpcByMethod: {} as Record<string, number> };
    page.on("pageerror", (e) => watch.pageErrors.push(e.message));
    page.on("request", (r: Request) => {
      const u = new URL(r.url());
      if (u.pathname.startsWith("/v1/")) {
        tally.gateway++;
        const key = `${r.method()} ${u.pathname.replace(/\/[1-9A-HJ-NP-Za-km-z]{32,44}(?=\/|$)/g, "/{key}")}`;
        tally.gatewayByPath[key] = (tally.gatewayByPath[key] ?? 0) + 1;
      } else if (u.host === RPC_HOST && r.method() === "POST") {
        try {
          const b = r.postDataJSON();
          for (const x of Array.isArray(b) ? b : [b]) {
            tally.browserRpc++;
            tally.browserRpcByMethod[x.method] = (tally.browserRpcByMethod[x.method] ?? 0) + 1;
          }
        } catch {
          tally.browserRpc++;
        }
      }
    });
    page.on("response", async (res) => {
      const u = new URL(res.url());
      if (u.pathname === "/v1/tx/send" && res.request().method() === "POST") {
        watch.sends++;
        const line = `${res.status()} ${(await res.text().catch(() => "")).slice(0, 300)}`;
        if (res.status() === 422) watch.declined.push(line);
        else if (res.status() >= 300) watch.failedSends.push(line);
      }
    });
    await page.route("**/v1/telemetry/client", async (route) => {
      try {
        watch.reports.push(JSON.parse(route.request().postData() ?? "{}"));
      } catch {
        watch.reports.push({ error: route.request().postData() ?? "" });
      }
      await route.fulfill({ status: 202, contentType: "application/json", body: '{"ok":true}' });
    });
    const consoleErrors: string[] = [];
    page.on("console", (m) => {
      if (m.type() === "error") consoleErrors.push(m.text().slice(0, 500));
    });
    // Every toast as it appears (they leave after a few seconds; a failure's words are evidence).
    const toasts: string[] = [];
    await page.exposeBinding("__predicantE2eToast", (_s, t: string) => void toasts.push(t));
    await page.addInitScript(() => {
      const seen = new WeakSet<Element>();
      const report = (window as unknown as { __predicantE2eToast: (t: string) => void }).__predicantE2eToast;
      new MutationObserver(() => {
        for (const el of Array.from(document.querySelectorAll('[role="alert"], [role="status"]'))) {
          if (seen.has(el) || !el.textContent?.trim()) continue;
          seen.add(el);
          report(`${el.getAttribute("role")}: ${el.textContent.trim().slice(0, 400)}`);
        }
      }).observe(document, { subtree: true, childList: true, characterData: true });
    });
    await use(page);
    await testInfo.attach("live-evidence.json", {
      contentType: "application/json",
      body: JSON.stringify({ reports: watch.reports, failedSends: watch.failedSends, relayDeclined: watch.declined, pageErrors: watch.pageErrors, toasts, consoleErrors }, null, 2),
    });
    if (testInfo.status !== testInfo.expectedStatus) {
      console.log(`evidence for "${testInfo.title}": ${JSON.stringify({ reports: watch.reports, failedSends: watch.failedSends, toasts: toasts.filter((t) => t.startsWith("alert")) })}`);
    }
    mkdirSync(dirname(TALLY_FILE), { recursive: true });
    // helperRpc is this worker's running total of the helpers' calls (teardown keeps each worker's last).
    appendFileSync(TALLY_FILE, JSON.stringify({ test: testInfo.title, worker: process.pid, ...tally, helperRpc: { ...rpcCalls }, ledger: { ...ledger } }) + "\n");
  },
});

/** The checks every test ends with (call it last, after the flow's own assertions). */
export async function expectClean(page: Page, watch: Watch): Promise<void> {
  // A report leaves on a later tick: give it a moment.
  await page.waitForTimeout(500);
  expect(watch.pageErrors, "uncaught errors in the page").toEqual([]);
  expect(watch.reports, "browser error reports (POST /v1/telemetry/client)").toEqual([]);
  expect(watch.failedSends, "failed sends through /v1/tx/send").toEqual([]);
  await expect(page.getByRole("alert"), "an error toast on screen").toHaveCount(0);
  await expect(page.getByText("That did not go through"), "a failed transaction").toHaveCount(0);
}

/** Open a hash route and wait for the app's main area. */
export async function open(page: Page, path: string): Promise<void> {
  await page.goto(`/#${path}`);
  await expect(page.locator("main")).toBeVisible();
}

/** The connected wallet's short address as the header shows it, once connected. */
export async function expectConnected(page: Page, address: string): Promise<void> {
  await expect(page.locator(`button[title="${address}"]`).first()).toBeVisible({ timeout: 20_000 });
}

/** pUSDC for a test that needs some: from the treasury's reserve (or one faucet claim) when the wallet has under 10. */
export async function ensureCash(address: string): Promise<void> {
  const b = await gw<{ usdc?: number }>(`/v1/balances/${address}`);
  if ((b.usdc ?? 0) >= 10_000_000) return;
  await fundCash(new PublicKey(address), 25);
}

export { expect };
