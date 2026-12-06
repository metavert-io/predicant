import { describe, expect, it } from "vitest";
import { headline, ruleText, title } from "./render";
import { CRICKET_NO_NOTE, cricketTemplate, dayMonth, espnMlbSideSource, espnTemplate, mlbTemplate, recognize, settleExamples, SOCCER_NO_NOTE, noaaTemplate, shortDate, temperatureWords, treasuryTemplate, webRuleView, type WebDraft } from "./webproof";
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
    expect(headline(webMarket(knyc, { station_name: "New York City, Central Park" }))).toBe(
      "Will New York City, Central Park (KNYC) report 30 °C (86 °F) or more before 6 Dec 2026, 05:00 UTC?",
    );
    expect(headline(webMarket(knyc))).toBe("Will weather station KNYC report a temperature at or above 30.0 °C before 6 Dec 2026, 05:00 UTC?");
    // Team labels on a weather market change nothing.
    expect(headline(webMarket(knyc, teams("A", "B")))).toBe("Will weather station KNYC report a temperature at or above 30.0 °C before 6 Dec 2026, 05:00 UTC?");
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

describe("world football and cricket", () => {
  const nba = espnTemplate({ sport: "basketball", league: "nba", event: "401705123", team: "BOS" });
  const ind = cricketTemplate({ league: "24286", event: "1529235", team: "IND", multiDay: false });
  const odi = (labels?: MarketLabels | null) => webMarket(ind, labels);

  it("builds the cricket rule exactly as the CLI's live markets: the post guard and the string true", () => {
    expect(ind.sources[0]).toEqual({
      url: "https://site.api.espn.com/apis/site/v2/sports/cricket/24286/summary?event=1529235",
      check: {
        type: "json",
        guard: { select: { type: "pointer", pointer: "/header/competitions/0/status/type/state" }, equals: '"post"' },
        select: { type: "find", array: "/header/competitions/0/competitors", key: "/team/abbreviation", key_value: '"IND"', field: "/winner" },
        test: { type: "equals", value: '"true"' },
      },
    });
    expect([ind.mode, ind.maxAgeSecs, ind.graceSecs]).toEqual(["final_result", 300, 172_800]);
    expect(cricketTemplate({ league: "24270", event: "1528711", team: "AUS", multiDay: true }).graceSecs).toBe(604_800);
    // ESPN's own case is kept (the template matches it exactly).
    const mali = cricketTemplate({ league: "24889", event: "1563763", team: "Mali", multiDay: false }).sources[0].check;
    expect(mali.type === "json" && mali.select.type === "find" && mali.select.key_value).toBe('"Mali"');
  });

  it("titles a cricket match with its class and date, day first", () => {
    expect(headline(odi({ yes_team: "India", other_team: "Sri Lanka", event_date: "2026-12-13", match_class: "ODI" }))).toBe("Will India beat Sri Lanka? (ODI, 13 Dec)");
    expect(headline(odi({ yes_team: "India", other_team: "Sri Lanka", event_date: "2026-12-13" }))).toBe("Will India beat Sri Lanka? (13 Dec)");
    expect(headline(odi({ yes_team: "India", other_team: "Sri Lanka" }))).toBe("Will India beat Sri Lanka?");
    expect(headline(odi())).toBe("Will IND win ESPN cricket match 1529235?");
    expect(headline(odi({ yes_team: "India" }))).toBe("Will IND win ESPN cricket match 1529235?");
    expect([dayMonth("2026-12-13"), dayMonth("2027-01-05"), dayMonth("13 Dec")]).toEqual(["13 Dec", "5 Jan", null]);
  });

  it("recognizes only the exact cricket rule", () => {
    const r = (draft: WebDraft) => recognize({ url: draft.sources[0].url, check: draft.sources[0].check, mode: draft.mode });
    expect(r(ind)?.id).toBe("cricket");
    expect(r({ ...ind, graceSecs: 604_800 })?.id).toBe("cricket");
    const tweak = (f: (c: Record<string, unknown>) => void): WebDraft => {
      const c = JSON.parse(JSON.stringify(ind.sources[0].check));
      f(c);
      return { ...ind, sources: [{ ...ind.sources[0], check: c }] };
    };
    // The boolean true (ESPN never writes it for a cricket winner), the completed guard, another guard value: not the template.
    expect(r(tweak((c) => ((c.test as { value: string }).value = "true")))).toBeNull();
    expect(r(tweak((c) => ((c.guard as { select: { pointer: string } }).select.pointer = "/header/competitions/0/status/type/completed")))).toBeNull();
    expect(r(tweak((c) => ((c.guard as { equals: string }).equals = '"in"')))).toBeNull();
    expect(r({ ...ind, mode: "before_deadline" })).toBeNull();
    expect(r({ ...ind, sources: [{ ...ind.sources[0], url: ind.sources[0].url.replace("/24286/", "/bbl/") }] })).toBeNull();
    // The basketball-style ESPN rule on a cricket URL isn't recognized either (cricket has no completed field).
    const espnShape = espnTemplate({ sport: "cricket", league: "24286", event: "1529235", team: "IND" });
    expect(r(espnShape)).toBeNull();
  });

  it("titles soccer without 'the', on the new leagues too", () => {
    const ligue1 = espnTemplate({ sport: "soccer", league: "fra.1", event: "401876370", team: "PSG" });
    expect(headline(webMarket(ligue1, teams("Paris Saint-Germain", "Paris FC", "2026-12-12")))).toBe("Will Paris Saint-Germain beat Paris FC (Dec 12)?");
    expect(headline(webMarket(ligue1))).toBe("Will PSG win ESPN FRA.1 game 401876370?");
    const ucl = espnTemplate({ sport: "soccer", league: "uefa.champions", event: "401915285", team: "BAR" });
    expect(headline(webMarket(ucl, teams("Barcelona", "Manchester City", "2026-12-08")))).toBe("Will Barcelona beat Manchester City (Dec 8)?");
  });

  it("says plainly what counts as NO: in the rule text and the settle examples", () => {
    const ligue1 = webMarket(espnTemplate({ sport: "soccer", league: "fra.1", event: "401876370", team: "PSG" }));
    expect(ruleText("web_proof", ligue1.rule, CLOSE)).toContain(SOCCER_NO_NOTE);
    expect(ruleText("web_proof", odi().rule, CLOSE)).toContain(CRICKET_NO_NOTE);
    expect(CRICKET_NO_NOTE).toContain("A tie, draw or no result counts as NO");
    expect(CRICKET_NO_NOTE).toContain("postponed or abandoned match");
    expect(ruleText("web_proof", webMarket(nba).rule, CLOSE)).not.toContain("counts as NO");
    const [yes, no] = settleExamples(odi().rule as never, CLOSE);
    expect(yes.body).toContain("ESPN marks the match finished with IND as the winner");
    expect(no.body).toContain("a tie, a draw, no result, or a postponed or abandoned match");
    const [, soccerNo] = settleExamples(ligue1.rule as never, CLOSE);
    expect(soccerNo.body).toContain("(a draw included)");
  });
});
