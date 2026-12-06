/**
 * The header's time-zone setting: UTC by default, any IANA zone on request, kept
 * in a cookie across reloads, and UTC again when the cookie isn't a zone.
 */
import { expect, open, SOL_MARKET, test } from "./fixtures";

const tzSwitch = (page: import("@playwright/test").Page) => page.getByTestId("tz-switch");
/** The SOL price market's card on the list: its question carries the close time. */
const solCard = (page: import("@playwright/test").Page) => page.locator("article", { has: page.locator(`a[href="#/m/${SOL_MARKET}"]`) });

test.describe("times", () => {
  test("are in UTC by default", async ({ page }) => {
    await open(page, "/");
    await expect(tzSwitch(page)).toHaveText(/UTC/);
    await expect(solCard(page).getByRole("heading")).toHaveText(/ at \d{2}:\d{2} UTC, \w{3} \d{1,2} \w{3}\?$/);
    await open(page, `/m/${SOL_MARKET}`);
    const close = page.locator("main header time").first();
    await expect(close).toHaveText(/^\d{2}:\d{2} UTC, \d{1,2} \w{3}$/);
    await expect(close).not.toHaveAttribute("title");
  });

  test("follow the zone picked in the header, on cards and the market page, after a reload too", async ({ page }) => {
    await open(page, "/");
    const before = (await solCard(page).getByRole("heading").textContent())!;
    await tzSwitch(page).click();
    await page.getByLabel("Any other time zone").fill("kolkata");
    await page.getByRole("list", { name: "Time zones" }).getByRole("button", { name: /Asia\/Kolkata/ }).click();
    await expect(tzSwitch(page)).toHaveText(/GMT\+5:30/);
    // The same close, five and a half hours later on the clock.
    const heading = solCard(page).getByRole("heading");
    await expect(heading).toHaveText(/ at \d{1,2}:\d{2} (AM|PM) GMT\+5:30, \w{3} \d{1,2} \w{3}\?$/);
    expect(await heading.textContent()).not.toBe(before);
    await expect(heading.getByRole("link")).toHaveAttribute("title", / at \d{2}:\d{2} UTC, .+\?$/);

    await open(page, `/m/${SOL_MARKET}`);
    const close = page.locator("main header time").first();
    await expect(close).toHaveText(/^\d{1,2}:\d{2} (AM|PM) GMT\+5:30, \d{1,2} \w{3}$/);
    // Hovering it gives the time in UTC.
    await expect(close).toHaveAttribute("title", /^\d{2}:\d{2} UTC, \w{3} \d{1,2} \w{3} \d{4}$/);
    await expect(page.getByRole("heading", { level: 1 })).toContainText("GMT+5:30, ");

    await page.reload();
    await page.clock.runFor(500);
    await expect(tzSwitch(page)).toHaveText(/GMT\+5:30/);
    await expect(page.locator("main header time").first()).toContainText("GMT+5:30, ");
    const cookies = await page.context().cookies();
    expect(cookies.find((c) => c.name === "predicant_tz")?.value).toBe("Asia%2FKolkata");

    // And back to UTC.
    await tzSwitch(page).click();
    await page.getByRole("radio", { name: /^UTC/ }).click();
    await expect(page.locator("main header time").first()).toContainText(" UTC, ");
  });

  test("fall back to UTC when the saved zone isn't one", async ({ page, baseURL }) => {
    await page.context().addCookies([{ name: "predicant_tz", value: "Mars%2FOlympus_Mons", url: baseURL! }]);
    await open(page, `/m/${SOL_MARKET}`);
    await expect(tzSwitch(page)).toHaveText(/UTC/);
    await expect(page.locator("main header time").first()).toContainText(" UTC, ");
  });

  test("on the create form are read in the chosen zone", async ({ page }) => {
    await open(page, "/create");
    await page.getByRole("button", { name: "Mon 7" }).click();
    await page.getByRole("list", { name: "NBA games" }).getByRole("button", { name: /^YES if the Indiana Pacers win/ }).click();
    await expect(page.getByLabel("Trading closes (UTC)")).toHaveValue("2026-12-08 00:00");
    await tzSwitch(page).click();
    await page.getByLabel("Any other time zone").fill("new york");
    await page.getByRole("list", { name: "Time zones" }).getByRole("button", { name: /America\/New York/ }).click();
    await expect(page.getByLabel("Trading closes (EST)")).toHaveValue("2026-12-07 19:00");
    // The game list's kickoff times follow too.
    await expect(page.getByRole("list", { name: "NBA games" })).toContainText("EST");
  });
});
