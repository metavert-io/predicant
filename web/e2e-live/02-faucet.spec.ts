/**
 * Faucet: the run wallet claims pUSDC on the Faucet page and sees it arrive. It
 * already holds SOL, so the faucet must not offer it the project's SOL.
 *
 * The faucet allows three claims an hour from one client address. When that
 * limit (not the app) refuses the claim, the test is skipped with the gateway's
 * words rather than failed; any other refusal fails it.
 */
import { expect, expectClean, open, test } from "./fixtures";

const amountOf = (t: string | null) => Number((t ?? "").replace(/[^\d.]/g, ""));

test("claim pUSDC on the Faucet page", async ({ page, watch }) => {
  await open(page, "/faucet");
  const claim = page.getByTestId("faucet-claim");
  await expect(claim).toBeVisible({ timeout: 30_000 });
  const cash = page.locator("section[aria-labelledby=cash-h] p.num").first();
  await expect(cash).toHaveText(/\d/, { timeout: 30_000 });
  await expect(claim).toHaveText(/Get 100 pUSDC$|Next claim in/, { timeout: 30_000 });
  const label = (await claim.textContent()) ?? "";
  test.skip(/Next claim in/.test(label), `The faucet says: ${label.trim()} (this wallet already claimed within the hour).`);
  await expect(claim).toHaveText(/^\s*Get 100 pUSDC$/);
  await expect(claim).toBeEnabled();
  const before = amountOf(await cash.textContent());
  await claim.click();

  const ok = page.getByRole("status").filter({ hasText: /pUSDC/ }).first();
  const refused = page.getByRole("alert").filter({ hasText: "The faucet didn't send" });
  await expect(ok.or(refused)).toBeVisible({ timeout: 90_000 });
  if (await refused.isVisible()) {
    const why = (await refused.textContent()) ?? "";
    test.skip(/claims per hour from one address|per client|try again in/i.test(why), `Faucet rate limit for this client address: ${why}`);
    throw new Error(`The faucet refused the claim: ${why}`);
  }
  await expect.poll(async () => amountOf(await cash.textContent()), { timeout: 60_000 }).toBeCloseTo(before + 100, 2);
  await expect(claim).toHaveText(/Next claim in/, { timeout: 30_000 });
  await expectClean(page, watch);
});
