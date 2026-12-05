/**
 * Redeem: the market the run created (03-create) closes a few minutes after it
 * opens and settles YES (SOL/USD is above $1), so the run wallet's YES shares
 * become redeemable. This waits for the settlement (gently: one read of the
 * market list every 30 s, at most PREDICANT_E2E_SETTLE_MIN minutes), then
 * redeems from the Portfolio: "Redeem all" when two or more markets are
 * redeemable, otherwise the market's own Redeem button (the same flow, one market).
 * Skipped, with the reason, when nothing is redeemable in time.
 */
import { expect, expectClean, open, test } from "./fixtures";
import { markets, noted } from "./live";

const SETTLE_MIN = Number(process.env.PREDICANT_E2E_SETTLE_MIN ?? 20);

test("redeem winning shares from the Portfolio", async ({ page, watch }) => {
  test.setTimeout((SETTLE_MIN + 4) * 60_000);
  const address = noted("market");
  test.skip(!address, "The run created no market (03-create didn't finish), so nothing can become redeemable within the run.");
  test.skip(noted("bought") !== address, "The run's market opened but the YES buy in it didn't finish, so the run holds nothing to redeem.");
  const end = Date.now() + SETTLE_MIN * 60_000;
  let status = "";
  while (Date.now() < end) {
    const m = (await markets()).find((x) => x.address === address);
    status = m?.status ?? "missing";
    if (status === "settled") break;
    await new Promise((r) => setTimeout(r, 30_000));
  }
  test.skip(status !== "settled", `The run's market ${address} was still "${status}" after ${SETTLE_MIN} minutes: nothing to redeem yet.`);

  await open(page, "/portfolio");
  const all = page.getByTestId("redeem-all");
  // The Positions table (rows carry their group); the trade history lists the market too.
  const row = page.locator("tr[data-group]").filter({ has: page.locator(`a[href="#/m/${address}"]`) });
  const one = row.getByRole("button", { name: /^Redeem/ });
  await expect(all.or(one).first()).toBeVisible({ timeout: 90_000 });
  if (await all.isVisible()) await all.click();
  else await one.click();
  await expect(page.getByRole("status").filter({ hasText: /^Redeemed/ })).toBeVisible({ timeout: 120_000 });
  await expect(row.getByRole("button", { name: /^Redeem/ })).toHaveCount(0, { timeout: 60_000 });
  await expectClean(page, watch);
});
