import type { Locator } from "@playwright/test";
import { expect, open, SOL_MARKET, test } from "./fixtures";

/** "1,234.56" or "−5.92" / "+8.98" as a number. */
const num = (s: string) => Number(s.replace(/,/g, "").replace("−", "-").replace("+", ""));

/** A banner figure's lines: [label, value, sub]. */
async function fig(banner: Locator, label: string): Promise<string[]> {
  const box = banner.getByText(label, { exact: true }).locator("..");
  return (await box.innerText()).split("\n").map((l) => l.trim()).filter(Boolean);
}

test.describe("your positions on the market list", () => {
  test("cards you hold carry a strip with your shares, their worth and your gain", async ({ page }) => {
    await open(page, "/");
    const mine = page.locator("main article.card--mine");
    const strips = page.getByTestId("card-position");
    await expect(strips.first()).toBeVisible();
    await expect(mine).toHaveCount(await strips.count());
    for (const s of await strips.all()) {
      await expect(s).toContainText("Your position");
      await expect(s).toContainText(/[\d.,]+ (YES|NO)/);
      await expect(s).toContainText(/\d+\.\d\d[+−][\d.,]+ \([+−][\d.]+%\)/);
    }
    // Cards you don't hold have none.
    for (const c of await page.locator("main article:not(.card--mine)").all()) await expect(c.getByTestId("card-position")).toHaveCount(0);
  });

  test("settled rows say what you have to redeem or how it went", async ({ page }) => {
    await open(page, "/");
    const notes = page.getByTestId("settled").getByTestId("settled-position");
    await expect(notes.first()).toBeVisible();
    for (const t of await notes.allTextContents()) expect(t).toMatch(/^You: ([\d,.]+ to redeem|[+−][\d,.]+)$/);
  });

  test("Your markets shows only the markets you're in, and lives in the URL", async ({ page }) => {
    await open(page, "/");
    const filter = page.getByTestId("mine-filter");
    await expect(filter).toHaveAttribute("aria-pressed", "false");
    const count = num((await filter.locator(".num").textContent())!);
    const all = await page.locator("main article").count();

    await filter.click();
    await expect(page).toHaveURL(/[?&]mine=1/);
    await expect(filter).toHaveAttribute("aria-pressed", "true");
    const cards = page.locator("main article");
    const rows = page.getByTestId("settled").getByTestId("settled-position");
    await expect(cards).toHaveCount(await page.getByTestId("card-position").count());
    expect((await cards.count()) + (await rows.count())).toBe(count);
    expect(await cards.count()).toBeLessThan(all);

    await filter.click();
    await expect(page).not.toHaveURL(/mine=1/);
    await expect(page.locator("main article")).toHaveCount(all);

    // Opening the URL directly starts filtered.
    await open(page, "/?mine=1");
    await expect(page.getByTestId("mine-filter")).toHaveAttribute("aria-pressed", "true");
    await expect(page.locator("main article")).toHaveCount(await page.getByTestId("card-position").count());
  });
});

test.describe("your position on a market's page", () => {
  test("the banner's worth and what each outcome pays agree with the shares held", async ({ page }) => {
    await open(page, "/");
    const strip = page.locator("article", { hasText: "Will SOL/USD be at or above $150.00" }).getByTestId("card-position");
    const cardWorth = (await strip.innerText()).match(/\n([\d,]+\.\d\d)\n/)?.[1];

    await open(page, `/m/${SOL_MARKET}`);
    const banner = page.getByTestId("position");
    await expect(banner).toContainText("Your position");
    const shares = (await banner.innerText()).match(/([\d,.]+) YES/)!;
    const yes = num(shares[1]);
    const spent = num((await banner.innerText()).match(/([\d,.]+) pUSDC spent/)![1]);

    const [, worth, at] = await fig(banner, "Worth now");
    const price = Number(at.match(/at ([\d.]+)¢ YES/)![1]) / 100;
    // Worth now is the YES shares at today's YES price (the price shown is rounded to 0.1¢).
    expect(Math.abs(num(worth) - yes * price)).toBeLessThanOrEqual(yes * 0.0005 + 0.01);
    // The same figure the card's strip shows.
    expect(worth).toBe(cardWorth);

    const [, paysYes, gainYes] = await fig(banner, "If YES wins");
    expect(num(paysYes)).toBeCloseTo(yes, 2);
    expect(num(gainYes)).toBeCloseTo(yes - spent, 2);
    const [, paysNo, gainNo] = await fig(banner, "If NO wins");
    expect(num(paysNo)).toBe(0);
    expect(num(gainNo)).toBeCloseTo(-spent, 2);
  });
});
