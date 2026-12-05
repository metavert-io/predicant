/**
 * Badges: mint one the run wallet has earned. A fresh wallet has earned none
 * until an order fills, so this runs after the trades: First Prediction ("have
 * your first order filled") is the one it should have by then. The mint must
 * finish: the toast says the badge is in the wallet, the card says so, and the
 * progress panel reaches Finalized (a mint whose error panel spun forever is
 * the bug this guards against).
 */
import { expect, expectClean, open, test } from "./fixtures";
import { gw } from "./live";

interface Badges {
  attested_available: boolean;
  badges: Array<{ slug: string; name: string; tier: string | null; state: string }>;
}

test("mint a badge the run wallet has earned", async ({ page, wallet, watch }) => {
  // The gateway indexes the fill before it vouches for it: give it a minute.
  let claimable: Badges["badges"] = [];
  for (let i = 0; i < 6; i++) {
    const b = await gw<Badges>(`/v1/badges/${wallet.address}`);
    claimable = b.badges.filter((x) => x.state === "claimable");
    if (claimable.length) break;
    await new Promise((r) => setTimeout(r, 10_000));
  }
  test.skip(!claimable.length, "No badge is claimable for the run wallet (its orders may not have filled, or the trade tests were skipped).");
  const pick = claimable.find((b) => b.slug === "first-prediction") ?? claimable[0];

  await open(page, "/rewards");
  const card = page.locator("li.badge-card").filter({ has: page.getByRole("heading", { name: pick.name, exact: true }) }).first();
  await expect(card).toHaveAttribute("data-state", "claimable", { timeout: 30_000 });
  await card.getByRole("button", { name: "Mint" }).click();
  await expect(page.getByRole("status").filter({ hasText: /is in your wallet/ })).toBeVisible({ timeout: 120_000 });
  await expect(card).toHaveAttribute("data-state", "owned", { timeout: 60_000 });
  await expect(card.getByText("In your wallet")).toBeVisible();
  // The progress panel finishes: finalized, no error, no spinner left behind.
  const panel = page.locator("[aria-live=polite]").filter({ hasText: "Finalized" }).first();
  await expect(panel.getByText(/\d+(\.\d+)?\s*(ms|s)$/).last()).toBeVisible({ timeout: 60_000 });
  await expect(panel.locator(".animate-spin")).toHaveCount(0, { timeout: 60_000 });
  await expectClean(page, watch);
});
