import { expect, open, overflowX, test } from "./fixtures";

test.describe("the portfolio", () => {
  test("sorts positions soonest-settling first, and by any column", async ({ page }) => {
    await open(page, "/portfolio");
    const table = page.getByRole("region", { name: "Positions" }).getByRole("table");
    const settles = table.getByRole("columnheader", { name: "Settles" });
    await expect(settles).toHaveAttribute("aria-sort", "ascending");
    await expect(table.getByRole("row").nth(1)).toContainText("awaiting result");

    const worth = table.getByRole("columnheader", { name: "Now worth" });
    await worth.getByRole("button").click();
    await expect(worth).toHaveAttribute("aria-sort", "descending");
    await expect(settles).toHaveAttribute("aria-sort", "none");
    const values = await table.locator("tbody tr td:nth-child(4)").allTextContents();
    const nums = values.map((v) => Number(v.replace(/,/g, "")));
    expect(nums).toEqual([...nums].sort((a, b) => b - a));
    await worth.getByRole("button").click();
    await expect(worth).toHaveAttribute("aria-sort", "ascending");
  });

  test("shows the record, the gain chart and the history, filtered by result", async ({ page }) => {
    await open(page, "/portfolio");
    const record = page.getByRole("region", { name: "Your record" });
    await expect(record).toContainText("Win rate");
    await expect(record.getByRole("img", { name: /Realized gain or loss from/ })).toBeVisible();
    const history = page.getByRole("region", { name: "History" });
    const rows = history.getByRole("table").locator("tbody > tr:not([id^='fills'])");
    const won = history.getByRole("button", { name: /^Won \d+$/ });
    const n = Number((await won.textContent())!.replace(/\D/g, ""));
    await won.click();
    await expect(rows).toHaveCount(n);
  });

  test("on a phone: a sort menu, the history as cards, nothing scrolling sideways", async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await open(page, "/portfolio");
    const sortBy = page.getByRole("region", { name: "Positions" }).getByRole("combobox", { name: "Sort by" });
    await expect(sortBy).toBeVisible();
    await sortBy.selectOption("worth-desc");
    await expect(page.getByRole("region", { name: "Positions" }).getByRole("columnheader", { name: "Now worth" })).toHaveAttribute("aria-sort", "descending");
    const history = page.getByRole("region", { name: "History" });
    await expect(history.getByRole("table")).toBeHidden();
    await expect(history.getByRole("listitem").first()).toBeVisible();
    expect(await overflowX(page)).toBeLessThanOrEqual(0);
  });
});
