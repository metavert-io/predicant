/**
 * The create form's pickers ask ESPN (its scoreboards and cricket score panel), MLB, the Weather Service, the
 * Treasury and the European Central Bank directly. The e2e suite runs without network, so these answer
 * from trimmed copies of real responses (src/lib/fixtures-api) and every
 * other request to those hosts gets an empty answer.
 */
import type { Page, Route } from "@playwright/test";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const dir = fileURLToPath(new URL("../src/lib/fixtures-api/", import.meta.url));
const fixture = (name: string) => readFileSync(`${dir}${name}`, "utf8");

const json = (route: Route, body: string | object, status = 200) =>
  route.fulfill({ status, contentType: "application/json", headers: { "access-control-allow-origin": "*" }, body: typeof body === "string" ? body : JSON.stringify(body) });

/** A plain disc for team logos. */
const LOGO = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 28 28"><circle cx="14" cy="14" r="13" fill="#3a3a3a"/></svg>';

export async function routePickerApis(page: Page): Promise<void> {
  await page.route("https://site.api.espn.com/**", (route) => {
    const u = new URL(route.request().url());
    const day = u.searchParams.get("dates");
    if (u.pathname.endsWith("/basketball/nba/scoreboard") && day === "20261207") return json(route, fixture("espn-nba-20261207.json"));
    if (u.pathname.endsWith("/baseball/mlb/scoreboard") && day === "20270226") return json(route, fixture("espn-mlb-20270226.json"));
    if (u.pathname.endsWith("/soccer/fra.1/scoreboard") && day === "20261212") return json(route, fixture("espn-fra1-20261212.json"));
    return json(route, { events: [] });
  });
  // Cricket: the day's matches from ESPN's score panel.
  await page.route("https://site.web.api.espn.com/**", (route) => {
    const u = new URL(route.request().url());
    if (u.pathname.endsWith("/cricket/scorepanel") && u.searchParams.get("dates") === "20261209") return json(route, fixture("espn-cricket-scorepanel-20261209.json"));
    return json(route, { scores: [] });
  });
  await page.route("https://statsapi.mlb.com/**", (route) => {
    const u = new URL(route.request().url());
    // The off-season search: the next date with games is the one the schedule fixture holds.
    if (u.searchParams.get("startDate")) return json(route, { totalGames: 6, dates: [{ date: "2027-02-26" }] });
    if (u.searchParams.get("date") === "2027-02-26") return json(route, fixture("mlb-schedule-20270226.json"));
    return json(route, { totalGames: 0, dates: [] });
  });
  await page.route("https://api.weather.gov/**", (route) => {
    const p = new URL(route.request().url()).pathname;
    if (/^\/stations\/[A-Z0-9]+\/observations\/latest$/.test(p)) return json(route, fixture("nws-obs-KNYC.json"));
    if (p.startsWith("/points/")) return json(route, fixture("nws-points.json"));
    if (p.endsWith("/forecast")) return json(route, fixture("nws-forecast.json"));
    if (p.endsWith("/stations")) return json(route, fixture("nws-near.json"));
    const one = /^\/stations\/([A-Z0-9]+)$/.exec(p);
    if (one) {
      const hit = (JSON.parse(fixture("nws-near.json")).features as Array<{ properties: { stationIdentifier: string } }>).find((f) => f.properties.stationIdentifier === one[1]);
      return hit ? json(route, hit) : json(route, { title: "Not Found" }, 404);
    }
    return json(route, {}, 404);
  });
  await page.route("https://api.fiscaldata.treasury.gov/**", (route) => json(route, fixture("treasury-latest.json")));
  await page.route("https://data-api.ecb.europa.eu/**", (route) => {
    const u = new URL(route.request().url());
    const cur = /\/EXR\/D\.([A-Z]{3})\.EUR\.SP00\.A$/.exec(u.pathname)?.[1];
    if (u.searchParams.get("lastNObservations") === "1" && (cur === "USD" || cur === "JPY" || cur === "INR")) return json(route, fixture(`ecb-latest-${cur}.json`));
    // No observation: the ECB answers with an empty body.
    return route.fulfill({ status: 200, contentType: "application/vnd.sdmx.data+json", headers: { "access-control-allow-origin": "*" }, body: "" });
  });
  // The airports' METAR reports come through a gateway (aviationweather.gov sends no CORS
  // header); the demo answers from the same saved response, and nothing may reach the site.
  await page.route("https://aviationweather.gov/**", (route) => route.abort());
  for (const host of ["https://a.espncdn.com/**", "https://www.mlbstatic.com/**"]) {
    await page.route(host, (route) => route.fulfill({ status: 200, contentType: "image/svg+xml", body: LOGO }));
  }
}
