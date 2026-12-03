import { expect, open, overflowX, test } from "./fixtures";

const ITEMS = ["Markets", "Live", "Create", "Portfolio", "Faucet", "Protocol"];

/** Which header items show, in order. */
async function shown(page: import("@playwright/test").Page): Promise<string[]> {
  return page
    .getByRole("banner")
    .getByRole("navigation", { name: "Main" })
    .locator(":scope > a, :scope > div > button, :scope > button, :scope > *")
    .evaluateAll((els) =>
      els
        .filter((e) => {
          const r = e.getBoundingClientRect();
          const s = getComputedStyle(e);
          return r.width > 0 && s.visibility !== "hidden" && s.display !== "none";
        })
        // The item's label alone: a count badge (and its screen-reader words) aren't part of it.
        .map((e) => {
          const c = e.cloneNode(true) as HTMLElement;
          c.querySelectorAll(".sr-only, .nav-badge").forEach((x) => x.remove());
          return c.textContent?.trim() ?? "";
        }),
    );
}

test.describe("the header as the window narrows", () => {
  test("drops items from the end into a menu instead of losing them all", async ({ page }) => {
    await open(page, "/");
    const menuButton = page.getByRole("button", { name: "Open menu" });
    await expect(menuButton).toBeHidden();
    expect((await shown(page)).join(" ")).toContain(ITEMS.join(" "));
    for (const w of [1100, 900, 760]) {
      await page.setViewportSize({ width: w, height: 900 });
      await expect(menuButton).toBeVisible();
      const items = (await shown(page)).filter((t) => ITEMS.includes(t));
      // What fits is always the first few, in order, and at least Markets.
      expect(items.length).toBeGreaterThan(0);
      expect(items).toEqual(ITEMS.slice(0, items.length));
      expect(await overflowX(page)).toBeLessThanOrEqual(0);
    }
  });

  test("the menu holds what didn't fit", async ({ page }) => {
    await page.setViewportSize({ width: 900, height: 900 });
    await open(page, "/");
    await page.getByRole("button", { name: "Open menu" }).click();
    const sheet = page.locator("#menu-sheet");
    for (const name of ["Portfolio", "Faucet", "White paper", "Build on Predicant"]) await expect(sheet.getByRole("link", { name: new RegExp(name) })).toBeVisible();
    await sheet.getByRole("link", { name: "Faucet" }).click();
    await expect(page).toHaveURL(/#\/faucet$/);
    await expect(sheet).toBeHidden();
  });
});
