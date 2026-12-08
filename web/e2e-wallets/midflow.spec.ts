/**
 * A first-time visitor whose Phantom is still on mainnet (Testnet Mode off), on the live site:
 * the devnet guide interrupts their first order. Three ways it goes:
 *
 * - they close the guide: the order is called off, Phantom isn't asked;
 * - they press "Remind me later" and never answer Phantom's window (it opens on its own, often
 *   behind the browser): the page says where to look and lets them cancel the wait;
 * - they turn Testnet Mode on in Phantom while the order waits, come back and carry on: the
 *   order lands.
 *
 * Only with PREDICANT_PHANTOM_MAINNET_MODE=1 (the wallet is set up without Testnet Mode):
 *   PREDICANT_PHANTOM_MAINNET_MODE=1 npm run e2e:wallets -- --project=phantom midflow.spec.ts
 */
import type { Page } from "@playwright/test";
import { connection, SITE_URL } from "./fund";
import { expect, test } from "./fixtures";

test.describe.configure({ mode: "serial" });
test.beforeEach(({ run }) => {
  test.skip(run.wallet !== "phantom" || !process.env.PREDICANT_PHANTOM_MAINNET_MODE, "Phantom with Testnet Mode off only (PREDICANT_PHANTOM_MAINNET_MODE=1)");
});

const isRequest = (p: Page) => p.url().includes("notification.html");
const buyButton = (page: Page) => page.getByRole("button", { name: /^Buy (YES|NO)$/ });

/** A five-minute market that is open and trades for another two minutes (the bot opens one every five). */
async function openMarket(page: Page): Promise<void> {
  let address = "";
  await expect
    .poll(
      async () => {
        const { markets } = (await (await fetch(`${SITE_URL}/v1/markets?status=trading&limit=100`)).json()) as { markets: Array<{ address: string; tags?: string[]; close_ts: number; trading_end_ts?: number; opened?: boolean }> };
        const now = Date.now() / 1000;
        const m = markets.filter((x) => (x.tags ?? []).includes("fast") && x.opened !== false && (x.trading_end_ts ?? x.close_ts) > now + 120).sort((x, y) => y.close_ts - x.close_ts)[0];
        return (address = m?.address ?? "");
      },
      { timeout: 200_000, intervals: [5_000], message: "no five-minute market is open with two minutes left" },
    )
    .not.toBe("");
  await page.goto(`${SITE_URL}/#/m/${address}`);
  await page.locator("#amount").fill("2");
  await expect(buyButton(page)).toBeEnabled({ timeout: 20_000 });
}

test("connect", async ({ run }) => {
  const { page } = run;
  await page.goto(`${SITE_URL}/#/`);
  await page.getByRole("banner").getByRole("button", { name: /^Connect wallet$/ }).click();
  await run.approve("connect", () => page.getByRole("button", { name: /^Phantom/ }).first().click());
  await expect(page.getByRole("banner")).toContainText(`${run.address.slice(0, 4)}…${run.address.slice(-4)}`, { timeout: 30_000 });
  const next = page.getByTestId("welcome-next");
  if (await next.isVisible({ timeout: 5_000 }).catch(() => false)) {
    await next.click();
    await page.keyboard.press("Escape");
  }
});

test("closing the guide calls the order off", async ({ run }) => {
  const { page, ctx } = run;
  await openMarket(page);
  await buyButton(page).click();
  await expect(page.getByTestId("network-guide")).toBeVisible({ timeout: 20_000 });
  await expect(page.getByTestId("network-guide-waiting")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("network-guide")).toBeHidden();
  await expect(buyButton(page)).toBeEnabled();
  await page.waitForTimeout(3_000);
  expect(ctx.pages().filter(isRequest), "Phantom was not asked").toHaveLength(0);
  await expect(page.getByText(/^That did not go through$/)).toHaveCount(0);
});

test("a request Phantom never gets an answer to can be cancelled", async ({ run }) => {
  const { page, ctx } = run;
  await openMarket(page);
  await buyButton(page).click();
  await expect(page.getByTestId("network-guide")).toBeVisible({ timeout: 20_000 });
  const opened = ctx.waitForEvent("page", { predicate: isRequest, timeout: 30_000 });
  await page.getByTestId("network-guide-later").click();
  const request = await opened;
  // Phantom's window sits unanswered (on the live site it reads "Request blocked"); the page waits.
  await request.waitForLoadState("domcontentloaded");
  await page.bringToFront();
  const notice = page.getByTestId("wallet-wait");
  await expect(notice).toBeVisible({ timeout: 15_000 });
  await expect(notice).toContainText("Waiting for Phantom");
  await expect(notice).toContainText("Nothing has been sent yet");
  await page.getByTestId("wallet-wait-cancel").click();
  await expect(notice).toBeHidden();
  await expect(buyButton(page)).toBeEnabled();
  await expect(page.getByText(/^That did not go through$/)).toHaveCount(0);
  expect(run.sends.filter((s) => s.step === run.step), "nothing was sent").toEqual([]);
  await request.close();
});

test("turning Testnet Mode on while the order waits", async ({ run }) => {
  const { page, ctx } = run;
  // As a visitor who hasn't answered the guide yet.
  await page.evaluate(() => localStorage.removeItem("predicant.walletNetworkGuide"));
  await openMarket(page);
  await buyButton(page).click();
  await expect(page.getByTestId("network-guide")).toBeVisible({ timeout: 20_000 });

  // In Phantom: Settings → Developer Settings → Testnet Mode, as the guide says.
  const pop = await ctx.newPage();
  await pop.goto(`chrome-extension://${run.extId}/popup.html`);
  await pop.getByRole("button", { name: "P", exact: true }).first().click();
  await pop.getByRole("button", { name: /^Settings$/ }).first().click();
  await pop.getByRole("button", { name: /^Developer Settings/ }).click();
  const devnet = pop.getByRole("button", { name: /^Solana Devnet/ });
  if (!(await devnet.isVisible())) await pop.getByRole("button", { name: /^Testnet Mode/ }).click();
  await expect(pop.getByText(/You are currently in Testnet Mode/i).first()).toBeVisible();
  await pop.close();
  await page.bringToFront();

  await run.approve("order", () => page.getByTestId("network-guide-on").click());
  const link = page.locator('a[href*="explorer.solana.com/tx/"]').last();
  await expect(link).toBeVisible({ timeout: 60_000 });
  const sig = /\/tx\/([1-9A-HJ-NP-Za-km-z]{60,90})/.exec((await link.getAttribute("href")) ?? "")?.[1] ?? "";
  test.info().annotations.push({ type: "signature", description: sig });
  await expect
    .poll(async () => (await connection().getSignatureStatuses([sig], { searchTransactionHistory: true }).then((r) => r.value[0], () => null))?.confirmationStatus ?? null, { timeout: 60_000, intervals: [2_500] })
    .toMatch(/confirmed|finalized/);
  await expect(page.getByTestId("wallet-wait")).toBeHidden();
  await expect(page.getByText(/^That did not go through$/)).toHaveCount(0);
});
