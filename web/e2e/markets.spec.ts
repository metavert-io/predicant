import type { Locator } from "@playwright/test";
import { BOS_CLOSES, BOS_MARKET, expect, open, test } from "./fixtures";

/** The seconds a "Closes in 12 min 05 s" line shows (it must be in that form). */
async function secondsLeft(l: Locator): Promise<number> {
  await expect(l).toContainText(/Closes in (\d+ min )?\d+ s/);
  const m = (await l.textContent())!.match(/Closes in (?:(\d+) min )?(\d+) s/)!;
  return Number(m[1] ?? 0) * 60 + Number(m[2]);
}

test.describe("the market list", () => {
  test("shows the protocol totals and groups markets by stage", async ({ page }) => {
    await open(page, "/");
    const main = page.locator("main");
    await expect(main.locator("dt")).toHaveText(["Open markets", "Open positions", "In the markets"]);
    await expect(main.locator("dd").nth(2)).toHaveText(/^\$[\d,.]+/);
    await expect(page.getByRole("heading", { name: /^Trading \d+$/ })).toBeVisible();
    await expect(page.getByRole("heading", { name: /^Closed, awaiting the result \d+$/ })).toBeVisible();
    await expect(page.getByTestId("group-trading").locator("article").first()).toContainText(/Closes in/);
  });

  test("counts down in minutes and seconds in a market's last hour", async ({ page }) => {
    await open(page, "/");
    const card = page.locator("article", { hasText: "Will BOS win" });
    await expect(card).toContainText("Closes in 2 days");
    // Jump to under 13 minutes before tip-off: the line wakes within a minute, then ticks each second.
    await page.clock.setSystemTime(new Date(BOS_CLOSES - 13 * 60_000));
    await page.clock.runFor(61_000);
    const left = await secondsLeft(card);
    expect(left).toBeGreaterThan(11 * 60);
    expect(left).toBeLessThan(13 * 60);
    // Ten seconds later it reads ten (or, by where the second falls, eleven) less.
    await page.clock.runFor(10_000);
    expect(left - (await secondsLeft(card))).toBeGreaterThanOrEqual(10);
    expect(left - (await secondsLeft(card))).toBeLessThanOrEqual(11);
    // An hour and more away it goes back to hours and minutes.
    await page.clock.setSystemTime(new Date(BOS_CLOSES - 2 * 3_600_000));
    await page.clock.runFor(61_000);
    await expect(card).toContainText(/Closes in 1 h 5\d min/);
  });

  test("filters by search and kind, and opens a market from its card", async ({ page }) => {
    await open(page, "/");
    const trading = page.getByTestId("group-trading").locator("article");
    await page.getByRole("textbox", { name: "Search markets" }).fill("BOS");
    await expect(trading).toHaveCount(1);
    await page.getByRole("textbox", { name: "Search markets" }).fill("");
    await page.getByRole("group", { name: "Kind" }).getByRole("button", { name: "Web proof" }).click();
    for (const c of await trading.all()) await expect(c).toContainText("Web proof");
    await page.getByRole("group", { name: "Kind" }).getByRole("button", { name: "All kinds" }).click();
    await page.getByRole("link", { name: "Will BOS win ESPN NBA game 401705123?" }).click();
    await expect(page).toHaveURL(new RegExp(`#/m/${BOS_MARKET}$`));
    await expect(page.getByRole("heading", { level: 1 })).toHaveText("Will BOS win ESPN NBA game 401705123?");
  });

  test("the market page counts down too", async ({ page }) => {
    await open(page, `/m/${BOS_MARKET}`);
    const line = page.locator("main header").first();
    await expect(line).toContainText("Closes in 2 days");
    await page.clock.setSystemTime(new Date(BOS_CLOSES - 30 * 60_000));
    await page.clock.runFor(61_000);
    const left = await secondsLeft(line);
    // Ten seconds later it reads ten (or, by where the second falls, eleven) less.
    await page.clock.runFor(10_000);
    expect(left - (await secondsLeft(line))).toBeGreaterThanOrEqual(10);
    expect(left - (await secondsLeft(line))).toBeLessThanOrEqual(11);
  });
});
