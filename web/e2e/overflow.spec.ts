import { BOS_MARKET, expect, open, overflowX, SOL_MARKET, test } from "./fixtures";

/** Every page of the app. */
export const PAGES = ["/", `/m/${SOL_MARKET}`, `/m/${BOS_MARKET}`, "/live", "/create", "/portfolio", "/rewards", "/witnesses", "/sources", "/agents", "/build", "/get-involved", "/policy", "/pilot", "/whitepaper", "/disclaimer", "/faucet", "/health"];

test.describe("on a phone (390 px)", () => {
  for (const path of PAGES) {
    test(`${path} fits without scrolling sideways`, async ({ page }) => {
      await page.setViewportSize({ width: 390, height: 844 });
      await open(page, path);
      await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
      expect(await overflowX(page), "pixels the page is wider than the screen").toBeLessThanOrEqual(0);
    });
  }
});

test.describe("the live feed on a phone (390 px)", () => {
  test("shows each trade as a stacked row, with nothing cut off at the side", async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await open(page, "/live");
    const rows = page.getByTestId("trade-rows");
    await expect(rows.locator("li").first()).toBeVisible();
    // Each row names its market, and nothing in the list scrolls sideways.
    await expect(rows.locator("li").first().getByRole("link").first()).toBeVisible();
    await expect(page.locator("main table")).toBeHidden();
    const wide = await page.locator("main").evaluate((m) => [...m.querySelectorAll("*")].filter((e) => e.scrollWidth > e.clientWidth + 1 && getComputedStyle(e).overflowX !== "visible").length);
    expect(wide).toBe(0);
  });
});
