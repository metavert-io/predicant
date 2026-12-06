/**
 * The world-weather (METAR) and euro exchange-rate (ECB) templates: the rules
 * they build, the headlines they get, the ECB's business days, the pickers'
 * data, and the context line, checked against saved real responses.
 */
import { describe, expect, it } from "vitest";
import awc from "./fixtures-api/awc-metar.json";
import ecbDay from "./fixtures-api/ecb-USD-20261204.json";
import ecbInr from "./fixtures-api/ecb-latest-INR.json";
import ecbJpy from "./fixtures-api/ecb-latest-JPY.json";
import ecbUsd from "./fixtures-api/ecb-latest-USD.json";
import { airportName, AIRPORTS, awcLookup, searchAirports } from "./airports";
import { contextLine, ruleContext } from "./context";
import { easterSunday, ecbCloseTs, ecbLatestUrl, fxAmount, fxNumber, nextTargetDay, noRateReason, parseEcbLatest, rateLevels, rateStep, targetHolidays, upcomingTargetDays, weekdayDayMonth } from "./fx";
import { headline } from "./render";
import type { MarketView } from "./types";
import { draftToJson, ecbTemplate, fixedPoint, metarTemplate, recognize, settleExamples, webRuleView, type WebDraft } from "./webproof";

const CLOSE = 1_796_752_800; // 2026-12-08 18:00 UTC
/** How render.ts headline writes the close. */
/** The close as the app shows it (in UTC, as the tests run). */
const WHEN = "18:00 UTC, Tue 8 Dec";
const AT = { timeZone: "UTC", now: CLOSE };

const market = (draft: WebDraft, close = CLOSE) =>
  ({
    rule_kind: "web_proof" as const,
    rule: webRuleView({
      sources: draft.sources,
      sources_needed: draft.sourcesNeeded,
      witnesses: ["0x01", "0x02", "0x03", "0x04"],
      threshold: 3,
      max_age_secs: draft.maxAgeSecs,
      grace_secs: draft.graceSecs,
      mode: draft.mode,
      observe_after: draft.observeAfter,
    }) as unknown as MarketView["rule"],
    close_ts: close,
  }) as Pick<MarketView, "rule_kind" | "rule" | "close_ts">;

/** RFC 6901 JSON pointer, as the witnesses resolve one. */
function at(doc: unknown, pointer: string): unknown {
  let v = doc;
  for (const raw of pointer.split("/").slice(1)) {
    const k = raw.replace(/~1/g, "/").replace(/~0/g, "~");
    if (Array.isArray(v)) v = v[Number(k)];
    else if (v && typeof v === "object") v = (v as Record<string, unknown>)[k];
    else return undefined;
  }
  return v;
}

describe("the METAR template", () => {
  const d = metarTemplate({ icao: "egll", cmp: "gte", celsius: "12" });

  it("builds exactly the agreed rule", () => {
    expect(JSON.parse(draftToJson(d))).toEqual({
      url: "https://aviationweather.gov/api/data/metar?ids=EGLL&format=json",
      mode: "before_deadline",
      max_age_secs: 300,
      grace_secs: 21_600,
      observe_after: 0,
      check: { type: "json", guard: null, select: { type: "pointer", pointer: "/0/temp" }, test: { type: "number", cmp: "gte", value: "12", decimals: 0, allow_string: false } },
    });
    expect(metarTemplate({ icao: "RJTT", cmp: "lt", celsius: "-3" }).sources[0].check).toMatchObject({ test: { value: "-3", decimals: 0 } });
    // Whole degrees only.
    expect(fixedPoint("12.5", 0)).toBeNull();
  });

  it("reads the temperature from a real report", () => {
    const report = awc.filter((r) => r.icaoId === "EGLL");
    const c = d.sources[0].check;
    expect(c.type === "json" && at(report, c.select.type === "pointer" ? c.select.pointer : "")).toBe(9);
  });

  it("gets a plain headline in both units, by the airport's name", () => {
    expect(headline(market(d), AT)).toBe(`Will it reach 12 °C (54 °F) at London Heathrow by ${WHEN}?`);
    expect(headline(market(metarTemplate({ icao: "ZBAA", cmp: "lt", celsius: "-5" })), AT)).toBe(`Will it drop below -5 °C (23 °F) at Beijing Capital by ${WHEN}?`);
    expect(headline(market(metarTemplate({ icao: "LFLL", cmp: "gt", celsius: "0" })), AT)).toBe(`Will it go above 0 °C (32 °F) at airport LFLL by ${WHEN}?`);
    expect(headline({ ...market(metarTemplate({ icao: "LFLL", cmp: "lte", celsius: "3" })), labels: { station_name: "Lyon/Saint-Exupery Arpt, AR, FR" } }, AT)).toBe(
      `Will it drop to 3 °C (37 °F) at Lyon/Saint-Exupery Arpt, AR, FR by ${WHEN}?`,
    );
  });

  it("recognizes only the exact shape", () => {
    const r = (url: string, mode: "before_deadline" | "final_result" = "before_deadline", check = d.sources[0].check) => recognize({ url, check, mode })?.id ?? null;
    expect(r(d.sources[0].url)).toBe("metar");
    expect(r(d.sources[0].url, "final_result")).toBeNull();
    expect(r("https://aviationweather.gov/api/data/metar?ids=egll&format=json")).toBeNull();
    expect(r("https://aviationweather.gov/api/data/metar?format=json&ids=EGLL")).toBeNull();
    expect(r("https://aviationweather.gov/api/data/metar?ids=EGLL,LFPG&format=json")).toBeNull();
    expect(r(d.sources[0].url, "before_deadline", { ...(d.sources[0].check as Extract<typeof d.sources[0]["check"], { type: "json" }>), select: { type: "pointer", pointer: "/0/dewp" } })).toBeNull();
  });

  it("explains how it settles in its own words", () => {
    const ex = settleExamples({ ...(market(d).rule as unknown as Parameters<typeof settleExamples>[0]) }, CLOSE);
    expect(ex[0].body).toContain("An airport report fetched before 2026-12-08 18:00:00 UTC shows a temperature at or above 12 °C (54 °F)");
  });
});

describe("the ECB template", () => {
  const d = ecbTemplate({ currency: "USD", date: "2026-12-15", cmp: "gte", rate: "1.09" });

  it("builds exactly the agreed rule, closing and counting from 15:00 UTC in winter", () => {
    expect(JSON.parse(draftToJson(d))).toEqual({
      url: "https://data-api.ecb.europa.eu/service/data/EXR/D.USD.EUR.SP00.A?startPeriod=2026-12-15&endPeriod=2026-12-15&format=jsondata",
      mode: "final_result",
      max_age_secs: 300,
      grace_secs: 259_200,
      observe_after: 1_797_346_800,
      check: {
        type: "json",
        guard: { select: { type: "pointer", pointer: "/structure/dimensions/observation/0/values/0/id" }, equals: '"2026-12-15"' },
        select: { type: "pointer", pointer: "/dataSets/0/series/0:0:0:0:0/observations/0/0" },
        test: { type: "number", cmp: "gte", value: "10900", decimals: 4, allow_string: false },
      },
    });
    expect(new Date(ecbCloseTs("2026-12-15") * 1000).toISOString()).toBe("2026-12-15T15:00:00.000Z");
  });

  it("reads the guard and the rate from a real answer", () => {
    const c = ecbTemplate({ currency: "USD", date: "2026-12-04", cmp: "gte", rate: "1" }).sources[0].check;
    if (c.type !== "json" || !c.guard || c.select.type !== "pointer" || c.guard.select.type !== "pointer") throw new Error("shape");
    expect(JSON.stringify(at(ecbDay, c.guard.select.pointer))).toBe(c.guard.equals);
    expect(at(ecbDay, c.select.pointer)).toBe(1.0801);
  });

  it("gets a plain headline with the currency written as people do", () => {
    expect(headline(market(d))).toBe("Will the euro be worth at least $1.0900 on Tue 15 Dec? (ECB reference rate)");
    expect(headline(market(ecbTemplate({ currency: "JPY", date: "2026-12-15", cmp: "gte", rate: "175" })))).toBe("Will the euro be worth at least ¥175.00 on Tue 15 Dec? (ECB reference rate)");
    expect(headline(market(ecbTemplate({ currency: "INR", date: "2026-12-15", cmp: "gte", rate: "101" })))).toBe("Will the euro be worth at least 101.00 Indian rupees on Tue 15 Dec? (ECB reference rate)");
    expect(headline(market(ecbTemplate({ currency: "GBP", date: "2026-12-15", cmp: "lt", rate: "0.8341" })))).toBe("Will the euro be worth less than £0.8341 on Tue 15 Dec? (ECB reference rate)");
    expect(fxAmount("KRW", 15_234_567n)).toBe("1,523.4567 South Korean won");
    expect(fxAmount("XAU", 12_345n)).toBe("1.2345 XAU");
    expect([fxNumber(10_801n), fxNumber(1_739_500n), fxNumber(1_004_270n)]).toEqual(["1.0801", "173.95", "100.427"]);
  });

  it("recognizes only the exact shape", () => {
    const c = d.sources[0].check;
    const r = (url: string, mode: "final_result" | "before_deadline" = "final_result") => recognize({ url, check: c, mode })?.id ?? null;
    expect(r(d.sources[0].url)).toBe("ecb");
    expect(r(d.sources[0].url, "before_deadline")).toBeNull();
    expect(r(d.sources[0].url.replace("endPeriod=2026-12-15", "endPeriod=2026-12-16"))).toBeNull();
    expect(r(d.sources[0].url.replace("D.USD.", "D.usd."))).toBeNull();
    // A guard for another day is not this template.
    expect(recognize({ url: d.sources[0].url, check: ecbTemplate({ currency: "USD", date: "2026-12-16", cmp: "gte", rate: "1.09" }).sources[0].check, mode: "final_result" })).toBeNull();
    expect(recognize({ url: d.sources[0].url.replace(/2026-12-15/g, "2026-02-30"), check: ecbTemplate({ currency: "USD", date: "2026-02-30", cmp: "gte", rate: "1.09" }).sources[0].check, mode: "final_result" })).toBeNull();
  });

  it("explains how it settles in its own words", () => {
    const ex = settleExamples(market(d, 1_797_346_800).rule as unknown as Parameters<typeof settleExamples>[0], 1_797_346_800);
    expect(ex[0].body).toContain("The ECB publishes that day's euro reference rate and it is at least $1.0900");
  });
});

describe("the ECB's business days (TARGET)", () => {
  it("finds Easter Sunday", () => {
    const known: Record<number, string> = { 2008: "2008-03-23", 2019: "2019-04-21", 2024: "2024-03-31", 2025: "2025-04-20", 2026: "2026-04-05", 2027: "2027-03-28", 2038: "2038-04-25" };
    for (const [y, d] of Object.entries(known)) expect(easterSunday(Number(y))).toBe(d);
  });

  it("closes on weekends, 1 Jan, Good Friday, Easter Monday, 1 May, 25 and 26 Dec", () => {
    expect([...targetHolidays(2026).keys()].sort()).toEqual(["2026-01-01", "2026-04-03", "2026-04-06", "2026-05-01", "2026-12-25", "2026-12-26"]);
    expect(noRateReason("2026-12-05")).toBe("a Saturday");
    expect(noRateReason("2026-12-06")).toBe("a Sunday");
    expect(noRateReason("2027-03-26")).toMatch(/^Good Friday/);
    expect(noRateReason("2027-03-29")).toMatch(/^Easter Monday/);
    expect(noRateReason("2026-12-25")).toMatch(/^Christmas Day/);
    expect(noRateReason("2025-12-26")).toMatch(/^St Stephen's Day/);
    expect(noRateReason("2027-01-01")).toMatch(/^New Year's Day/);
    expect(noRateReason("2026-02-30")).toBe("not a date");
    // US holidays are business days for the ECB.
    expect(noRateReason("2026-11-26")).toBeNull();
    expect(noRateReason("2026-12-24")).toBeNull();
    expect(nextTargetDay("2026-12-24")).toBe("2026-12-28");
    expect(nextTargetDay("2026-12-31")).toBe("2027-01-04");
  });

  it("offers only business days whose rate is at least an hour away", () => {
    const t0 = Date.parse("2026-12-04T00:00:00Z") / 1000;
    const days = upcomingTargetDays(t0, 20);
    expect(days.slice(0, 3)).toEqual(["2026-12-04", "2026-12-07", "2026-12-08"]);
    expect(days).toContain("2026-12-24");
    expect(days).not.toContain("2026-12-25");
    expect(days).not.toContain("2027-01-01");
    expect(days.every((d) => noRateReason(d) === null)).toBe(true);
    // At 14:30 UTC on the 4th, that day's rate is too close.
    expect(upcomingTargetDays(Date.parse("2026-12-04T14:30:00Z") / 1000, 1)).toEqual(["2026-12-07"]);
  });

  it("publishes at 16:00 Frankfurt time: 15:00 UTC in winter, 14:00 UTC in summer", () => {
    const utc = (d: string) => new Date(ecbCloseTs(d) * 1000).toISOString().slice(11, 16);
    expect([utc("2026-03-27"), utc("2026-03-30"), utc("2026-07-15"), utc("2026-10-23"), utc("2026-10-26")]).toEqual(["15:00", "14:00", "14:00", "14:00", "15:00"]);
    expect(weekdayDayMonth("2027-01-04")).toBe("Mon 4 Jan");
  });
});

describe("the pickers' data", () => {
  it("lists airports with unique codes and finds them by city, country, code or name", () => {
    expect(AIRPORTS.length).toBeGreaterThanOrEqual(60);
    expect(new Set(AIRPORTS.map((a) => a[0])).size).toBe(AIRPORTS.length);
    expect(searchAirports("london").map((a) => a.icao)).toEqual(["EGLL", "EGKK"]);
    expect(searchAirports("sao paulo").map((a) => a.icao)).toEqual(["SBGR"]);
    expect(searchAirports("japan").map((a) => a.icao)).toEqual(["RJTT", "RJAA", "RJBB"]);
    expect(searchAirports("rjtt").map((a) => a.icao)).toEqual(["RJTT"]);
    expect(searchAirports("ohare").map((a) => a.icao)).toEqual(["KORD"]);
    expect(airportName("EGLL")).toBe("London Heathrow");
  });

  it("reads reports from a saved Aviation Weather Center answer, as the gateway does", () => {
    const r = awcLookup(awc, ["EGLL", "RJTT", "ZZZZ"]);
    expect(r.reports.map((x) => [x.icao, x.temp_c])).toEqual([
      ["EGLL", 9],
      ["RJTT", 15],
    ]);
    expect(r.reports[0].observed_ts).toBe(1_796_568_600);
    expect(r.missing).toEqual(["ZZZZ"]);
  });

  it("reads the latest ECB rate and offers round levels around it", () => {
    expect(ecbLatestUrl("USD")).toBe("https://data-api.ecb.europa.eu/service/data/EXR/D.USD.EUR.SP00.A?lastNObservations=1&format=jsondata");
    expect(parseEcbLatest(ecbUsd)).toEqual({ date: "2026-12-04", rate: 1.0801 });
    expect(parseEcbLatest(ecbJpy)).toEqual({ date: "2026-12-04", rate: 173.95 });
    expect(parseEcbLatest({})).toBeNull();
    expect(rateLevels(1.0801)).toEqual(["1.0750", "1.0800", "1.0850", "1.0900"]);
    expect(rateLevels(173.95)).toEqual(["172.0000", "173.0000", "174.0000", "175.0000"]);
    expect(rateLevels(parseEcbLatest(ecbInr)!.rate)).toEqual(["99.5000", "100.0000", "100.5000", "101.0000"]);
    expect(rateStep(0.83413)).toBe(0.005);
    expect(rateStep(1425.57)).toBe(10);
  });
});

describe("the context line", () => {
  it("says which airport and where its reports come from", () => {
    const c = ruleContext(market(metarTemplate({ icao: "EGLL", cmp: "gte", celsius: "12" })));
    expect(c).toMatchObject({ kind: "weather", network: "metar", station: "EGLL", station_name: "London Heathrow", city: "London", country: "United Kingdom", threshold: "12", threshold_f: "54" });
    expect(contextLine(market(metarTemplate({ icao: "EGLL", cmp: "gte", celsius: "12" })), { timeZone: "UTC", now: CLOSE })).toBe(
      "Will it reach 12 °C (54 °F) at London Heathrow, United Kingdom by 18:00 UTC, Tue 8 Dec? Read from the airport's METAR reports (Aviation Weather Center, US National Weather Service).",
    );
  });

  it("says which rate, which day and when it closes", () => {
    const m = market(ecbTemplate({ currency: "INR", date: "2026-12-15", cmp: "gte", rate: "101" }), 1_797_346_800);
    expect(ruleContext(m)).toMatchObject({ kind: "fx", currency: "INR", currency_name: "Indian rupee", date: "2026-12-15", rate: "101", rate_display: "101.00 Indian rupees" });
    expect(contextLine(m, { timeZone: "UTC", now: CLOSE })).toBe(
      "The European Central Bank's reference rate for 2026-12-15: how many Indian rupees one euro buys. YES if it is at least 101.00 Indian rupees. Trading closes 15:00 UTC, Tue 15 Dec, around when the ECB publishes it.",
    );
  });
});
