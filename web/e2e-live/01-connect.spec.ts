/**
 * Connect: the test wallet shows up in the wallet picker like any Wallet Standard
 * wallet and connects; a wallet the app hasn't seen gets the first-visit welcome.
 */
import { expect, expectClean, expectConnected, open, test } from "./fixtures";
import { TEST_WALLET_NAME } from "./wallet";

test.use({ autoConnect: false });

test("connect the test wallet from the header", async ({ page, wallet, watch }) => {
  await open(page, "/");
  await page.getByRole("button", { name: "Connect wallet" }).first().click();
  const picker = page.getByRole("dialog");
  await expect(picker).toBeVisible();
  await picker.getByRole("button", { name: new RegExp(TEST_WALLET_NAME) }).click();
  await expectConnected(page, wallet.address);
  expect(wallet.requests.map((r) => r.kind)).toContain("connect");

  // First visit for this wallet: the welcome explains devnet, pUSDC and SOL.
  const welcome = page.getByRole("dialog").filter({ hasText: "Thanks for trying Predicant" });
  await expect(welcome).toBeVisible({ timeout: 30_000 });
  await expect(welcome).toContainText("Solana devnet only");
  // Its button closes it and opens the Start here checklist, with this wallet's first step done.
  await welcome.getByRole("button", { name: "What to try next" }).click();
  await expect(welcome).toHaveCount(0);
  const checklist = page.getByTestId("checklist-panel");
  await expect(checklist).toBeVisible();
  await expect(checklist.locator("[data-step='connect']")).toHaveAttribute("data-done", "true");
  await page.keyboard.press("Escape");
  await expect(checklist).toHaveCount(0);

  // The header shows the wallet's balances once they're read.
  await expect(page.getByRole("banner")).toContainText(/SOL/);
  await expectClean(page, watch);
});
