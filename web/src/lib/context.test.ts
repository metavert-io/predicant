import { describe, expect, it } from "vitest";
import { contextLine, contextSentence, localWhen, ruleContext } from "./context";
import { espnMlbSideSource, espnTemplate, mlbTemplate, noaaTemplate, treasuryTemplate, webRuleView } from "./webproof";
import { pythRuleView } from "./price";
import { FEEDS } from "./constants";
import type { MarketView, SportsContext, WeatherContext } from "./types";

const NOW = Date.UTC(2026, 11, 4) / 1000;
/** Times are UTC unless a zone is given. */
const UTC = { now: NOW };
const NY = { timeZone: "America/New_York", now: NOW };
const at = (iso: string) => Date.parse(iso) / 1000;

/** The context the gateway builds from ESPN's summary of NHL game 401892859 (context.rs tests). */
const NHL: SportsContext = {
  kind: "sports",
  source: "espn",
  sport: "hockey",
  league: "NHL",
  league_name: "National Hockey League",
  event_id: "401892859",
  season_type: "regular season",
  start_ts: at("2026-12-05T18:00:00Z"),
  neutral_site: false,
  venue: { name: "TD Garden", city: "Boston", state: "MA" },
  home: { name: "Boston Bruins", short_name: "Bruins", abbreviation: "BOS", record: "16-10-1" },
  away: { name: "Detroit Red Wings", short_name: "Red Wings", abbreviation: "DET", record: "10-15-3" },
  yes: "home",
  fetched_ts: 0,
  records_ts: 0,
};

const KMIA: WeatherContext = {
  kind: "weather",
  station: "KMIA",
  station_name: "Miami, Miami International Airport",
  place: "Miami International Airport",
  city: "Miami",
  measure: "temperature",
  unit: "celsius",
  cmp: "gte",
  threshold: "30",
  threshold_f: "86",
  mode: "before_deadline",
  deadline_ts: at("2026-12-06T00:00:00Z"),
  sources: [
    { host: "api.weather.gov", name: "National Weather Service" },
    { host: "api.open-meteo.com", name: "Open-Meteo" },
  ],
  sources_needed: 2,
};

const SOL = FEEDS[0];
const priceMarket = (test: Parameters<typeof pythRuleView>[0]["test"], extra: Partial<MarketView> = {}) => ({
  rule_kind: "pyth_price" as const,
  rule: pythRuleView({ feed_id: SOL.feedIdHex, expo: -8, mint: SOL.mint, test, max_conf_bps: 100, max_delay_secs: 120, witnesses: [], threshold: 3 }) as unknown as MarketView["rule"],
  close_ts: at("2026-12-04T22:00:00Z"),
  ...extra,
});

const webMarket = (draft: ReturnType<typeof noaaTemplate>, closeTs: number) => ({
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
  close_ts: closeTs,
});

describe("the line under a market's question", () => {
  it("spells out a game: teams, records, venue, league, start and the side YES backs", () => {
    expect(contextSentence(NHL, UTC)).toBe(
      "Boston Bruins (16-10-1) host the Detroit Red Wings (10-15-3) at TD Garden, Boston. NHL regular season, 18:00 UTC, Sat 5 Dec. YES if the Bruins win.",
    );
    // In another time zone, named.
    expect(contextSentence(NHL, NY)).toContain("NHL regular season, 1:00 PM EST, Sat 5 Dec.");
  });

  it("leaves out what the source didn't say", () => {
    const bare: SportsContext = {
      ...NHL,
      source: "mlb",
      sport: "baseball",
      league: "MLB",
      season_type: null,
      start_ts: null,
      venue: { name: "Angel Stadium", city: "Anaheim", state: "CA" },
      home: { name: "Los Angeles Angels", short_name: null, abbreviation: null, record: null },
      away: { name: "Houston Astros", short_name: null, abbreviation: null, record: "87-75" },
      yes: "away",
    };
    expect(contextSentence(bare, NY)).toBe("Los Angeles Angels host the Houston Astros (87-75) at Angel Stadium, Anaheim. MLB. YES if the Houston Astros win.");
    expect(contextSentence({ ...bare, yes: null, league: null, venue: null }, NY)).toBe("Los Angeles Angels host the Houston Astros (87-75).");
    expect(contextSentence({ ...NHL, neutral_site: true, venue: { name: "Avicii Arena", city: "Stockholm", state: null } }, NY)).toMatch(/^Boston Bruins \(16-10-1\) and the Detroit Red Wings \(10-15-3\) meet at Avicii Arena, Stockholm\./);
    expect(contextSentence({ ...NHL, sport: "soccer", home: { ...NHL.home, name: "Arsenal", short_name: "Arsenal" }, away: { ...NHL.away, name: "Chelsea" } }, NY)).toMatch(
      /^Arsenal \(16-10-1\) host Chelsea .* YES if Arsenal win\. A draw counts as NO\.$/,
    );
  });

  it("names a cricket match's competition and class, and says what counts as NO", () => {
    const odi: SportsContext = {
      ...NHL,
      sport: "cricket",
      league: "Sri Lanka in India 2026-27",
      league_name: "Sri Lanka tour of India 2026/27",
      season_type: null,
      match_class: "ODI",
      start_ts: 1_797_150_600,
      venue: { name: "Barabati Stadium, Cuttack", city: "Cuttack", state: null },
      home: { name: "India", short_name: "India", abbreviation: "IND", record: null },
      away: { name: "Sri Lanka", short_name: "Sri Lanka", abbreviation: "SL", record: null },
      yes: "home",
    };
    expect(contextSentence(odi, { timeZone: "UTC", now: 1_796_400_000 })).toBe(
      "India host Sri Lanka at Barabati Stadium, Cuttack. Sri Lanka tour of India 2026/27, ODI, 08:30 UTC, Sun 13 Dec. YES if India win. A tie, draw or no result counts as NO.",
    );
  });

  it("names the weather station and both units", () => {
    expect(contextSentence(KMIA, UTC)).toBe(
      "Will it reach 30 °C (86 °F) at Miami International Airport by 00:00 UTC, Sun 6 Dec? Read from the National Weather Service station and Open-Meteo; both must agree.",
    );
    expect(contextSentence({ ...KMIA, place: "Logan International Airport", city: "Boston", cmp: "lte", threshold: "-5", threshold_f: "23", sources: KMIA.sources.slice(0, 1), sources_needed: 1 }, UTC)).toBe(
      "Will it drop to -5 °C (23 °F) at Logan International Airport, Boston by 00:00 UTC, Sun 6 Dec? Read from the National Weather Service station.",
    );
  });

  it("builds a temperature market's line from the rule alone, with the station as its code", () => {
    const m = webMarket(noaaTemplate({ station: "kmia", cmp: "gte", celsius: "30" }), KMIA.deadline_ts);
    const c = ruleContext(m) as WeatherContext;
    expect(c).toMatchObject({ kind: "weather", station: "KMIA", station_name: null, threshold: "30", threshold_f: "86", sources_needed: 1 });
    expect(contextSentence(c, UTC)).toBe("Will it reach 30 °C (86 °F) at weather station KMIA by 00:00 UTC, Sun 6 Dec? Read from the National Weather Service station.");
    // A gateway's context wins over the rule's.
    expect(contextLine({ ...m, context: KMIA }, UTC)).toContain("Miami International Airport");
  });

  it("says what a price market's question leaves out: the opening price a move is measured from, or where the price comes from", () => {
    const move = priceMarket({ type: "move", bps: 200 }, { open_price: "7082000000", open_price_display: "70.82", open_publish_time: at("2026-12-02T15:08:43Z") });
    expect(contextLine(move, UTC)).toBe("2% above the $70.82 price when trading opened (15:08 UTC, Wed 2 Dec).");
    expect(contextLine({ ...move, open_publish_time: 0, open_price_display: null }, UTC)).toBe("2% above Pyth's Solana price at the moment trading opens, which sets the level.");
    expect(contextLine(priceMarket({ type: "move", bps: -350 }), UTC)).toBe("3.5% below Pyth's Solana price at the moment trading opens, which sets the level.");
    expect(contextLine(priceMarket({ type: "level", cmp: "gte", level: "6000000000000" }), UTC)).toBe("Decided by Pyth's Solana price at 22:00 UTC, Fri 4 Dec.");
    expect(contextLine(priceMarket({ type: "range", low: "7000000000", high: "7550000000" }), UTC)).toBe("Decided by Pyth's Solana price at 22:00 UTC, Fri 4 Dec.");
  });

  it("gives the opening price to the cent, never the feed's eight decimals (devnet's GG12fDDh…)", () => {
    // The gateway's view of BTC/USD at least 3% down from its opening price, as served on 2026-12-06.
    const gg12: Parameters<typeof contextLine>[0] = {
      rule_kind: "pyth_price",
      rule: pythRuleView({ feed_id: FEEDS.find((f) => f.symbol === "BTC/USD")!.feedIdHex, expo: -8, mint: "cbbtcf3aa214zXHbiAZQwf4122FBYbraNdFqgw4iMij", test: { type: "move", bps: -300 }, max_conf_bps: 100, max_delay_secs: 120, witnesses: [], threshold: 3 }) as unknown as MarketView["rule"],
      close_ts: 1_796_590_800,
      open_price: "5937936538639",
      open_price_display: "59379.36538639",
      open_publish_time: 1_796_224_123,
      context: { kind: "price", feed: "BTC/USD", symbol: "BTC", name: "Bitcoin", quote: "USD", test: { type: "move", bps: -300 }, open_price: "59379.36538639", close_ts: 1_796_590_800 },
    };
    expect(contextLine(gg12, UTC)).toBe("3% below the $59,379.37 price when trading opened (15:08 UTC, Wed 2 Dec).");
  });

  it("says where a game is read when it has more than one source", () => {
    const mlb = webMarket(mlbTemplate({ gamePk: "778412", side: "home" }), NHL.start_ts!);
    const two = webMarket({ ...mlbTemplate({ gamePk: "778412", side: "home" }), sources: [...mlbTemplate({ gamePk: "778412", side: "home" }).sources, espnMlbSideSource({ event: "401816943", side: "home" })], sourcesNeeded: 2 }, NHL.start_ts!);
    const game: SportsContext = { ...NHL, source: "mlb", sport: "baseball", league: "MLB", venue: null, home: { ...NHL.home, name: "New York Yankees", short_name: "Yankees", record: null }, away: { ...NHL.away, name: "Boston Red Sox", record: null } };
    expect(contextLine({ ...mlb, context: game }, UTC)).toBe("New York Yankees host the Boston Red Sox. MLB regular season, 18:00 UTC, Sat 5 Dec. YES if the Yankees win.");
    expect(contextLine({ ...two, context: game }, UTC)).toBe(
      "New York Yankees host the Boston Red Sox. MLB regular season, 18:00 UTC, Sat 5 Dec. YES if the Yankees win. Read from MLB Stats API and ESPN; both must agree.",
    );
  });

  it("says only where other web markets read, and nothing for a game without its source's answer", () => {
    const t = treasuryTemplate({ date: "2026-12-01", cmp: "gte", dollars: "38000000000000" });
    expect(contextLine(webMarket(t, at("2026-12-02T20:00:00Z")), UTC)).toBe("Decided by the final record on US Treasury Fiscal Data.");
    const espn = webMarket(espnTemplate({ sport: "hockey", league: "nhl", event: "401892859", team: "BOS" }), NHL.start_ts!);
    expect(ruleContext(espn)).toBeNull();
    expect(contextLine(espn, UTC)).toBeNull();
    expect(contextLine({ ...espn, context: NHL }, UTC)).toContain("host the Detroit Red Wings");
    expect(contextLine({ rule_kind: "token_supply", rule: {}, close_ts: 0 })).toBeNull();
  });

  it("dates in UTC with the zone written (or in a zone given), with the year only when it isn't this one", () => {
    expect(localWhen(at("2026-12-05T18:00:00Z"), UTC)).toBe("18:00 UTC, Sat 5 Dec");
    expect(localWhen(at("2027-01-02T01:30:00Z"), UTC)).toBe("01:30 UTC, Sat 2 Jan 2027");
    expect(localWhen(at("2026-12-05T18:00:00Z"), NY)).toBe("1:00 PM EST, Sat 5 Dec");
    expect(localWhen(at("2027-01-02T01:30:00Z"), NY)).toBe("8:30 PM EST, Fri 1 Jan 2027");
    expect(localWhen(at("2026-12-05T00:05:00Z"), UTC)).toBe("00:05 UTC, Sat 5 Dec");
  });
});
