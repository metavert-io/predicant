/**
 * Markets the lists leave out (lib/listing.ts): the demo's test market (marked by
 * the operator through the gateway) and its INVALID result from before launch.
 * Neither appears in any list, and both still open from a direct link.
 */
import { expect, OLD_INVALID_MARKET, open, SOL_MARKET, TEST_MARKET, test } from "./fixtures";

const link = (page: import("@playwright/test").Page, address: string) => page.locator(`a[href="#/m/${address}"]`);

test.describe("markets the lists leave out", () => {
  test("aren't on the Markets page, in any section or search", async ({ page }) => {
    await open(page, "/");
    await expect(link(page, SOL_MARKET).first()).toBeVisible();
    await expect(page.getByRole("heading", { name: /^Settled \d+$/ })).toBeVisible();
    const showAllSettled = page.getByRole("button", { name: /^Show all \d+ settled markets$/ });
    if (await showAllSettled.isVisible()) await showAllSettled.click();
    await expect(link(page, TEST_MARKET)).toHaveCount(0);
    await expect(link(page, OLD_INVALID_MARKET)).toHaveCount(0);
    await page.getByRole("textbox", { name: "Search markets" }).fill("SOL");
    await expect(link(page, SOL_MARKET).first()).toBeVisible();
    await expect(link(page, TEST_MARKET)).toHaveCount(0);
    await expect(link(page, OLD_INVALID_MARKET)).toHaveCount(0);
  });

  test("aren't in the Live feed", async ({ page }) => {
    await open(page, "/live");
    await expect(page.getByRole("heading", { name: "Live trades" })).toBeVisible();
    await expect(link(page, TEST_MARKET)).toHaveCount(0);
    await expect(link(page, OLD_INVALID_MARKET)).toHaveCount(0);
  });

  test("a test market still opens from a direct link, with a note saying what it is", async ({ page }) => {
    await open(page, `/m/${TEST_MARKET}`);
    await expect(page.getByRole("heading", { level: 1 })).toContainText("SOL");
    await expect(page.getByTestId("test-market-note")).toHaveText(/^Test market/);
  });

  test("an old INVALID market still opens from a direct link, without the test note", async ({ page }) => {
    await open(page, `/m/${OLD_INVALID_MARKET}`);
    await expect(page.getByRole("heading", { level: 1 })).toContainText("SOL");
    await expect(page.locator("main")).toContainText(/INVALID/i);
    await expect(page.getByTestId("test-market-note")).toHaveCount(0);
  });

  test("an ordinary market has no test note", async ({ page }) => {
    await open(page, `/m/${SOL_MARKET}`);
    await expect(page.getByRole("heading", { level: 1 })).toContainText("SOL");
    await expect(page.getByTestId("test-market-note")).toHaveCount(0);
  });
});
