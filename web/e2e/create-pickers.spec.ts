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

test("the finders fit a phone screen", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 900 });
  await open(page, "/create");
  await page.getByRole("button", { name: "Mon 7" }).click();
  await page.getByRole("list", { name: "NBA games" }).getByRole("button", { name: /^YES if the Miami Heat win/ }).click();
  expect(await overflowX(page)).toBeLessThanOrEqual(0);
  await page.getByRole("button", { name: /Temperature reading/ }).click();
  expect(await overflowX(page)).toBeLessThanOrEqual(0);
});

test("a price market starts as a dollar level, with round levels near the live price to pick", async ({ page }) => {
  await open(page, "/create");
  await page.getByRole("button", { name: /^Price/ }).click();
  const kinds = page.getByRole("radiogroup", { name: "What the market asks" });
  await expect(kinds.getByRole("radio", { name: /Above or below a price/ })).toHaveAttribute("aria-checked", "true");
  // The demo's SOL/USD is near $141.86: levels $2 apart around it, the first one above it filled in.
  const steps = page.getByRole("group", { name: "Prices near the current price" });
  await expect(steps.getByRole("button")).toHaveText(["$136", "$138", "$140", "$142", "$144", "$146"]);
  await expect(page.locator("#price")).toHaveValue("142");
  await expect(preview(page)).toContainText(/^Will SOL\/USD be \$142 or higher at \d\d:\d\d UTC, \w{3} \d+ \w{3}\?$/);
  await steps.getByRole("button", { name: "$138" }).click();
  await expect(steps.getByRole("button", { name: "$138" })).toHaveAttribute("aria-pressed", "true");
  await page.locator("#cmp").selectOption("lt");
  await expect(preview(page)).toContainText("Will SOL/USD be below $138 at");
  // A move from the opening price is still there, as a second choice.
  await kinds.getByRole("radio", { name: /move from the price when trading opens/ }).click();
  await expect(preview(page)).toContainText("Will SOL/USD be at least 5% above its price when trading opens, at");
  expect(await overflowX(page)).toBe(0);
  // On a phone the choices and the levels wrap within the page.
  await page.setViewportSize({ width: 390, height: 844 });
  await kinds.getByRole("radio", { name: /Above or below a price/ }).click();
  await expect(steps).toBeVisible();
  expect(await overflowX(page)).toBe(0);
});
