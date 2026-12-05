import { expect, open, overflowX, test } from "./fixtures";

test.describe("the portfolio", () => {
  test("lists what to redeem first, then what settles next, and sorts by any column", async ({ page }) => {
    await open(page, "/portfolio");
    const region = page.getByRole("region", { name: "Positions" });
    await expect(region.getByRole("tab", { name: /^Open/ })).toHaveAttribute("aria-selected", "true");
    const table = region.getByRole("table");
    const settles = table.getByRole("columnheader", { name: "Settles" });
    await expect(settles).toHaveAttribute("aria-sort", "ascending");
    const rows = table.locator("tbody tr[data-group]");
    await expect(rows.first()).toHaveAttribute("data-group", "redeem");
    await expect(rows.first().getByRole("button", { name: /^Redeem / })).toBeVisible();
    await expect(table.locator('tbody tr[data-group="awaiting"]').first()).toContainText("awaiting result");

    const worth = table.getByRole("columnheader", { name: "Now worth" });
    await worth.getByRole("button").click();
    await expect(worth).toHaveAttribute("aria-sort", "descending");
    await expect(settles).toHaveAttribute("aria-sort", "none");
    await expect(page).toHaveURL(/sort=worth-desc/);
    const values = await table.locator('tbody tr[data-group="trading"] td:nth-child(4)').allTextContents();
    const nums = values.map((v) => Number(v.replace(/,/g, "")));
    expect(nums).toEqual([...nums].sort((a, b) => b - a));
    await worth.getByRole("button").click();
    await expect(worth).toHaveAttribute("aria-sort", "ascending");
  });

  test("lists finished markets under Past, redeemed and lost, and keeps the tab in the URL", async ({ page }) => {
    await open(page, "/portfolio?positions=past");
    const region = page.getByRole("region", { name: "Positions" });
    await expect(region.getByRole("tab", { name: /^Past/ })).toHaveAttribute("aria-selected", "true");
    const table = region.getByRole("table");
    await expect(table.getByRole("columnheader", { name: "Got back" })).toBeVisible();
    await expect(table.locator('tbody tr[data-kind="redeemed"]').first()).toBeVisible();
    await expect(table.locator('tbody tr[data-kind="lost"]', { hasText: "still in your wallet" })).toHaveCount(1);
    await region.getByRole("tab", { name: /^Open/ }).click();
    await expect(page).not.toHaveURL(/positions=/);
    await expect(region.getByRole("columnheader", { name: "Settles" })).toBeVisible();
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
