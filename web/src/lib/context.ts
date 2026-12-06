/**
 * What a market is about, as one plain sentence under its question: the teams and
 * where and when they play, the weather station and threshold, the token and its
 * test. Every word comes from the market's `context` (crates/predicant-gateway/src/
 * context.rs: the rule plus facts from the sources it reads) or, without a
 * gateway, from the rule alone. Nothing here is AI-written, and none of it is the
 * rule: the question and the full rule text stay as they are.
 */
import { feedName, webRule } from "./render";
import { priceTestView, testOf } from "./price";
import { fahrenheit, fahrenheitWhole, hostOf, recognize, ruleSources, trimDecimal as decimalText, trimZeros } from "./webproof";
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
  if (u.host === "site.api.espn.com" && /^\/apis\/site\/v2\/sports\/[a-z0-9.-]{1,32}\/[a-z0-9.-]{1,32}\/summary$/.test(u.pathname) && /^\d{1,20}$/.test(u.searchParams.get("event") ?? "")) {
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
export function marketContext(m: Pick<MarketView, "rule_kind" | "rule" | "close_ts"> & Partial<Pick<MarketView, "context" | "open_price_display" | "open_publish_time">>): MarketContext | null {
  return m.context ?? ruleContext(m);
}

// ---------------------------------------------------------------- the sentence

export interface SentenceOptions {
  /** IANA time zone; default: the viewer's. */
  timeZone?: string;
  /** Unix seconds, for leaving out this year. */
  now?: number;
}

/** "Sat Dec 5, 1:00 PM" in the viewer's time zone (the year too when it isn't this year's). */
export function localWhen(ts: number, o: SentenceOptions = {}): string {
  const fmt = new Intl.DateTimeFormat("en-US", { weekday: "short", month: "short", day: "numeric", year: "numeric", hour: "numeric", minute: "2-digit", timeZone: o.timeZone });
  const part = (parts: Intl.DateTimeFormatPart[], t: Intl.DateTimeFormatPartTypes) => parts.find((p) => p.type === t)?.value ?? "";
  const p = fmt.formatToParts(new Date(ts * 1000));
  const nowYear = part(fmt.formatToParts(new Date((o.now ?? Date.now() / 1000) * 1000)), "year");
  const year = part(p, "year");
  return `${part(p, "weekday")} ${part(p, "month")} ${part(p, "day")}${year !== nowYear ? ` ${year}` : ""}, ${part(p, "hour")}:${part(p, "minute")} ${part(p, "dayPeriod")}`;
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
  // "the Detroit Red Wings", but "Arsenal": soccer clubs go without the article.
  const the = c.sport === "soccer" ? "" : "the ";
  const team = (t: SportsContext["home"]) => `${t.name}${t.record ? ` (${t.record})` : ""}`;
  const v = c.venue;
  const where = v ? ` at ${v.name}${v.city && !v.name.includes(v.city) ? `, ${v.city}` : ""}` : "";
  const out = [c.neutral_site ? `${team(c.home)} and ${the}${team(c.away)} meet${where}.` : `${team(c.home)} host ${the}${team(c.away)}${where}.`];
  const what = [c.league, c.season_type].filter(Boolean).join(" ");
  const when = c.start_ts ? localWhen(c.start_ts, o) : "";
  if (what || when) out.push(`${[what, when].filter(Boolean).join(", ")}.`);
  const yes = c.yes === "home" ? c.home : c.yes === "away" ? c.away : null;
  if (yes) out.push(`YES if ${the}${yes.short_name ?? yes.name} win.`);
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

/** A price in the quote currency: "$60,000", "$70.82", "0.05 ETH". */
function money(text: string, quote: string | null): string {
  const t = /\.0+$/.test(text) ? text.replace(/\.0+$/, "") : text;
  const [whole, frac] = t.split(".");
  const grouped = whole.replace(/\B(?=(\d{3})+(?!\d))/g, ",");
  const n = frac ? `${grouped}.${frac}` : grouped;
  if (quote === "USD") return `$${n}`;
  return quote ? `${n} ${quote}` : n;
}

const LEVEL_WORDS: Record<CmpName, string> = { gte: "at or above", gt: "above", lte: "at or below", lt: "below", eq: "exactly", ne: "anything but" };

function priceSentence(c: PriceContext, o: SentenceOptions): string {
  const name = c.name ?? c.symbol ?? c.feed ?? "the price";
  const on = `on ${localWhen(c.close_ts, o)}`;
  const t = c.test;
  switch (t.type) {
    case "level":
      return `Will ${name} be ${LEVEL_WORDS[t.cmp]} ${money(t.level_display ?? t.level, c.quote)} ${on}?`;
    case "move": {
      const pct = trimZeros((Math.abs(t.bps) / 100).toFixed(2));
      const open = c.open_price ? ` of ${money(c.open_price, c.quote)}` : "";
      return `Will ${name} be ${t.bps > 0 ? "up" : "down"} at least ${pct}% from its opening price${open} ${on}?`;
    }
    case "range":
      return `Will ${name} be at least ${money(t.low_display ?? t.low, c.quote)} and below ${money(t.high_display ?? t.high, c.quote)} ${on}?`;
  }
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
export function contextSentence(c: MarketContext | null | undefined, o: SentenceOptions = {}): string | null {
  if (!c) return null;
  switch (c.kind) {
    case "sports":
      return sportsSentence(c, o);
    case "weather":
      return weatherSentence(c, o);
    case "price":
      return priceSentence(c, o);
    case "web":
      return webSentence(c, o);
    case "fx":
      return fxSentence(c, o);
    default:
      return null;
  }
}

/** A market's line under its question. */
export function contextLine(m: Parameters<typeof marketContext>[0], o?: SentenceOptions): string | null {
  return contextSentence(marketContext(m), o);
}
