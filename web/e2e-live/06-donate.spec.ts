/**
 * Donate: the footer's Donate window sends a little SOL to the project's devnet
 * wallet. This flow was once refused for "max loaded accounts data size cap",
 * which only a real wallet and a real simulation catch.
 */
import { expect, expectClean, open, test } from "./fixtures";

const AMOUNT = "0.001";

test("donate a little SOL from the footer", async ({ page, wallet, watch }) => {
  await open(page, "/");
  await page.getByRole("contentinfo").getByRole("button", { name: "Donate" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toBeVisible();
  await expect(dialog.getByTestId("devnet-note")).toBeVisible();
  await dialog.getByLabel("Amount (SOL)").fill(AMOUNT);
  const send = dialog.getByRole("button", { name: `Send ${AMOUNT} SOL` });
  await expect(send).toBeEnabled();
  const before = wallet.requests.filter((r) => r.kind === "signTransaction").length;
  await send.click();
  await expect(page.getByRole("status").filter({ hasText: `Sent ${AMOUNT} SOL. Thank you.` })).toBeVisible({ timeout: 90_000 });
  expect(wallet.requests.filter((r) => r.kind === "signTransaction").length).toBe(before + 1);
  await expect(dialog.getByText("Confirmed", { exact: true })).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Done" })).toBeVisible();
  await expectClean(page, watch);
});
