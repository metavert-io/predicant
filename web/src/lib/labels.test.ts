import { describe, expect, it } from "vitest";
import { headline, title } from "./render";
import { contextLine } from "./context";
import { espnMlbSideSource, espnTemplate, mlbTemplate, noaaTemplate, shortDate, temperatureWords, treasuryTemplate, webRuleView, type WebDraft } from "./webproof";
import type { MarketLabels, MarketView } from "./types";

const CLOSE = 1_796_533_200; // 2026-12-06 05:00 UTC

const webMarket = (draft: WebDraft, labels?: MarketLabels | null) => ({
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
  close_ts: CLOSE,
  labels,
});

const teams = (yes: string, other: string, event_date?: string): MarketLabels => ({ yes_team: yes, other_team: other, ...(event_date ? { event_date } : {}) });

describe("headline with the gateway's labels", () => {
  const nba = espnTemplate({ sport: "basketball", league: "nba", event: "401705123", team: "BOS" });

  it("names an ESPN game's teams, YES team first, with its date", () => {
    expect(headline(webMarket(nba, teams("Boston Celtics", "New York Knicks", "2026-12-07")))).toBe("Will the Boston Celtics beat the New York Knicks (Dec 7)?");
    expect(headline(webMarket(nba, teams("Boston Celtics", "New York Knicks")))).toBe("Will the Boston Celtics beat the New York Knicks?");
    // Soccer clubs go without "the".
    const epl = espnTemplate({ sport: "soccer", league: "eng.1", event: "740001", team: "ARS" });
    expect(headline(webMarket(epl, teams("Arsenal", "Chelsea", "2026-04-03")))).toBe("Will Arsenal beat Chelsea (Apr 3)?");
  });

  it("keeps today's title without labels, or with labels that don't fit the template", () => {
    expect(headline(webMarket(nba))).toBe("Will BOS win ESPN NBA game 401705123?");
    expect(headline(webMarket(nba, null))).toBe("Will BOS win ESPN NBA game 401705123?");
    expect(headline(webMarket(nba, { yes_team: "Boston Celtics" }))).toBe("Will BOS win ESPN NBA game 401705123?");
    expect(headline(webMarket(nba, { station_name: "Somewhere" }))).toBe("Will BOS win ESPN NBA game 401705123?");
    // A bad date is left out rather than guessed.
    expect(headline(webMarket(nba, teams("Boston Celtics", "New York Knicks", "Dec 7")))).toBe("Will the Boston Celtics beat the New York Knicks?");
  });

  it("names an MLB game's teams", () => {
    const mlb = mlbTemplate({ gamePk: "778412", side: "home" });
    expect(headline(webMarket(mlb))).toBe("Will the home team win MLB game 778412?");
    expect(headline(webMarket(mlb, teams("New York Yankees", "Boston Red Sox", "2027-04-03")))).toBe("Will the New York Yankees beat the Boston Red Sox (Apr 3)?");
    // A second source doesn't change the first source's headline.
    const two: WebDraft = { ...mlb, sources: [...mlb.sources, espnMlbSideSource({ event: "401800001", side: "home" })], sourcesNeeded: 2 };
    expect(headline(webMarket(two, teams("New York Yankees", "Boston Red Sox", "2027-04-03")))).toBe("Will the New York Yankees beat the Boston Red Sox (Apr 3)?");
  });

  it("names a weather station and gives the threshold in both units", () => {
    const knyc = noaaTemplate({ station: "KNYC", cmp: "gte", celsius: "30" });
    const o = { now: CLOSE };
    expect(headline(webMarket(knyc, { station_name: "New York City, Central Park" }), o)).toBe(
      "Will New York City, Central Park (KNYC) report 30 °C (86 °F) or more before 05:00 UTC, Sun 6 Dec?",
    );
    expect(headline(webMarket(knyc), o)).toBe("Will weather station KNYC report a temperature at or above 30.0 °C before 05:00 UTC, Sun 6 Dec?");
    // Team labels on a weather market change nothing.
    expect(headline(webMarket(knyc, teams("A", "B")), o)).toBe("Will weather station KNYC report a temperature at or above 30.0 °C before 05:00 UTC, Sun 6 Dec?");
  });

  it("names the station of a two-source weather market by its first source, and the other source in the line under it", () => {
    // Devnet's Byyoyzo2… as the gateway serves it: NWS at KDEN, then Open-Meteo at the same spot, both must agree.
    const nws = noaaTemplate({ station: "KDEN", cmp: "lte", celsius: "-5" });
    const meteo = { url: "https://api.open-meteo.com/v1/forecast?latitude=39.8561&longitude=-104.6737&current=temperature_2m", check: { type: "json" as const, guard: null, select: { type: "pointer" as const, pointer: "/current/temperature_2m" }, test: { type: "number" as const, cmp: "lte" as const, value: "-50", decimals: 1, allow_string: false } } };
    const two: WebDraft = { ...nws, sources: [...nws.sources, meteo], sourcesNeeded: 2 };
    const m = webMarket(two, { station_name: "Denver, Denver International Airport" });
    expect(headline(m, { now: CLOSE })).toBe("Will Denver, Denver International Airport (KDEN) report -5 °C (23 °F) or less before 05:00 UTC, Sun 6 Dec?");
    expect(headline({ ...m, labels: null }, { now: CLOSE })).toBe("Will weather station KDEN report a temperature at or below -5.0 °C before 05:00 UTC, Sun 6 Dec?");
    // The rule-only title (render::title) takes the first source's question too, not its JSON pointer.
    expect(title("web_proof", m.rule, CLOSE)).toBe("Will weather station KDEN report a temperature at or below -5.0 °C before 2026-12-06 05:00:00 UTC?");
    expect(contextLine(m, { now: CLOSE })).toBe("Will it drop to -5 °C (23 °F) at weather station KDEN by 05:00 UTC, Sun 6 Dec? Read from the National Weather Service station and Open-Meteo; both must agree.");
  });

  it("names a two-source game by its first source", () => {
    const mlb = mlbTemplate({ gamePk: "778412", side: "home" });
    const two: WebDraft = { ...mlb, sources: [...mlb.sources, espnMlbSideSource({ event: "401816943", side: "home" })], sourcesNeeded: 2 };
    expect(title("web_proof", webMarket(two).rule, CLOSE)).toBe("Will the home team win MLB game 778412?");
    // A source that isn't a template first keeps the generic title.
    const odd: WebDraft = { ...two, sources: [two.sources[1], two.sources[0]] };
    expect(title("web_proof", webMarket(odd).rule, CLOSE)).toMatch(/^site\.api\.espn\.com — .* \(and 1 more source\)$/);
  });

  it("leaves the Treasury template and the rule-only title alone", () => {
    const debt = treasuryTemplate({ date: "2026-12-01", cmp: "gt", dollars: "38000000000000" });
    expect(headline(webMarket(debt, teams("A", "B")))).toBe("Will US total public debt on 2026-12-01 be above $38,000,000,000,000?");
    // title() is the rule-only title (direct RPC mode): no labels.
    expect(title("web_proof", webMarket(nba).rule, CLOSE)).toBe("Will BOS win ESPN NBA game 401705123?");
  });

  it("formats dates and temperatures like render.rs", () => {
    expect([shortDate("2026-12-07"), shortDate("2025-09-28"), shortDate("2026-13-01"), shortDate(undefined)]).toEqual(["Dec 7", "Sep 28", null, null]);
    expect(temperatureWords("lt", -45n)).toBe("less than -4.5 °C (23.9 °F)");
    expect(temperatureWords("lte", 155n)).toBe("15.5 °C (59.9 °F) or less");
    expect(temperatureWords("gt", 0n)).toBe("more than 0 °C (32 °F)");
  });
});
