/**
 * Smoke tests of the live site (PREDICANT_E2E_SITE, default https://predicant.metavert.io) with a
 * real wallet extension: connect, donate, place a small order, mint a badge. Every pop-up is
 * approved in the wallet's own window. A step fails when the app reports a failed simulation or
 * send (its browser error reports), shows "That did not go through", or a transaction doesn't
 * confirm on chain without an error. What the wallet warns about is recorded, not failed on,
 * unless PREDICANT_WALLETS_STRICT=1.
 */
import type { Page } from "@playwright/test";
import { connection, SITE_URL } from "./fund";
import { expect, RUN_PUSDC, test, type Run } from "./fixtures";

test.describe.configure({ mode: "serial" });

/** The site, at a hash route. */
async function open(page: Page, route: string): Promise<void> {
  await page.goto(`${SITE_URL}/#${route}`);
  await expect(page.locator("main")).toBeVisible();
}

/** The first-visit welcome window, if it's up: its button opens the "Start here" checklist, which Escape closes. */
async function dismissWelcome(page: Page): Promise<void> {
  const next = page.getByTestId("welcome-next");
  if (await next.isVisible().catch(() => false)) {
    await next.click();
    await page.keyboard.press("Escape");
  }
}

/** Nothing failed in the app during this step: no error report, no failure toast, no page error. */
async function expectClean(run: Run): Promise<void> {
  const failed = run.page.getByText(/^That did not go through$/);
  if (await failed.first().isVisible().catch(() => false)) {
    const toast = await failed.first().locator("xpath=..").innerText().catch(() => "");
    throw new Error(`the app said: ${toast.replace(/\s+/g, " ")}`);
  }
  expect(
    run.telemetry.filter((t) => t.step === run.step),
    "browser error reports (POST /v1/telemetry/client)",
  ).toEqual([]);
  expect(run.pageErrors.filter((e) => e.step === run.step), "uncaught errors in the page").toEqual([]);
  if (process.env.PREDICANT_WALLETS_STRICT) expect(run.warnings.filter((w) => w.request === run.step).map((w) => w.text), "wallet warnings").toEqual([]);
}

/** The signature in the newest explorer link inside `scope`, once the app shows one. */
async function signatureIn(scope: ReturnType<Page["locator"]>, timeout = 60_000): Promise<string> {
  const link = scope.locator('a[href*="explorer.solana.com/tx/"]').last();
  await expect(link).toBeVisible({ timeout });
  const href = (await link.getAttribute("href")) ?? "";
  const sig = /\/tx\/([1-9A-HJ-NP-Za-km-z]{60,90})/.exec(href)?.[1];
  if (!sig) throw new Error(`no signature in ${href}`);
  return sig;
}

/** Wait until `sig` is confirmed on chain, and fail if it carries an error. */
async function expectLanded(sig: string, timeout = 60_000): Promise<void> {
  test.info().annotations.push({ type: "signature", description: sig });
  const end = Date.now() + timeout;
  for (;;) {
    // The public devnet RPC rate-limits (429): a failed poll just waits for the next one.
    const st = await connection()
      .getSignatureStatuses([sig], { searchTransactionHistory: true })
      .then((r) => r.value[0], () => null);
    if (st?.err) throw new Error(`transaction ${sig} failed on chain: ${JSON.stringify(st.err)}`);
    if (st && (st.confirmationStatus === "confirmed" || st.confirmationStatus === "finalized")) return;
    if (Date.now() > end) throw new Error(`transaction ${sig} was not confirmed within ${timeout / 1000} s`);
    await new Promise((r) => setTimeout(r, 2_500));
  }
}

interface MarketPick {
  address: string;
  title: string;
}

/** A pUSDC price market that trades for at least another hour, the busiest first (its batches clear). */
async function pickMarket(): Promise<MarketPick> {
  const health = (await (await fetch(`${SITE_URL}/v1/health`)).json()) as { collateral_mint: string };
  const { markets } = (await (await fetch(`${SITE_URL}/v1/markets?status=trading&limit=100`)).json()) as {
    markets: Array<{ address: string; title: string; status: string; rule_kind: string; trading_end_ts?: number; close_ts: number; collateral_mint: string; retired?: boolean; volume?: number }>;
  };
  const soon = Date.now() / 1000 + 3600;
  const ok = markets
    .filter((m) => m.status === "trading" && !m.retired && m.collateral_mint === health.collateral_mint && (m.trading_end_ts ?? m.close_ts) > soon)
    .sort((a, b) => Number(b.rule_kind === "pyth_price") - Number(a.rule_kind === "pyth_price") || (b.volume ?? 0) - (a.volume ?? 0));
  if (!ok.length) throw new Error("no pUSDC market trades for another hour");
  return ok[0];
}

test("connect", async ({ run }) => {
  const { page } = run;
  await open(page, "/");
  await page.getByRole("banner").getByRole("button", { name: /^Connect wallet$/ }).click();
  await run.approve("connect", () => page.getByRole("button", { name: new RegExp(`^${run.driver.label}`) }).first().click());
  // The header shows the address, shortened as "CXon…rZJQ".
  const short = `${run.address.slice(0, 4)}…${run.address.slice(-4)}`;
  await expect(page.getByRole("banner")).toContainText(short, { timeout: 30_000 });
  await dismissWelcome(page);
  await expect(page.getByRole("banner")).toContainText(`${RUN_PUSDC.toFixed(2)} pUSDC`, { timeout: 30_000 });
  await expectClean(run);
});

test("donate", async ({ run }) => {
  const { page } = run;
  // A full reload first: the wallet reconnects on its own (autoConnect) and must still sign.
  await page.reload();
  await expect(page.getByRole("banner")).toContainText(`${run.address.slice(0, 4)}…`, { timeout: 30_000 });
  await dismissWelcome(page);
  await page.getByRole("button", { name: /^Donate$/ }).click();
  const dialog = page.getByRole("dialog", { name: /Donate SOL/ });
  await expect(dialog).toBeVisible();
  await dialog.getByLabel(/Amount \(SOL\)/).fill("0.001");
  await run.approve("donate", () => dialog.getByRole("button", { name: /^Send 0\.001 SOL$/ }).click());
  const sig = await signatureIn(dialog);
  await expectLanded(sig);
  // The success toast fades after a few seconds; the window's "Done" button stays once it was sent.
  await expect(dialog.getByRole("button", { name: /^Done$/ })).toBeVisible({ timeout: 30_000 });
  await expectClean(run);
  await dialog.getByRole("button", { name: /^Done$/ }).click();
});

test("order", async ({ run }) => {
  const { page } = run;
  const m = await pickMarket();
  test.info().annotations.push({ type: "note", description: `market ${m.address}: ${m.title}` });
  await open(page, `/m/${m.address}`);
  await dismissWelcome(page);
  const ticket = page.getByRole("tablist", { name: "Buy or sell" }).locator("xpath=..");
  await expect(ticket).toBeVisible({ timeout: 30_000 });
  await page.locator("#amount").fill("2");
  const buy = page.getByRole("button", { name: /^Buy (YES|NO)$/ });
  await expect(buy).toBeEnabled({ timeout: 20_000 });
  await run.approve("order", () => buy.click());
  const sig = await signatureIn(ticket);
  await expectLanded(sig);
  await expectClean(run);
});

test("badge", async ({ run }) => {
  const { page } = run;
  // First Prediction becomes mintable once the order fills: its batch clears and the gateway counts it.
  const waitMs = Number(process.env.PREDICANT_WALLETS_BADGE_WAIT_MS ?? 180_000);
  const deadline = Date.now() + waitMs;
  let claimable = 0;
  for (;;) {
    const view = (await (await fetch(`${SITE_URL}/v1/badges/${run.address}`)).json().catch(() => ({}))) as { claimable?: number };
    claimable = view.claimable ?? 0;
    if (claimable > 0 || Date.now() > deadline) break;
    await new Promise((r) => setTimeout(r, 5_000));
  }
  test.skip(claimable === 0, `no badge was mintable ${Math.round(waitMs / 1000)} s after the order (the gateway's /v1/badges shows none claimable)`);
  await open(page, "/rewards");
  const mint = page.getByRole("button", { name: /^Mint$/ });
  // The app refreshes badges every 60 s; a visitor who opens Rewards right after the fill may wait for it.
  if (!(await mint.first().isVisible({ timeout: 15_000 }).catch(() => false))) {
    test.info().annotations.push({ type: "note", description: "Rewards showed nothing to mint 15 s after the gateway counted the badge; reloaded the page" });
    await page.reload();
  }
  await expect(mint.first()).toBeVisible({ timeout: 30_000 });
  const card = mint.first().locator("xpath=ancestor::li[1]");
  const name = (await card.getByRole("heading").first().innerText()).trim();
  test.info().annotations.push({ type: "note", description: `minted ${name}` });
  await run.approve("badge", () => mint.first().click());
  const sig = await signatureIn(page.locator("main"));
  await expectLanded(sig);
  await expect(page.locator("li", { has: page.getByRole("heading", { name }) }).getByText(/In your wallet/)).toBeVisible({ timeout: 60_000 });
  await expectClean(run);
});
