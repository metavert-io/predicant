/**
 * The create form's finders: pick a game, a team, a weather station or a debt
 * amount without knowing any ids, and get the same rule the template builds
 * from typed ids. Answers come from saved real responses (e2e/apis.ts).
 */
import { expect, open, overflowX, test } from "./fixtures";

const preview = (page: import("@playwright/test").Page) => page.locator("#preview + p");

test("pick an NBA game and the team YES backs", async ({ page }) => {
  await open(page, "/create");
  await page.getByRole("button", { name: "Mon 7" }).click();
  const games = page.getByRole("list", { name: "NBA games" });
  await expect(games.getByRole("listitem")).toHaveCount(4);
  await page.locator("#game-search").fill("pacers");
  await expect(games.getByRole("listitem")).toHaveCount(1);
  await games.getByRole("button", { name: /^YES if the Indiana Pacers win/ }).click();

  await expect(page.getByText("YES if the Indiana Pacers win")).toBeVisible();
  await expect(page.getByText("GET https://site.api.espn.com/apis/site/v2/sports/basketball/nba/summary?event=401937103").first()).toBeVisible();
  await expect(preview(page)).toContainText("IND");
  await expect(page.locator("#close-at")).toHaveValue("2026-12-08 00:00");
  // The ids it filled in are there to check under "Enter the ids by hand".
  await page.getByText("Enter the ids by hand").click();
  await expect(page.locator("#event")).toHaveValue("401937103");
  await expect(page.locator("#team")).toHaveValue("IND");

  const suggested = page.getByRole("group", { name: "Suggested tags" });
  await expect(suggested).toContainText("nba");
  await suggested.getByRole("button", { name: "Add tag pacers" }).click();
  await expect(page.getByRole("button", { name: "Remove tag pacers" })).toBeVisible();
});

test("pick an MLB game in the off-season and add ESPN as a second source", async ({ page }) => {
  await open(page, "/create");
  await page.getByRole("button", { name: /MLB game winner/ }).click();
  await expect(page.getByText("No MLB games on this day.")).toBeVisible();
  await page.getByRole("button", { name: /Feb 26, 2027/ }).click();
  await page.getByRole("list", { name: "MLB games" }).getByRole("button", { name: /^YES if the Boston Red Sox win/ }).click();
  await expect(page.getByText("YES if the Boston Red Sox win")).toBeVisible();
  await expect(page.getByText("Spring training").first()).toBeVisible();
  await expect(page.getByText("GET https://statsapi.mlb.com/api/v1/schedule?sportId=1&gamePk=868520").first()).toBeVisible();

  await page.getByRole("button", { name: "Add ESPN for this game (found 401916555)" }).click();
  await expect(page.locator('input[id^="src-"]')).toHaveValue("401916555");
});

test("pick a weather station by city and a threshold in °F", async ({ page }) => {
  await open(page, "/create");
  await page.getByRole("button", { name: /Temperature reading/ }).click();
  await page.locator("#station-search").fill("denver");
  await page.getByRole("button", { name: /Denver, CO/ }).click();
  await expect(page.getByText("17.8 °C (64.0 °F)")).toBeVisible();
  await expect(page.getByText("Sunday: 55 °F")).toBeVisible();
  await page.locator("#temp").fill("90");
  await expect(page.getByText(/The rule uses 32\.2 °C/)).toBeVisible();
  await expect(preview(page)).toContainText("KDEN");
  await expect(preview(page)).toContainText("32.2");

  // Stations near the one picked, from the Weather Service.
  await page.getByRole("button", { name: "Stations near this one" }).click();
  await expect(page.getByRole("list", { name: "Stations" })).toContainText("KTEB");
});

test("pick a debt amount near the latest figure; a weekend record date is refused", async ({ page }) => {
  await open(page, "/create");
  await page.getByRole("button", { name: /US debt on a date/ }).click();
  await expect(page.getByText("$40,809,295,870,885.48")).toBeVisible();
  // The amount starts just above the latest figure.
  await expect(page.locator("#dollars")).toHaveValue("40900000000000");
  await page.getByRole("button", { name: "$41.0T" }).click();
  await expect(page.locator("#dollars")).toHaveValue("41000000000000");
  await page.locator("#rdate").fill("2026-12-05");
  await expect(page.getByText(/publishes no figure for 2026-12-05 \(a Saturday\)/)).toBeVisible();
});

test("draft a world temperature market at an airport, in °C or °F", async ({ page }) => {
  await open(page, "/create");
  await page.getByRole("button", { name: /World temperature/ }).click();
  await page.locator("#airport-search").fill("tokyo");
  const airports = page.getByRole("list", { name: "Airports" });
  await expect(airports.getByRole("listitem")).toHaveCount(2);
  await airports.getByRole("button", { name: /RJTT/ }).click();
  // The demo's saved report from the Aviation Weather Center.
  await expect(page.getByText("15 °C (59 °F)")).toBeVisible();
  await page.locator("#mtemp").fill("20");
  await expect(page.getByText("The rule uses 20 °C (68 °F)")).toBeVisible();
  await page.getByRole("button", { name: "°F", exact: true }).click();
  await expect(page.locator("#mtemp")).toHaveValue("68");
  await page.locator("#mtemp").fill("70");
  await expect(page.getByText("The rule uses 21 °C (70 °F)")).toBeVisible();
  await expect(page.getByText("GET https://aviationweather.gov/api/data/metar?ids=RJTT&format=json").first()).toBeVisible();
  await expect(preview(page)).toContainText("Will it reach 21 °C (70 °F) at Tokyo Haneda by");
  const suggested = page.getByRole("group", { name: "Suggested tags" });
  await expect(suggested).toContainText("weather");
  await expect(suggested).toContainText("tokyo");
});

test("draft a euro exchange-rate market on an ECB business day", async ({ page }) => {
  await open(page, "/create");
  await page.getByRole("button", { name: /Euro exchange rate/ }).click();
  await expect(page.getByText("1.0801")).toBeVisible();
  // The rate starts at the first round level above the latest one.
  await expect(page.locator("#rate")).toHaveValue("1.0850");
  await page.getByRole("button", { name: "$1.0900" }).click();
  await expect(page.locator("#rate")).toHaveValue("1.0900");
  // Only days the ECB publishes: no weekends, no Christmas.
  const days = page.locator("#edate option");
  await expect(days.first()).toHaveText("Fri 4 Dec 2026");
  await expect(page.locator("#edate")).not.toContainText("Sat 5 Dec");
  await expect(page.locator("#edate")).not.toContainText("Fri 25 Dec");
  await page.locator("#edate").selectOption("2026-12-08");
  await expect(page.locator("#eclose")).toHaveValue("2026-12-08 15:00");
  await expect(page.getByText("GET https://data-api.ecb.europa.eu/service/data/EXR/D.USD.EUR.SP00.A?startPeriod=2026-12-08&endPeriod=2026-12-08&format=jsondata").first()).toBeVisible();
  await expect(preview(page)).toContainText("Will the euro be worth at least $1.0900 on Tue 8 Dec? (ECB reference rate)");

  await page.getByRole("button", { name: "INR", exact: true }).click();
  await expect(page.locator("#rate")).toHaveValue("100.5000");
  await page.getByRole("button", { name: "101.00 Indian rupees" }).click();
  await expect(preview(page)).toContainText("Will the euro be worth at least 101.00 Indian rupees on Tue 8 Dec?");
  const suggested = page.getByRole("group", { name: "Suggested tags" });
  await expect(suggested).toContainText("fx");
  await expect(suggested).toContainText("inr");
});

test("the finders fit a phone screen", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 900 });
  await open(page, "/create");
  await page.getByRole("button", { name: "Mon 7" }).click();
  await page.getByRole("list", { name: "NBA games" }).getByRole("button", { name: /^YES if the Miami Heat win/ }).click();
  expect(await overflowX(page)).toBeLessThanOrEqual(0);
  await page.getByRole("button", { name: /Temperature reading/ }).click();
  expect(await overflowX(page)).toBeLessThanOrEqual(0);
  await page.getByRole("button", { name: /World temperature/ }).click();
  await expect(page.getByText("9 °C (48 °F)")).toBeVisible();
  expect(await overflowX(page)).toBeLessThanOrEqual(0);
  await page.getByRole("button", { name: /Euro exchange rate/ }).click();
  await expect(page.locator("#rate")).toHaveValue("1.0850");
  expect(await overflowX(page)).toBeLessThanOrEqual(0);
});
