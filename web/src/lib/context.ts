/**
 * What a market is about, as one plain sentence under its question: the teams and
 * where and when they play, the weather station and threshold, the token and its
 * test. Every word comes from the market's `context` (crates/predicant-gateway/src/
 * context.rs: the rule plus facts from the sources it reads) or, without a
 * gateway, from the rule alone. Nothing here is AI-written, and none of it is the
 * rule: the question and the full rule text stay as they are.
 */
import { feedName, webRule } from "./render";
import { movePercent, priceForPeople, priceTestView, testOf } from "./price";
import { fmtWhen, type WhenOptions } from "./format";
import { fahrenheit, fahrenheitWhole, hostOf, recognize, ruleSources, sourcesNeeded, trimDecimal as decimalText } from "./webproof";
import { airportName, CURATED_AIRPORTS, ICAO } from "./airports";
import { currencyOf, fxAmount } from "./fx";
import type { CmpName, ContextSource, FxContext, MarketContext, MarketView, PriceContext, SportsContext, WeatherContext, WebContext } from "./types";

/** Same as context.rs host_name. */
const HOST_NAMES: Record<string, string> = {
  "api.weather.gov": "National Weather Service",
  "api.open-meteo.com": "Open-Meteo",
  "site.api.espn.com": "ESPN",
  "statsapi.mlb.com": "MLB Stats API",
  "api.fiscaldata.treasury.gov": "US Treasury Fiscal Data",
  "aviationweather.gov": "Aviation Weather Center",
  "data-api.ecb.europa.eu": "European Central Bank",
};

/** Same as context.rs token_name. */
const TOKEN_NAMES: Record<string, string> = { SOL: "Solana", BTC: "Bitcoin", ETH: "Ethereum" };

type Kind = "game" | "station" | "airport" | null;

/** Which outside record a source points at (context.rs need_of), and the station's code. */
function sourceKind(url: string): { kind: Kind; station?: string } {
  let u: URL;
  try {
    u = new URL(url);
  } catch {
    return { kind: null };
  }
  if (u.protocol !== "https:") return { kind: null };
  if (u.host === "site.api.espn.com" && /^\/apis\/site\/v2\/sports\/[a-z0-9._-]{1,32}\/[a-z0-9._-]{1,32}\/summary$/.test(u.pathname) && /^\d{1,20}$/.test(u.searchParams.get("event") ?? "")) {
    return { kind: "game" };
  }
  if (u.host === "statsapi.mlb.com" && u.pathname === "/api/v1/schedule" && /^\d{1,20}$/.test(u.searchParams.get("gamePk") ?? "")) return { kind: "game" };
  const st = u.host === "api.weather.gov" ? /^\/stations\/([A-Za-z0-9]{3,6})\/observations\/latest$/.exec(u.pathname) : null;
  if (st) return { kind: "station", station: st[1].toUpperCase() };
  const ids = u.searchParams.get("ids") ?? "";
  if (u.host === "aviationweather.gov" && u.pathname === "/api/data/metar" && u.searchParams.get("format") === "json" && ICAO.test(ids)) return { kind: "airport", station: ids };
  return { kind: null };
}

function contextSources(urls: string[]): ContextSource[] {
  return urls.map((url) => {
    const host = hostOf(url);
    return { host, name: HOST_NAMES[host] ?? null };
  });
}

/**
 * The context the gateway would send, from the rule alone: price markets fully, a
 * temperature market with its station as a code, other web markets by host. Games
 * need their source's answer, so they get none.
 */
export function ruleContext(m: Pick<MarketView, "rule_kind" | "rule" | "close_ts"> & Partial<Pick<MarketView, "open_price_display" | "open_publish_time">>): MarketContext | null {
  if (m.rule_kind === "pyth_price") {
    const feed = feedName(m.rule);
    const known = /^[A-Z0-9]+\/[A-Z0-9]+$/.test(feed);
    const [symbol, quote] = known ? feed.split("/") : [null, null];
    const ctx: PriceContext = {
      kind: "price",
      feed: known ? feed : null,
      symbol,
      name: symbol ? (TOKEN_NAMES[symbol] ?? null) : null,
      quote,
      test: priceTestView(testOf(m.rule), Number(m.rule.expo ?? 0)),
      open_price: m.open_publish_time && m.open_price_display ? m.open_price_display : null,
      close_ts: m.close_ts,
    };
    return ctx;
  }
  if (m.rule_kind !== "web_proof") return null;
  const r = webRule(m.rule);
  const sources = ruleSources(r);
  if (!sources.length) return null;
  const kinds = sources.map((s) => sourceKind(s.url));
  if (kinds.some((k) => k.kind === "game")) return null;
  const needed = r.sources_needed ?? sources.length;
  if (r.mode === "before_deadline") {
    for (let i = 0; i < sources.length; i++) {
      const c = sources[i].check;
      const station = kinds[i].station;
      if (station && c.type === "json" && c.select.type === "pointer" && c.select.pointer === "/properties/temperature/value" && c.test.type === "number") {
        const v = BigInt(c.test.value);
        const ctx: WeatherContext = {
          kind: "weather",
          station,
          station_name: null,
          place: null,
          city: null,
          measure: "temperature",
          unit: "celsius",
          cmp: c.test.cmp,
          threshold: decimalText(v, c.test.decimals),
          threshold_f: fahrenheit(v, c.test.decimals),
          mode: r.mode,
          deadline_ts: m.close_ts,
          sources: contextSources(sources.map((s) => s.url)),
          sources_needed: needed,
        };
        return ctx;
      }
    }
  }
  if (r.mode === "before_deadline") {
    for (let i = 0; i < sources.length; i++) {
      const c = sources[i].check;
      const icao = kinds[i].kind === "airport" ? kinds[i].station : undefined;
      if (icao && c.type === "json" && c.select.type === "pointer" && c.select.pointer === "/0/temp" && c.test.type === "number" && Number(c.test.decimals) === 0) {
        const v = BigInt(c.test.value);
        const a = CURATED_AIRPORTS.find((x) => x.icao === icao);
        const ctx: WeatherContext = {
          kind: "weather",
          network: "metar",
          station: icao,
          station_name: airportName(icao),
          place: a?.name ?? null,
          city: a?.city ?? null,
          country: a?.country ?? null,
          measure: "temperature",
          unit: "celsius",
          cmp: c.test.cmp,
          threshold: v.toString(),
          threshold_f: fahrenheitWhole(v),
          mode: r.mode,
          deadline_ts: m.close_ts,
          sources: contextSources(sources.map((s) => s.url)),
          sources_needed: needed,
        };
        return ctx;
      }
    }
  }
  // context.rs fx_context: a source built exactly as the ECB template.
  for (const s of sources) {
    const known = recognize({ url: s.url, check: s.check, mode: r.mode });
    const c = s.check;
    if (known?.id === "ecb" && c.type === "json" && c.test.type === "number") {
      const u = new URL(s.url);
      const currency = /EXR\/D\.([A-Z]{3})\./.exec(u.pathname)?.[1] ?? "";
      const v = BigInt(c.test.value);
      const ctx: FxContext = {
        kind: "fx",
        source: "ecb",
        base: "EUR",
        currency,
        currency_name: currencyOf(currency)?.[3] ?? null,
        date: u.searchParams.get("startPeriod") ?? "",
        cmp: c.test.cmp,
        rate: decimalText(v, 4),
        rate_display: fxAmount(currency, v),
        mode: r.mode,
        deadline_ts: m.close_ts,
        sources: contextSources(sources.map((x) => x.url)),
        sources_needed: needed,
      };
      return ctx;
    }
  }
  const ctx: WebContext = { kind: "web", mode: r.mode ?? "final_result", deadline_ts: m.close_ts, sources: contextSources(sources.map((s) => s.url)), sources_needed: needed };
  return ctx;
}

/** The gateway's context, else what the rule alone says. */
export function marketContext(m: Pick<MarketView, "rule_kind" | "rule" | "close_ts"> & Partial<Pick<MarketView, "context" | "open_price" | "open_price_display" | "open_publish_time">>): MarketContext | null {
  return m.context ?? ruleContext(m);
}

// ---------------------------------------------------------------- the sentence

export type SentenceOptions = WhenOptions;

/** "21:00 UTC, Sat 5 Dec": every time in these lines goes through format.ts fmtWhen (UTC unless a zone is given). */
export function localWhen(ts: number, o: SentenceOptions = {}): string {
  return fmtWhen(ts, o);
}

/** "A and B", "A, B and C". */
function list(xs: string[]): string {
  return xs.length <= 1 ? (xs[0] ?? "") : `${xs.slice(0, -1).join(", ")} and ${xs[xs.length - 1]}`;
}

/** How many of the listed sources must agree, as a clause after a semicolon ("" for one source). */
function agreement(count: number, needed: number): string {
  if (count <= 1) return "";
  if (needed >= count) return count === 2 ? "; both must agree" : "; all must agree";
  if (needed === 1) return count === 2 ? "; either one is enough" : "; any one is enough";
  return `; ${needed} of them must agree`;
}

function sportsSentence(c: SportsContext, o: SentenceOptions): string {
  // "the Detroit Red Wings", but "Arsenal" and "India": soccer clubs and cricket sides go without the article.
  const world = c.sport === "soccer" || c.sport === "cricket";
  const the = world ? "" : "the ";
  const team = (t: SportsContext["home"]) => `${t.name}${t.record ? ` (${t.record})` : ""}`;
  const v = c.venue;
  const where = v ? ` at ${v.name}${v.city && !v.name.includes(v.city) ? `, ${v.city}` : ""}` : "";
  const out = [c.neutral_site ? `${team(c.home)} and ${the}${team(c.away)} meet${where}.` : `${team(c.home)} host ${the}${team(c.away)}${where}.`];
  // Cricket: the competition's own name and the match's class ("Sri Lanka tour of India 2026/27, ODI").
  const what = c.sport === "cricket" ? [c.league_name ?? c.league, c.match_class].filter(Boolean).join(", ") : [c.league, c.season_type].filter(Boolean).join(" ");
  const when = c.start_ts ? localWhen(c.start_ts, o) : "";
  if (what || when) out.push(`${[what, when].filter(Boolean).join(", ")}.`);
  const yes = c.yes === "home" ? c.home : c.yes === "away" ? c.away : null;
  if (yes) out.push(`YES if ${the}${yes.short_name ?? yes.name} win.`);
  if (c.sport === "soccer") out.push("A draw counts as NO.");
  if (c.sport === "cricket") out.push("A tie, draw or no result counts as NO.");
  return out.join(" ");
}

const WEATHER_VERB: Record<CmpName, string> = { gte: "reach", gt: "go above", lte: "drop to", lt: "drop below", eq: "read exactly", ne: "read anything but" };

function sourceName(s: ContextSource): string {
  if (s.host === "api.weather.gov") return "the National Weather Service station";
  if (s.host === "aviationweather.gov") return "the airport's METAR reports (Aviation Weather Center, US National Weather Service)";
  return s.name ?? s.host;
}

function weatherSentence(c: WeatherContext, o: SentenceOptions): string {
  const place =
    c.network === "metar"
      ? `${c.station_name ?? `airport ${c.station}`}${c.country ? `, ${c.country}` : ""}`
      : c.place
        ? `${c.place}${c.city && !c.place.includes(c.city) ? `, ${c.city}` : ""}`
        : `weather station ${c.station}`;
  const reading = `Will it ${WEATHER_VERB[c.cmp]} ${c.threshold} °C (${c.threshold_f} °F) at ${place} by ${localWhen(c.deadline_ts, o)}?`;
  const read = `Read from ${list(c.sources.map(sourceName))}${agreement(c.sources.length, c.sources_needed)}.`;
  return `${reading} ${read}`;
}

/**
 * What a price market's question leaves out. A move once trading has opened: what
 * the level in the question is ("3% below the $59,379.37 price when trading opened
 * (15:08 UTC, Wed 2 Dec)."); before that, what it will be measured from. Levels and
 * ranges: where the closing price comes from. `openedTs` is open_publish_time.
 */
function priceSentence(c: PriceContext, o: SentenceOptions, openedTs?: number | null): string {
  const name = c.name ?? c.symbol ?? c.feed ?? "the token";
  const t = c.test;
  if (t.type === "move") {
    const pct = movePercent(t.bps);
    const dir = t.bps > 0 ? "above" : "below";
    if (!c.open_price) return `${pct}% ${dir} Pyth's ${name} price at the moment trading opens, which sets the level.`;
    const when = openedTs && openedTs > 0 ? ` (${localWhen(openedTs, o)})` : "";
    return `${pct}% ${dir} the ${priceForPeople(c.open_price, c.quote)} price when trading opened${when}.`;
  }
  return `Decided by Pyth's ${name} price at ${localWhen(c.close_ts, o)}.`;
}

const FX_WORDS: Record<CmpName, string> = { gte: "at least", gt: "more than", lte: "at most", lt: "less than", eq: "exactly", ne: "anything but" };

function fxSentence(c: FxContext, o: SentenceOptions): string {
  const plural = currencyOf(c.currency)?.[2] ?? c.currency;
  const others = c.sources.length > 1 ? ` Also read from ${list(c.sources.slice(1).map((s) => s.name ?? s.host))}${agreement(c.sources.length, c.sources_needed)}.` : "";
  return `The European Central Bank's reference rate for ${c.date}: how many ${plural} one euro buys. YES if it is ${FX_WORDS[c.cmp]} ${c.rate_display}. Trading closes ${localWhen(c.deadline_ts, o)}, around when the ECB publishes it.${others}`;
}

function webSentence(c: WebContext, o: SentenceOptions): string {
  const where = list(c.sources.map((s) => s.name ?? s.host));
  const agree = agreement(c.sources.length, c.sources_needed);
  return c.mode === "before_deadline" ? `Read from ${where} any time before ${localWhen(c.deadline_ts, o)}${agree}.` : `Decided by the final record on ${where}${agree}.`;
}

/** The context as one plain sentence (or a few short ones), or null when there's nothing to say. */
export function contextSentence(c: MarketContext | null | undefined, o: SentenceOptions = {}, openedTs?: number | null): string | null {
  if (!c) return null;
  switch (c.kind) {
    case "sports":
      return sportsSentence(c, o);
    case "weather":
      return weatherSentence(c, o);
    case "price":
      return priceSentence(c, o, openedTs);
    case "web":
      return webSentence(c, o);
    case "fx":
      return fxSentence(c, o);
    default:
      return null;
  }
}

/**
 * A market's line under its question. A game read from more than one source also
 * says where the result is read ("Read from ESPN and MLB Stats API; both must agree."):
 * the question names the first source only.
 */
export function contextLine(m: Parameters<typeof marketContext>[0], o?: SentenceOptions): string | null {
  const c = marketContext(m);
  const line = contextSentence(c, o, m.open_publish_time);
  if (!line || c?.kind !== "sports" || m.rule_kind !== "web_proof") return line;
  const r = webRule(m.rule);
  const sources = ruleSources(r);
  if (sources.length < 2) return line;
  return `${line} Read from ${list(contextSources(sources.map((s) => s.url)).map(sourceName))}${agreement(sources.length, sourcesNeeded(r))}.`;
}
