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
