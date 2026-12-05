/** Health: the deployment's Health page loads and renders every section with no page errors. */
import { expect, expectClean, open, test } from "./fixtures";

test("the Health page loads with no page errors", async ({ page, watch }) => {
  await open(page, "/health");
  await expect(page.getByRole("heading", { name: "How this deployment is running" })).toBeVisible({ timeout: 30_000 });
  await expect(page.locator("#h-summary")).toBeVisible({ timeout: 30_000 });
  const tabs = page.getByRole("tablist", { name: "Health sections" }).getByRole("tab");
  const n = await tabs.count();
  expect(n).toBeGreaterThan(0);
  for (let i = 0; i < n; i++) {
    await tabs.nth(i).click();
    await expect(page.getByRole("tabpanel")).toBeVisible();
    await page.waitForTimeout(400);
  }
  // The deployment's own warnings are content here, not error toasts.
  await expectClean(page, watch);
});
