/**
 * Buy YES in an open market, see the shares on the market page and in the
 * Portfolio, then sell them. Real orders in a real batch: the keeper clears it
 * and delivers the shares, so each step waits for the chain (a minute or so).
 */
import { ensureCash, expect, expectClean, open, test } from "./fixtures";
import type { Page } from "@playwright/test";
import { pickTradingMarket, type LiveMarket } from "./live";

test.describe.configure({ mode: "serial" });

let market: LiveMarket;

/** The newest order's progress card reaches "done", having filled (a refund would be a left-out order). */
async function expectFilled(page: Page): Promise<void> {
  const card = page.getByTestId("trade-progress").first();
  await expect(card).toBeVisible({ timeout: 30_000 });
  await expect(card).toHaveAttribute("data-stage", "done", { timeout: 180_000 });
  await expect(card).toContainText("Filled at");
  await expect(card).not.toContainText("Refund");
}

test.beforeAll(async () => {
  market = await pickTradingMarket();
});

test("buy YES and see the position on the market page and in the Portfolio", async ({ page, wallet, watch }) => {
  await ensureCash(wallet.address);
  await open(page, `/m/${market.address}`);
  const ticket = page.locator("#trade");
  await expect(ticket).toBeVisible();
  await ticket.getByRole("tab", { name: "Buy" }).click();
  await ticket.getByRole("button", { name: /^YES/ }).click();
  await ticket.locator("#amount").fill("2");
  const buy = ticket.getByRole("button", { name: "Buy YES" });
  await expect(buy).toBeEnabled({ timeout: 30_000 });
  await buy.click();
  // Signed, sent, confirmed: the success toast, then the shares once the batch clears.
  await expect(ticket.getByText(/Confirmed\s*[\d.]+\s*m?s/).first()).toBeVisible({ timeout: 90_000 });
  expect(wallet.requests.filter((r) => r.kind === "signTransaction").length).toBeGreaterThan(0);
  // The order's own progress: sent, in the batch, cleared, delivered (filled, not refunded).
  await expectFilled(page);
  const position = page.getByTestId("position");
  await expect(position).toContainText(/\d[\d.,]*\s*YES/, { timeout: 60_000 });
  await expectClean(page, watch);

  await open(page, "/portfolio");
  // The Positions table (rows carry their group); the trade history lists the market too.
  const row = page.locator("tr[data-group]").filter({ has: page.locator(`a[href="#/m/${market.address}"]`) });
  await expect(row).toBeVisible({ timeout: 60_000 });
  await expect(row.locator("td").nth(1)).not.toHaveText(/^0(\.0+)?$/);
  await expectClean(page, watch);
});

test("sell the YES shares", async ({ page, wallet, watch }) => {
  await open(page, `/m/${market.address}`);
  const position = page.getByTestId("position");
  await expect(position).toContainText(/\d[\d.,]*\s*YES/, { timeout: 60_000 });
  const ticket = page.locator("#trade");
  await ticket.getByRole("tab", { name: "Sell" }).click();
  await ticket.getByRole("button", { name: /^YES/ }).click();
  await ticket.getByRole("button", { name: "Sell all" }).click();
  const sell = ticket.getByRole("button", { name: "Sell YES" });
  await expect(sell).toBeEnabled({ timeout: 30_000 });
  const before = wallet.requests.length;
  await sell.click();
  await expect(ticket.getByText(/Confirmed\s*[\d.]+\s*m?s/).first()).toBeVisible({ timeout: 90_000 });
  expect(wallet.requests.length).toBeGreaterThan(before);
  // The shares leave with the order; the money arrives when the batch clears.
  await expectFilled(page);
  // With nothing held and nothing on its way the page drops the position card altogether.
  await expect
    .poll(async () => (await position.count()) === 0 || !/\d[\d.,]*\s*YES/.test(await position.innerText()), { timeout: 60_000 })
    .toBe(true);
  await expectClean(page, watch);
});
