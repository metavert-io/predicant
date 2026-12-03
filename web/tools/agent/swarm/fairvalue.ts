/**
 * Shared fair values: one estimate of each market's YES probability, cached,
 * that every agent starts from (agents then add their own bias and noise).
 * Outside APIs are called once per cache period, never once per agent.
 *
 *   price markets    lognormal from the live Pyth price (the CLI market maker's formula)
 *   api.weather.gov  NWS hourly forecast for the station, normal around it
 *                    (σ = 1.5 °C + 0.5 °C per day of lead time)
 *   site.api.espn.com  ESPN odds (moneyline, vig removed), live win probability
 *                    during the game, the matchup predictor, then team records
 *   anything else    no estimate (only momentum and casual agents trade it, small)
 */
import type { MarketView } from "../../../src/lib/types";
import { clamp, phi } from "./rng";

export type Category = "price" | "weather" | "sports" | "unknown";

export interface FairValue {
  /** Estimated chance YES wins, 0..1. */
  p: number;
  category: Category;
  /** Where the number came from, in a few words (for logs). */
  basis: string;
  /** Sports: the team YES is about and its opponent (abbreviations). */
  teams?: { yes: string; other: string | null };
}

/**
 * The descriptive User-Agent sent to outside APIs (NWS requires one). No
 * personal details, and no URL: ESPN's API answers 403 to a User-Agent with one.
 */
export const USER_AGENT = "predicant-devnet-swarm/0.1 (Predicant devnet test agents)";

// ------------------------------------------------------------------ rules

interface SourceView {
  url: string;
  check?: {
    type?: string;
    select?: { type?: string; pointer?: string; array?: string; key?: string; key_value?: string; field?: string };
    test?: { type?: string; cmp?: string; value?: number | string; decimals?: number };
  };
}

function sourcesOf(m: MarketView): SourceView[] {
  const r = m.rule as { sources?: SourceView[]; url?: string; check?: SourceView["check"] };
  if (Array.isArray(r.sources) && r.sources.length) return r.sources;
  return r.url ? [{ url: r.url, check: r.check }] : [];
}

const host = (url: string) => {
  try {
    return new URL(url).host;
  } catch {
    return "";
  }
};

export interface WeatherRule {
  /** NWS station id (KMIA), when a source reads one. */
  station: string | null;
  /** Coordinates from an Open-Meteo source, used when there is no station. */
  lat: number | null;
  lon: number | null;
  cmp: "gte" | "gt" | "lte" | "lt";
  /** Threshold in °C. */
  threshold: number;
  mode: "final_result" | "before_deadline";
  observeAfter: number;
  closeTs: number;
}

export function weatherRule(m: MarketView): WeatherRule | null {
  if (m.rule_kind !== "web_proof") return null;
  let station: string | null = null;
  let lat: number | null = null;
  let lon: number | null = null;
  let test: NonNullable<SourceView["check"]>["test"] | undefined;
  for (const s of sourcesOf(m)) {
    const h = host(s.url);
    if (h === "api.weather.gov") {
      const st = /\/stations\/([A-Z0-9]{3,5})\/observations/i.exec(s.url);
      if (st && s.check?.select?.pointer === "/properties/temperature/value") {
        station = st[1].toUpperCase();
        test ??= s.check.test;
      }
    } else if (h === "api.open-meteo.com" && s.check?.select?.pointer?.includes("temperature")) {
      const u = new URL(s.url);
      lat = Number(u.searchParams.get("latitude"));
      lon = Number(u.searchParams.get("longitude"));
      test ??= s.check.test;
    }
  }
  if (!test || test.type !== "number" || (!station && (lat === null || lon === null))) return null;
  const cmp = test.cmp;
  if (cmp !== "gte" && cmp !== "gt" && cmp !== "lte" && cmp !== "lt") return null;
  const threshold = Number(test.value) / 10 ** (test.decimals ?? 0);
  if (!Number.isFinite(threshold)) return null;
  const r = m.rule as { mode?: string; observe_after?: number };
  return {
    station,
    lat,
    lon,
    cmp,
    threshold,
    mode: r.mode === "before_deadline" ? "before_deadline" : "final_result",
    observeAfter: Number(r.observe_after ?? 0),
    closeTs: m.close_ts,
  };
}

export interface SportsRule {
  /** The ESPN summary URL the witnesses read. */
  url: string;
  team: string;
  /** YES when the team wins (winner = true), or when it does not (winner = false). */
  yesIfWins: boolean;
}

export function sportsRule(m: MarketView): SportsRule | null {
  if (m.rule_kind !== "web_proof") return null;
  for (const s of sourcesOf(m)) {
    if (host(s.url) !== "site.api.espn.com" || !s.url.includes("/summary")) continue;
    const sel = s.check?.select;
    if (sel?.type !== "find" || sel.field !== "/winner" || sel.key !== "/team/abbreviation" || !sel.key_value) continue;
    let team: string;
    try {
      team = String(JSON.parse(sel.key_value));
    } catch {
      team = sel.key_value.replace(/"/g, "");
    }
    const v = String(s.check?.test?.value ?? "true");
    return { url: s.url, team, yesIfWins: v !== "false" };
  }
  return null;
}

export function categorize(m: MarketView): Category {
  if (m.rule_kind === "pyth_price") return "price";
  if (weatherRule(m)) return "weather";
  if (sportsRule(m)) return "sports";
  return "unknown";
}

// ------------------------------------------------------------------ price markets

/** Annualised volatility by feed for the shared estimate (crypto degens scale it up). */
export const FEED_VOL: Record<string, number> = { "BTC/USD": 0.5, "ETH/USD": 0.6, "SOL/USD": 0.65 };
export const DEFAULT_VOL = 0.6;

export interface PriceInputs {
  test: { type: string; cmp?: string; level?: string; bps?: number; low?: string; high?: string };
  /** Opening price in the feed's exponent (move tests). */
  openPrice: number;
  closeTs: number;
}

/**
 * Lognormal chance the closing price passes the test, from the spot price
 * `spot` (same exponent as the rule's levels). Ported from the CLI's `mm_pass`.
 */
export function priceFair(r: PriceInputs, spot: number, nowSecs: number, vol: number): number | null {
  if (!(spot > 0)) return null;
  const tau = Math.max(1, r.closeTs - nowSecs) / (365 * 86_400);
  const pAbove = (k: number) => (k <= 0 ? 1 : phi((Math.log(spot / k) - 0.5 * vol * vol * tau) / (vol * Math.sqrt(tau))));
  const t = r.test;
  let p: number;
  if (t.type === "level") {
    const level = Number(t.level);
    if (!(level > 0)) return null;
    if (t.cmp === "gte" || t.cmp === "gt") p = pAbove(level);
    else if (t.cmp === "lte" || t.cmp === "lt") p = 1 - pAbove(level);
    else return null;
  } else if (t.type === "move") {
    const bps = Number(t.bps);
    if (!(r.openPrice > 0) || !Number.isFinite(bps)) return null;
    const k = r.openPrice * (1 + bps / 10_000);
    p = bps > 0 ? pAbove(k) : 1 - pAbove(k);
  } else if (t.type === "range") {
    p = Math.max(0, pAbove(Number(t.low)) - pAbove(Number(t.high)));
  } else return null;
  return clamp(p, 0.005, 0.995);
}

export interface LiveFeed {
  symbol: string;
  feed_id: string;
  price_raw: number;
  expo: number;
  publish_time?: number;
}

export function priceInputsOf(m: MarketView): PriceInputs | null {
  if (m.rule_kind !== "pyth_price") return null;
  const test = m.rule.test as PriceInputs["test"] | undefined;
  if (!test?.type) return null;
  return { test, openPrice: Number(m.open_price ?? 0), closeTs: m.close_ts };
}

export function feedFor(m: MarketView, feeds: LiveFeed[]): LiveFeed | null {
  const id = String(m.rule.feed_id ?? "").toLowerCase().replace(/^0x/, "");
  const f = feeds.find((x) => x.feed_id.toLowerCase().replace(/^0x/, "") === id) ?? feeds.find((x) => x.symbol === m.rule.feed_symbol);
  if (!f || (m.rule.expo !== undefined && Number(m.rule.expo) !== f.expo)) return null;
  return f;
}

// ------------------------------------------------------------------ weather

export interface HourlyPeriod {
  startTime: string;
  temperature: number;
  temperatureUnit?: string;
}

/** Forecast error grows with lead time: 1.5 °C plus 0.5 °C per day ahead. */
export const weatherSigma = (leadSecs: number) => 1.5 + 0.5 * Math.max(0, leadSecs) / 86_400;

function celsius(p: HourlyPeriod): number {
  return p.temperatureUnit === "F" ? ((p.temperature - 32) * 5) / 9 : p.temperature;
}

/**
 * Chance the rule holds, from NWS hourly periods. `before_deadline`: some
 * reading in [observe_after, close] passes (the best hour, plus a quarter of
 * the extra chance that any of the hours does, since forecast errors are
 * correlated); `final_result`: the reading at close passes. When the latest
 * observation already passes a before-deadline test, it is nearly certain.
 */
export function weatherFair(rule: WeatherRule, periods: HourlyPeriod[], nowSecs: number, latestObs: number | null = null): number | null {
  const above = rule.cmp === "gte" || rule.cmp === "gt";
  const passes = (x: number) => (rule.cmp === "gte" ? x >= rule.threshold : rule.cmp === "gt" ? x > rule.threshold : rule.cmp === "lte" ? x <= rule.threshold : x < rule.threshold);
  const pOf = (forecast: number, at: number) => {
    const z = (forecast - rule.threshold) / weatherSigma(at - nowSecs);
    return above ? phi(z) : phi(-z);
  };
  const hours = periods
    .map((p) => ({ at: Date.parse(p.startTime) / 1000, t: celsius(p) }))
    .filter((h) => Number.isFinite(h.at) && Number.isFinite(h.t))
    .sort((a, b) => a.at - b.at);
  if (!hours.length) return null;
  if (rule.mode === "final_result") {
    // The hour that contains close (or the last one forecast).
    const h = [...hours].reverse().find((x) => x.at <= rule.closeTs) ?? hours[0];
    if (rule.closeTs - h.at > 3 * 3600) return null; // beyond the forecast
    return clamp(pOf(h.t, rule.closeTs), 0.01, 0.99);
  }
  const start = Math.max(nowSecs, rule.observeAfter);
  if (latestObs !== null && nowSecs >= rule.observeAfter && nowSecs < rule.closeTs && passes(latestObs)) return 0.97;
  const window = hours.filter((h) => h.at + 3600 > start && h.at < rule.closeTs);
  if (!window.length) return null;
  const ps = window.map((h) => pOf(h.t, Math.max(h.at, nowSecs)));
  const best = Math.max(...ps);
  const any = 1 - ps.reduce((q, p) => q * (1 - p), 1);
  return clamp(best + 0.25 * (any - best), 0.01, 0.99);
}

// ------------------------------------------------------------------ sports

interface Competitor {
  homeAway?: string;
  winner?: boolean | null;
  team?: { id?: string; abbreviation?: string };
  record?: { type?: string; summary?: string }[];
}

interface EspnSummary {
  header?: { competitions?: { status?: { type?: { state?: string; completed?: boolean } }; competitors?: Competitor[] }[] };
  pickcenter?: { homeTeamOdds?: { moneyLine?: number }; awayTeamOdds?: { moneyLine?: number } }[];
  predictor?: { homeTeam?: { gameProjection?: string | number }; awayTeam?: { gameProjection?: string | number } };
  winprobability?: { homeWinPercentage?: number }[];
}

/** Implied probability of an American moneyline (before removing the vig). */
export function moneylineProb(ml: number): number {
  return ml < 0 ? -ml / (-ml + 100) : 100 / (ml + 100);
}

function winPct(c: Competitor): number | null {
  const s = c.record?.find((r) => r.type === "total")?.summary ?? c.record?.[0]?.summary;
  const m = s ? /^(\d+)-(\d+)(?:-(\d+))?/.exec(s) : null;
  if (!m) return null;
  const [w, l, t] = [Number(m[1]), Number(m[2]), Number(m[3] ?? 0)];
  const g = w + l + t;
  // Shrunk toward .500 so a 3-0 start isn't a sure thing.
  return (w + t / 2 + 5) / (g + 10);
}

/** Home advantage added to a records-only estimate. */
const HOME_EDGE = 0.03;

/** The chance `team` wins, from an ESPN game summary. */
export function sportsFair(summary: unknown, team: string): { p: number; basis: string; other: string | null; live: boolean } | null {
  const s = summary as EspnSummary;
  const comp = s.header?.competitions?.[0];
  const cs = comp?.competitors ?? [];
  const me = cs.find((c) => c.team?.abbreviation === team);
  if (!me) return null;
  const other = cs.find((c) => c !== me) ?? null;
  const otherAbbr = other?.team?.abbreviation ?? null;
  const home = me.homeAway === "home";
  const state = comp?.status?.type?.state;
  if (state === "post" || comp?.status?.type?.completed) {
    if (me.winner === true) return { p: 0.99, basis: "final: won", other: otherAbbr, live: false };
    if (me.winner === false || other?.winner === true) return { p: 0.01, basis: "final: lost", other: otherAbbr, live: false };
  }
  if (state === "in") {
    const wp = s.winprobability?.at(-1)?.homeWinPercentage;
    if (typeof wp === "number" && wp >= 0 && wp <= 1) return { p: clamp(home ? wp : 1 - wp, 0.01, 0.99), basis: "live win probability", other: otherAbbr, live: true };
  }
  const odds = s.pickcenter?.find((x) => typeof x.homeTeamOdds?.moneyLine === "number" && typeof x.awayTeamOdds?.moneyLine === "number");
  if (odds) {
    const h = moneylineProb(odds.homeTeamOdds!.moneyLine!);
    const a = moneylineProb(odds.awayTeamOdds!.moneyLine!);
    const pHome = h / (h + a); // vig removed
    return { p: clamp(home ? pHome : 1 - pHome, 0.01, 0.99), basis: "moneyline", other: otherAbbr, live: state === "in" };
  }
  const ph = Number(s.predictor?.homeTeam?.gameProjection);
  const pa = Number(s.predictor?.awayTeam?.gameProjection);
  if (ph > 0 && pa > 0) {
    const pHome = ph / (ph + pa);
    return { p: clamp(home ? pHome : 1 - pHome, 0.01, 0.99), basis: "matchup predictor", other: otherAbbr, live: state === "in" };
  }
  const a = winPct(me);
  const b = other ? winPct(other) : null;
  if (a !== null && b !== null) {
    const log5 = (a - a * b) / (a + b - 2 * a * b || 1);
    return { p: clamp(log5 + (home ? HOME_EDGE : -HOME_EDGE), 0.05, 0.95), basis: "team records", other: otherAbbr, live: state === "in" };
  }
  return null;
}

// ------------------------------------------------------------------ the shared cache

export type FetchJson = (url: string) => Promise<unknown>;

/** fetch() with the swarm's User-Agent and a timeout; throws on HTTP errors. */
export const httpJson: FetchJson = async (url) => {
  const r = await fetch(url, { headers: { "user-agent": USER_AGENT, accept: "application/geo+json, application/json" }, signal: AbortSignal.timeout(15_000) });
  if (!r.ok) throw new Error(`${host(url)}: HTTP ${r.status}`);
  return r.json();
};

interface Entry {
  at: number;
  ttl: number;
  value?: unknown;
  error?: string;
  pending?: Promise<unknown>;
}

/** URL → JSON with a time to live, one request in flight per URL, and failures remembered briefly. */
export class JsonCache {
  private entries = new Map<string, Entry>();
  requests = 0;
  constructor(
    private fetchJson: FetchJson,
    private now: () => number = () => Date.now(),
    private errorTtlMs = 120_000,
  ) {}

  async get(url: string, ttlMs: number | ((v: unknown) => number)): Promise<unknown> {
    const e = this.entries.get(url);
    const t = this.now();
    if (e?.pending) return e.pending;
    if (e && t - e.at < e.ttl) {
      if (e.error) throw new Error(e.error);
      return e.value;
    }
    this.requests++;
    const pending = this.fetchJson(url).then(
      (value) => {
        this.entries.set(url, { at: this.now(), ttl: typeof ttlMs === "number" ? ttlMs : ttlMs(value), value });
        return value;
      },
      (err) => {
        this.entries.set(url, { at: this.now(), ttl: this.errorTtlMs, error: err instanceof Error ? err.message : String(err) });
        throw err;
      },
    );
    this.entries.set(url, { at: t, ttl: 0, pending });
    return pending;
  }
}

const MIN = 60_000;

export class FairValues {
  readonly cache: JsonCache;
  constructor(
    fetchJson: FetchJson = httpJson,
    private nowMs: () => number = () => Date.now(),
  ) {
    this.cache = new JsonCache(fetchJson, nowMs);
  }

  /** The shared estimate for a market, or null when there is none. Never throws. */
  async of(m: MarketView, feeds: LiveFeed[]): Promise<FairValue | null> {
    try {
      return await this.estimate(m, feeds);
    } catch {
      return null;
    }
  }

  private async estimate(m: MarketView, feeds: LiveFeed[]): Promise<FairValue | null> {
    const now = this.nowMs() / 1000;
    const pi = priceInputsOf(m);
    if (pi) {
      const f = feedFor(m, feeds);
      if (!f) return null;
      const p = priceFair(pi, f.price_raw, now, FEED_VOL[f.symbol] ?? DEFAULT_VOL);
      return p === null ? null : { p, category: "price", basis: `lognormal from ${f.symbol}` };
    }
    const w = weatherRule(m);
    if (w) {
      const p = await this.weather(w, now);
      return p === null ? null : { p, category: "weather", basis: `NWS forecast${w.station ? ` for ${w.station}` : ""}` };
    }
    const sr = sportsRule(m);
    if (sr) {
      const summary = await this.cache.get(sr.url, (v) => (sportsFair(v, sr.team)?.live ? 1 * MIN : 5 * MIN));
      const r = sportsFair(summary, sr.team);
      if (!r) return null;
      return { p: sr.yesIfWins ? r.p : 1 - r.p, category: "sports", basis: r.basis, teams: { yes: sr.yesIfWins ? sr.team : (r.other ?? sr.team), other: sr.yesIfWins ? r.other : sr.team } };
    }
    return null;
  }

  private async weather(w: WeatherRule, now: number): Promise<number | null> {
    let lat = w.lat;
    let lon = w.lon;
    let latest: number | null = null;
    if (w.station) {
      const st = (await this.cache.get(`https://api.weather.gov/stations/${w.station}`, 24 * 60 * MIN)) as { geometry?: { coordinates?: number[] } };
      const c = st.geometry?.coordinates;
      if (c && c.length >= 2) [lon, lat] = [c[0], c[1]];
      try {
        const obs = (await this.cache.get(`https://api.weather.gov/stations/${w.station}/observations/latest`, 5 * MIN)) as { properties?: { temperature?: { value?: number | null } } };
        const v = obs.properties?.temperature?.value;
        latest = typeof v === "number" ? v : null;
      } catch {
        latest = null;
      }
    }
    if (lat === null || lon === null) return null;
    const points = (await this.cache.get(`https://api.weather.gov/points/${lat.toFixed(4)},${lon.toFixed(4)}`, 24 * 60 * MIN)) as { properties?: { forecastHourly?: string } };
    const hourly = points.properties?.forecastHourly;
    if (!hourly) return null;
    const fc = (await this.cache.get(`${hourly}?units=si`, 15 * MIN)) as { properties?: { periods?: HourlyPeriod[] } };
    return weatherFair(w, fc.properties?.periods ?? [], now, latest);
  }
}
