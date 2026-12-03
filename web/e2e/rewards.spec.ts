import { expect, open, test } from "./fixtures";

test.describe("rewards", () => {
  test("the gift shows the closest badge's percentage and leads to Rewards", async ({ page }) => {
    await open(page, "/");
    const gift = page.getByRole("banner").getByRole("link", { name: /^Rewards/ });
    await expect(gift).toHaveAccessibleName(/(\d+) badges? ready to mint\. (\d+)% of the way to /);
    const pct = (await gift.getAttribute("aria-label"))!.match(/(\d+)% of the way/)![1];
    await expect(gift.locator(".gift-pct")).toHaveText(`${pct}%`);
    await gift.click();
    await expect(page).toHaveURL(/#\/rewards$/);
    await expect(page.getByRole("heading", { level: 1, name: "Rewards" })).toBeVisible();
  });

  test("earned badges first, then the closest to unlocking; minting one moves it to the wallet", async ({ page }) => {
    await open(page, "/rewards");
    const cards = page.locator("main li").filter({ has: page.getByRole("heading", { level: 3 }) });
    await expect(cards.first().getByRole("button", { name: "Mint" })).toBeVisible();
    const kinds = await cards.evaluateAll((els) =>
      els.map((li) => {
        if ([...li.querySelectorAll("button")].some((b) => b.textContent?.includes("Mint"))) return 0;
        if (li.textContent?.includes("In your wallet")) return 1;
        const bar = li.querySelector("[role='progressbar']");
        return bar && Number(bar.getAttribute("aria-valuenow")) > 0 ? 2 : 3;
      }),
    );
    expect(kinds).toEqual([...kinds].sort((a, b) => a - b));
    expect(await page.locator("main").getByRole("button", { name: /burn/i }).count()).toBe(0);

    const mints = page.locator("main").getByRole("button", { name: "Mint" });
    const before = await mints.count();
    await mints.first().click();
    await page.clock.runFor(3_000);
    await expect(mints).toHaveCount(before - 1);
  });
});
