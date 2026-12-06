import { describe, expect, it } from "vitest";
import cbb from "./fixtures-api/espn-cbb-amp.json";
import espnMlb from "./fixtures-api/espn-mlb-20270226.json";
import nba from "./fixtures-api/espn-nba-20261207.json";
import mlbDates from "./fixtures-api/mlb-dates.json";
import mlb from "./fixtures-api/mlb-schedule-20270226.json";
import forecast from "./fixtures-api/nws-forecast.json";
import near from "./fixtures-api/nws-near.json";
import obs from "./fixtures-api/nws-obs-KNYC.json";
import point from "./fixtures-api/nws-points.json";
import debt from "./fixtures-api/treasury-latest.json";
import cricketDay from "./fixtures-api/espn-cricket-scorepanel-20261209.json";
import ligue1 from "./fixtures-api/espn-fra1-20261212.json";
import {
  ALL_CRICKET,
  cricketLeagueOf,
  cricketPickable,
  cricketScorepanelUrl,
  cricketShownByDefault,
  PINNED_CRICKET,
  parseCricketScorepanel,
  REGIONS,
  sortCricket,
  CURATED_STATIONS,
  debtSteps,
  espnPickable,
  espnScoreboardUrl,
  fahrenheitToCelsiusText,
  federalHolidays,
  LEAGUES,
  matchEspnMlb,
  nextBusinessDay,
  noRecordReason,
  parseDebt,
  parseEspnScoreboard,
  parseForecastHigh,
  parseLatest,
  parseMlbFirstDate,
  parseMlbSchedule,
  parseNwsStations,
  parsePoint,
  searchStations,
  tagOf,
  uniqueTags,
} from "./pickers";
import { cricketTemplate, espnTemplate } from "./webproof";

describe("ESPN scoreboard", () => {
  const games = parseEspnScoreboard(nba);

  it("reads every game with both teams, away first, in start order", () => {
    expect(games).toHaveLength(4);
    const g = games.find((x) => x.id === "401937103")!;
    expect(g.startTs).toBe(Date.parse("2026-12-08T00:00Z") / 1000);
    expect(g.state).toBe("pre");
    expect(g.teams.map((t) => [t.side, t.abbr, t.name])).toEqual([
      ["away", "MIA", "Miami Heat"],
      ["home", "IND", "Indiana Pacers"],
    ]);
    expect(g.teams[1].logo).toMatch(/^https:\/\/a\.espncdn\.com\//);
    expect(games.map((x) => x.startTs)).toEqual([...games.map((x) => x.startTs)].sort((a, b) => a - b));
  });

  it("builds the rule the template would from a picked team", () => {
    const g = games.find((x) => x.id === "401937103")!;
    const draft = espnTemplate({ sport: "basketball", league: "nba", event: g.id, team: g.teams[1].abbr });
    expect(draft.sources[0].url).toBe("https://site.api.espn.com/apis/site/v2/sports/basketball/nba/summary?event=401937103");
    const check = draft.sources[0].check;
    expect(check.type === "json" && check.select.type === "find" && check.select.key_value).toBe('"IND"');
  });

  it("lets a team with a symbol in its abbreviation be picked (the template matches it exactly)", () => {
    const g = parseEspnScoreboard(cbb)[0];
    const amp = g.teams.find((t) => t.abbr === "TA&M")!;
    expect(espnPickable(g, amp)).toBe(true);
  });

  it("refuses a team the template couldn't match", () => {
    const g = parseEspnScoreboard(nba)[0];
    expect(espnPickable(g, { ...g.teams[0], abbr: "Bos" })).toBe(false);
    expect(espnPickable({ ...g, teams: [g.teams[0], { ...g.teams[1], abbr: g.teams[0].abbr }] }, g.teams[0])).toBe(false);
  });

  it("asks for one day, with the college division filter", () => {
    expect(espnScoreboardUrl(LEAGUES[0], "2026-12-07")).toBe("https://site.api.espn.com/apis/site/v2/sports/basketball/nba/scoreboard?dates=20261207&limit=300");
    expect(espnScoreboardUrl(LEAGUES.find((l) => l.id === "ncaam")!, "2026-12-07")).toContain("&groups=50");
  });

  it("skips malformed events", () => {
    expect(parseEspnScoreboard({ events: [{ id: "1" }, null, "x"] })).toEqual([]);
    expect(parseEspnScoreboard(null)).toEqual([]);
  });
});

describe("MLB schedule", () => {
  const games = parseMlbSchedule(mlb);

  it("reads gamePk, teams and kind", () => {
    const g = games.find((x) => x.id === "868520")!;
    expect(g.teams.map((t) => t.name)).toEqual(["Boston Red Sox", "Minnesota Twins"]);
    expect(g.kind).toBe("Spring training");
    expect(g.teams[0].logo).toBe("https://www.mlbstatic.com/team-logos/111.svg");
  });

  it("finds the next date with games", () => {
    expect(parseMlbFirstDate(mlbDates)).toBe("2027-02-19");
    expect(parseMlbFirstDate({ dates: [] })).toBeNull();
  });

  it("matches ESPN's event for the same game", () => {
    const espn = parseEspnScoreboard(espnMlb);
    const g = games.find((x) => x.id === "868520")!;
    expect(matchEspnMlb(espn, g)).toBe("401916555");
    // Sides swapped: not the same game.
    expect(matchEspnMlb(espn, { ...g, teams: [g.teams[1], g.teams[0]] })).toBeNull();
    // A day later: too far.
    expect(matchEspnMlb(espn, { ...g, startTs: g.startTs + 86_400 })).toBeNull();
  });
});

describe("weather", () => {
  it("lists real stations, searchable by city and code", () => {
    expect(CURATED_STATIONS.length).toBeGreaterThan(80);
    expect(new Set(CURATED_STATIONS.map((s) => s.id)).size).toBe(CURATED_STATIONS.length);
    expect(searchStations("new york").map((s) => s.id)).toEqual(expect.arrayContaining(["KNYC", "KLGA", "KJFK"]));
    expect(searchStations("ohare").map((s) => s.id)).toEqual(["KORD"]);
    expect(searchStations("dallas fort worth").map((s) => s.id)).toContain("KDFW");
    expect(searchStations("chicago o'hare").map((s) => s.id)).toEqual(["KORD"]);
    expect(searchStations("kden").map((s) => s.id)).toEqual(["KDEN"]);
  });

  it("reads the latest observation", () => {
    expect(parseLatest(obs)).toEqual({ celsius: 17.8, ts: Date.parse("2026-12-05T22:51:00+00:00") / 1000 });
    expect(parseLatest({ properties: { timestamp: "2026-12-05T22:51:00+00:00", temperature: { value: null } } })?.celsius).toBeNull();
  });

  it("reads a point's forecast and nearby stations", () => {
    expect(parsePoint(point).forecast).toBe("https://api.weather.gov/gridpoints/OKX/34,45/forecast");
    expect(parsePoint({ properties: { forecast: "https://evil.example/x" } }).forecast).toBeNull();
    expect(parseForecastHigh(forecast)).toMatchObject({ name: "Sunday", fahrenheit: 55 });
    expect(parseNwsStations(near).map((s) => s.id).slice(0, 2)).toEqual(["KNYC", "KLGA"]);
  });

  it("converts °F to the template's tenth of a degree", () => {
    expect(fahrenheitToCelsiusText("86")).toBe("30.0");
    expect(fahrenheitToCelsiusText("90")).toBe("32.2");
    expect(fahrenheitToCelsiusText("32")).toBe("0.0");
    expect(fahrenheitToCelsiusText("-40")).toBe("-40.0");
    expect(fahrenheitToCelsiusText("31.95")).toBe("0.0");
    expect(fahrenheitToCelsiusText("hot")).toBeNull();
  });
});

describe("treasury", () => {
  it("reads the latest figure and offers round amounts near it", () => {
    const d = parseDebt(debt)!;
    expect(d.date).toBe("2026-12-03");
    expect(d.dollars).toBeCloseTo(40_809_295_870_885.48, 2);
    expect(debtSteps(d.dollars)).toEqual([40.8e12, 40.9e12, 41e12, 41.1e12]);
  });

  it("knows the days with no record", () => {
    expect(noRecordReason("2026-12-05")).toBe("a Saturday");
    expect(noRecordReason("2026-12-06")).toBe("a Sunday");
    expect(noRecordReason("2026-12-25")).toBe("Christmas Day, a federal holiday");
    expect(noRecordReason("2026-11-26")).toBe("Thanksgiving Day, a federal holiday");
    // July 4, 2026 is a Saturday: observed Friday the 3rd.
    expect(noRecordReason("2026-07-03")).toBe("Independence Day, a federal holiday");
    expect(noRecordReason("2026-12-07")).toBeNull();
    expect(federalHolidays(2027).get("2027-01-18")).toBe("Martin Luther King Jr. Day");
    expect(federalHolidays(2027).get("2027-05-31")).toBe("Memorial Day");
  });

  it("finds the next business day", () => {
    expect(nextBusinessDay("2026-12-04")).toBe("2026-12-07");
    expect(nextBusinessDay("2026-12-24")).toBe("2026-12-28");
  });
});

describe("tags", () => {
  it("turns names into valid tags", () => {
    expect(tagOf("Trail Blazers")).toBe("trail-blazers");
    expect(tagOf("Texas A&M")).toBe("texas-aandm");
    expect(tagOf("Atlético Madrid")).toBe("atletico-madrid");
    expect(tagOf("Wolverhampton Wanderers Football Club")).toBe("wolverhampton-wanderers");
    expect(tagOf("!!!")).toBeNull();
    expect(uniqueTags(["nba", "pacers", "nba", null, "heat", "x"])).toEqual(["nba", "pacers", "heat"]);
  });
});

describe("world football leagues", () => {
  it("groups every league by region, each with its own id and tag", () => {
    expect(new Set(LEAGUES.map((l) => l.region))).toEqual(new Set(REGIONS));
    expect(new Set(LEAGUES.map((l) => l.id)).size).toBe(LEAGUES.length);
    for (const l of LEAGUES) expect(l.tag).toMatch(/^[a-z0-9-]{1,24}$/);
    const soccer = LEAGUES.filter((l) => l.sport === "soccer");
    expect(new Set(soccer.map((l) => l.tag)).size).toBe(soccer.length);
    // Checked against ESPN's live scoreboard (each answered 200 with its league).
    const codes = soccer.map((l) => l.league);
    for (const c of ["fra.1", "uefa.europa", "uefa.europa.conf", "ned.1", "por.1", "sco.1", "tur.1", "mex.1", "ksa.1", "aus.1", "conmebol.libertadores", "eng.fa", "esp.copa_del_rey"]) expect(codes).toContain(c);
    const region = (id: string) => LEAGUES.find((l) => l.id === id)?.region;
    expect([region("ligue1"), region("ligamx"), region("aleague"), region("mls"), region("bbl")]).toEqual(["Europe", "Latin America", "Asia & Oceania", "North America", "Cricket"]);
    expect(espnScoreboardUrl(LEAGUES.find((l) => l.id === "copadelrey")!, "2026-12-16")).toBe(
      "https://site.api.espn.com/apis/site/v2/sports/soccer/esp.copa_del_rey/scoreboard?dates=20261216&limit=300",
    );
  });

  it("reads a Ligue 1 day and builds the soccer rule from a pick", () => {
    const games = parseEspnScoreboard(ligue1);
    expect(games).toHaveLength(5);
    const g = games.find((x) => x.id === "401876370")!;
    expect(g.teams.map((t) => [t.side, t.abbr, t.name])).toEqual([
      ["away", "PAR", "Paris FC"],
      ["home", "PSG", "Paris Saint-Germain"],
    ]);
    expect(g.teams.every((t) => espnPickable(g, t))).toBe(true);
    const draft = espnTemplate({ sport: "soccer", league: "fra.1", event: g.id, team: "PSG" });
    expect(draft.sources[0].url).toBe("https://site.api.espn.com/apis/site/v2/sports/soccer/fra.1/summary?event=401876370");
  });
});

describe("cricket score panel", () => {
  const games = parseCricketScorepanel(cricketDay);

  it("reads every match with its competition and class", () => {
    expect(cricketScorepanelUrl("2026-12-09")).toBe("https://site.web.api.espn.com/apis/site/v2/sports/cricket/scorepanel?dates=20261209");
    expect(games).toHaveLength(7);
    const test = games.find((g) => g.id === "1528711")!;
    expect(test.teams.map((t) => [t.side, t.abbr, t.name])).toEqual([
      ["away", "NZ", "New Zealand"],
      ["home", "AUS", "Australia"],
    ]);
    expect(test.startTs).toBe(Date.parse("2026-12-09T02:20Z") / 1000);
    expect(test.cricket).toEqual({ leagueId: "24270", leagueName: "New Zealand tour of Australia 2026/27", classCard: "Test", multiDay: true, international: true, youth: false });
    const t20 = games.find((g) => g.id === "1557466")!;
    expect([t20.cricket?.classCard, t20.cricket?.multiDay, t20.cricket?.leagueId]).toEqual(["Twenty20", false, "20921"]);
    expect(games.find((g) => g.id === "1564326")?.cricket?.youth).toBe(true);
    expect(games.find((g) => g.id === "1543896")?.cricket).toMatchObject({ classCard: "Women's Test", international: true, multiDay: true });
    // Colours come with a # on the panel; logos from ESPN's CDN.
    expect(test.teams[1].color).toMatch(/^[0-9a-fA-F]{6}$/);
  });

  it("lists pinned competitions first and hides youth and minor matches until Show all", () => {
    const sorted = sortCricket(games);
    expect(sorted.slice(0, 3).map((g) => g.cricket?.leagueId)).toEqual(["20921", "24270", "24198"]);
    const shown = sorted.filter(cricketShownByDefault).map((g) => g.id);
    // The pinned ones (ILT20, Australia v New Zealand, South Africa v England) and senior internationals.
    expect(shown).toEqual(["1557466", "1528711", "1525670", "1561108", "1543896"]);
    expect(shown).not.toContain("1564326"); // Pakistan Under-19s v England Under-19s
    expect(shown).not.toContain("1552539"); // Plunket Shield
    expect(PINNED_CRICKET.map((l) => l.league)).toEqual(["8044", "20921", "24286", "24270", "24198", "24484", "21275", "8654"]);
    expect(ALL_CRICKET.league).toBe("");
  });

  it("picks sides by ESPN's own abbreviation and builds the cricket rule", () => {
    const test = games.find((g) => g.id === "1528711")!;
    expect(test.teams.every((t) => cricketPickable(test, t))).toBe(true);
    const aus = test.teams[1];
    expect(cricketPickable(test, { ...aus, abbr: "Mali" })).toBe(true);
    // The same abbreviation as the opponent's, in any case, or an opponent still to be decided.
    const same = { ...test, teams: [test.teams[0], { ...aus, abbr: "nz" }] as typeof test.teams };
    expect(cricketPickable(same, same.teams[1])).toBe(false);
    const tba = { ...test, teams: [{ ...test.teams[0], abbr: "TBA", name: "TBA" }, aus] as typeof test.teams };
    expect(cricketPickable(tba, aus)).toBe(false);
    expect(cricketPickable(test, { ...aus, abbr: "A B" })).toBe(false);
    expect(cricketLeagueOf(test)).toMatchObject({ id: "aus-nz", league: "24270", sport: "cricket" });
    expect(cricketLeagueOf(games.find((g) => g.id === "1552539")!)).toMatchObject({ id: "cricket-8828", league: "8828", name: "Plunket Shield", tag: "cricket" });
    const draft = cricketTemplate({ league: test.cricket!.leagueId, event: test.id, team: aus.abbr, multiDay: test.cricket!.multiDay });
    expect(draft.sources[0].url).toBe("https://site.api.espn.com/apis/site/v2/sports/cricket/24270/summary?event=1528711");
    expect(draft.graceSecs).toBe(7 * 86_400);
  });
});
