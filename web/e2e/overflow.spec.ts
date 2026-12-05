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
