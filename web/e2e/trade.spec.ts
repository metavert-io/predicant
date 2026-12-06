import { expect, open, runUntil, SOL_MARKET, test } from "./fixtures";

test.describe("trading", () => {
  test("a buy shows each step until the shares are in the wallet", async ({ page }) => {
    await open(page, `/m/${SOL_MARKET}`);
    const ticket = page.getByRole("complementary", { name: "Trade" });
    const balance = page.getByRole("banner").getByRole("link", { name: /pUSDC$/ });
    await expect(balance).toHaveText("2,480.00 pUSDC");
    await ticket.getByRole("button", { name: "Buy YES" }).click();

    const progress = ticket.getByRole("list", { name: "Your orders in progress" });
    await page.clock.runFor(1_000);
    await expect(progress).toContainText(/Buying [\d.]+ YES/);
    await expect(progress).toContainText("Order sent");
    await expect(progress).toContainText(/In batch #\d+.*Collecting orders/);
    // The position banner under the title says the shares are coming.
    await expect(page.getByTestId("position").getByRole("status")).toContainText(/[\d.]+ YES/);

    // The batch closes and clears: filled at one price, then delivered.
    await runUntil(page, progress, /Filled at [\d.]+¢ a share/);
    await runUntil(page, progress, /[\d.]+ YES in your wallet/);
    await expect(progress).toContainText("Delivered");
    await expect(balance).not.toHaveText("2,480.00 pUSDC");

    await progress.getByRole("button", { name: "Dismiss" }).click();
    await expect(progress).toHaveCount(0);
  });

  test("a sell shows its progress and what came back", async ({ page }) => {
    await open(page, `/m/${SOL_MARKET}`);
    const ticket = page.getByRole("complementary", { name: "Trade" });
    await ticket.getByRole("tab", { name: "Sell" }).click();
    await ticket.getByRole("button", { name: /^Sell YES/ }).click();
    const progress = ticket.getByRole("list", { name: "Your orders in progress" });
    await page.clock.runFor(1_000);
    await expect(progress).toContainText(/Selling [\d.]+ YES/);
    await runUntil(page, progress, /Sold [\d.]+ YES for [\d.]+ pUSDC|Not sold/);
  });
});

test.describe("selling with no pUSDC for the order fee", () => {
  test("the ticket says so, the faucet fills the wallet in place, and Sell turns on", async ({ page }) => {
    // The demo wallet with its shares but no pUSDC.
    await page.goto(`/?demo=no-cash#/m/${SOL_MARKET}`);
    await page.clock.runFor(500);
    const ticket = page.getByRole("complementary", { name: "Trade" });
    const balance = page.getByRole("banner").getByRole("link", { name: /pUSDC$/ });
    await expect(balance).toHaveText("0.00 pUSDC");
    await ticket.getByRole("tab", { name: "Sell" }).click();

    const note = ticket.getByTestId("sell-fee-note");
    await expect(note).toContainText("Selling needs a small order fee of 0.01 pUSDC");
    await expect(note).toContainText("This wallet has no pUSDC.");
    const sell = ticket.getByRole("button", { name: /^Sell YES/ });
    await expect(sell).toBeDisabled();

    // One click, no page change.
    await note.getByRole("button", { name: /^Get 100 pUSDC.* free$/ }).click();
    await expect(page).toHaveURL(new RegExp(`#/m/${SOL_MARKET}$`));
    await page.clock.runFor(3_000);
    await expect(balance).toHaveText("100.00 pUSDC");
    await expect(note).toHaveCount(0);
    await expect(sell).toBeEnabled();

    await sell.click();
    const progress = ticket.getByRole("list", { name: "Your orders in progress" });
    await page.clock.runFor(1_000);
    await expect(progress).toContainText(/Selling [\d.]+ YES/);
  });

  test("buying is unaffected and the note fits a phone", async ({ page }) => {
    await page.setViewportSize({ width: 375, height: 800 });
    await page.goto(`/?demo=no-cash#/m/${SOL_MARKET}`);
    await page.clock.runFor(500);
    const ticket = page.getByRole("complementary", { name: "Trade" });
    await ticket.getByRole("tab", { name: "Sell" }).click();
    const note = ticket.getByTestId("sell-fee-note");
    await expect(note).toBeVisible();
    const overflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
    expect(overflow).toBeLessThanOrEqual(0);
    await ticket.getByRole("tab", { name: "Buy" }).click();
    await expect(ticket.getByTestId("sell-fee-note")).toHaveCount(0);
  });
});
