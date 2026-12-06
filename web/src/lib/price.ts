/**
 * Price markets: a token on Solana, priced by a Pyth feed, with a test on the
 * closing price (above/below a level, a move from the opening price, or a
 * range). Before one opens, its listed witnesses show the token trades at
 * least $50M a day and that its price agrees with the feed; the verified Pyth
 * price recorded then is the opening price (programs/predicant/src/instructions/price.rs).
 *
 * The words and the symbolic listing match crates/predicant-sdk render.rs and
 * view.rs exactly (checked against rust-vectors.json).
 */
import { feedById } from "./constants";
import type { PriceTestSpec, PythRuleSpec } from "./eventspec";
import { fmtScaled } from "./format";
import type { CheckJson, CmpName, PriceTestJson, PythRuleView, RuleView } from "./types";
import { CMP_SYMBOL, CMP_WORDS, faultTolerance, WEB_RESULT } from "./webproof";

/** price::MIN_DAILY_VOLUME_USD: a token qualifies if it trades at least this much a day. */
export const MIN_DAILY_VOLUME_USD = 50_000_000;
/** price::VOLUME_MAX_AGE_SECS: volume readings must be this fresh; the market must open within this long of both checks. */
export const VOLUME_MAX_AGE_SECS = 600;
/** price::PRICE_WITNESS_WINDOW_SECS: witnessed prices must be fetched within this of the Pyth reading. */
export const PRICE_WITNESS_WINDOW_SECS = 120;
/** price::MAX_PRICE_GAP_BPS: witnessed prices must be within this of Pyth's. */
export const MAX_PRICE_GAP_BPS = 200;
/** price::OPEN_PRICE_MAX_AGE_SECS: the opening Pyth reading must be at most this old when recorded. */
export const OPEN_PRICE_MAX_AGE_SECS = 60;
/** web::CLOCK_SKEW_SECS */
export const CLOCK_SKEW_SECS = 30;
/** A price market reads the feed at close, +30 s and +60 s (state::PRICE_SPACING_SECS). */
export const PRICE_SPACING_SECS = 30;
/** After the reading window, how long readings may still be posted before INVALID (resolve::INVALID_GRACE_SECS). */
export const INVALID_GRACE_SECS = 86_400;
/** state::PRICE_READINGS: readings at close, +30 s and +60 s. */
export const PRICE_READINGS = 3;
/**
 * create_market::MIN_PRICE_DELAY_SECS: the shortest max_delay_secs the program
 * accepts (three readings 30 s apart; the last needs 30 s to find an update).
 * Anything less is refused as BadRule.
 */
export const MIN_PRICE_DELAY_SECS = PRICE_SPACING_SECS * PRICE_READINGS;
/** create_market: the longest max_delay_secs (a day). */
export const MAX_PRICE_DELAY_SECS = 86_400;
/** The confidence limit the app asks for: Pyth's interval at most 1% of the price (the program takes 1 to 10,000). */
export const DEFAULT_MAX_CONF_BPS = 100;

/**
 * Why create_market would refuse this price rule (BadRule, FeedNotForMint),
 * in plain words, or null. The same checks as the program's validate(), so a
 * rule the app builds never reaches the wallet only to fail.
 */
export function priceRuleProblem(r: PythRuleSpec): string | null {
  if (!Number.isInteger(r.maxConfBps) || r.maxConfBps < 1 || r.maxConfBps > 10_000) return "The price's confidence limit must be between 0.01% and 100%.";
  if (!Number.isInteger(r.maxDelaySecs) || r.maxDelaySecs < MIN_PRICE_DELAY_SECS || r.maxDelaySecs > MAX_PRICE_DELAY_SECS)
    return `The closing price must be allowed at least ${durationWords(MIN_PRICE_DELAY_SECS)} to arrive (three readings 30 seconds apart), and at most a day.`;
  if (!Number.isInteger(r.expo) || r.expo < -18 || r.expo > 0) return "This feed's exponent isn't one the program takes.";
  const feed = feedById(r.feedId);
  if (!feed || feed.mint !== r.mint || feed.expo !== r.expo) return "This feed doesn't price that token.";
  const t = r.test;
  if (t.type === "move" && (t.bps === 0 || t.bps < -9_999 || t.bps > 100_000)) return "A move must be non-zero, a fall of less than 100% or a rise of at most 1,000%.";
  if (t.type === "range" && (t.low < 0n || t.low >= t.high)) return "The low end must be below the high end.";
  const n = r.witnesses.length;
  if (n < 1 || n > 5) return "Pick between one and five witnesses.";
  if (new Set(r.witnesses.map((w) => w.toLowerCase())).size !== n) return "A witness is listed twice.";
  const f = n - r.threshold;
  if (!Number.isInteger(r.threshold) || r.threshold < 1 || r.threshold > n || r.threshold > 4 || n < 3 * f + 1) return "That number of readings doesn't fit this many witnesses.";
  return null;
}

/** "24 hours", "90 minutes", "45 seconds" (render::duration_words). */
export function durationWords(secs: number): string {
  const [n, unit] = secs % 3600 === 0 ? [secs / 3600, "hour"] : secs % 60 === 0 ? [secs / 60, "minute"] : [secs, "second"];
  return `${n} ${unit}${n === 1 ? "" : "s"}`;
}

/** price::PRICE_SOURCES: how many fixed public sources the opening checks may read (any one is enough). */
export const PRICE_SOURCES = 2;
/** The fixed sources by index, for people: 0 = CoinGecko (every venue), 1 = GeckoTerminal (Solana's on-chain pools). */
export const PRICE_SOURCE_NAMES = ["CoinGecko", "GeckoTerminal"] as const;

/**
 * price::market_data_url: the public source `source` of a mint's US-dollar
 * price and 24-hour volume. 0 = CoinGecko's simple token price, 1 =
 * GeckoTerminal's token endpoint (values there are JSON strings).
 */
export function marketDataUrl(mint: string, source: number): string {
  return source === 0
    ? `https://api.coingecko.com/api/v3/simple/token_price/solana?contract_addresses=${mint}&vs_currencies=usd&include_24hr_vol=true`
    : `https://api.geckoterminal.com/api/v2/networks/solana/tokens/${mint}`;
}

/** price::volume_check: the day's volume (whole dollars) ≥ the minimum, read from source `source`. */
export function volumeCheck(mint: string, source: number): CheckJson {
  const pointer = source === 0 ? `/${mint}/usd_24h_vol` : "/data/attributes/volume_usd/h24";
  return { type: "json", guard: null, select: { type: "pointer", pointer }, test: { type: "floor", cmp: "gte", value: MIN_DAILY_VOLUME_USD } };
}

/** price::price_check: any non-negative price (its value is compared with Pyth by the program), read from source `source`. */
export function priceCheck(mint: string, source: number): CheckJson {
  const pointer = source === 0 ? `/${mint}/usd` : "/data/attributes/price_usd";
  return { type: "json", guard: null, select: { type: "pointer", pointer }, test: { type: "floor", cmp: "gte", value: 0 } };
}

/**
 * price::decimal_in_expo: a plain decimal ("59555", "72.12") as an integer in
 * units of 10^expo (extra digits truncated). Null for anything else.
 */
export function decimalInExpo(text: string, expo: number): bigint | null {
  if (!text || text.length > 40) return null;
  const dot = text.indexOf(".");
  const int = dot < 0 ? text : text.slice(0, dot);
  const frac = dot < 0 ? "" : text.slice(dot + 1);
  if (!/^\d+$/.test(int) || !/^\d*$/.test(frac)) return null;
  const scale = -expo;
  if (scale < 0 || scale > 18) return null;
  return BigInt(int + frac.slice(0, scale).padEnd(scale, "0"));
}

/** "180.25" in the feed's exponent, refusing more decimals than it keeps (null when not a plain positive number). */
export function priceInExpo(text: string, expo: number): bigint | null {
  const t = text.trim().replace(/^\$/, "").replace(/,/g, "");
  const dot = t.indexOf(".");
  if (dot >= 0 && t.length - dot - 1 > -expo) return null;
  return decimalInExpo(t, expo);
}

/** Basis points as an exact percentage with two decimals: 250 → "2.50" (Rust's {:.2} of bps / 100). */
export function bpsPercent(bps: number): string {
  const a = Math.abs(bps);
  return `${Math.floor(a / 100)}.${String(a % 100).padStart(2, "0")}`;
}

const big = (x: string | number | bigint | undefined) => BigInt(x ?? 0);

/** render::price_test_words: "at or above 80.00", "at least 5.00% above its opening price", "at least 70.00 and below 80.00". */
export function priceTestWords(t: PriceTestJson, expo: number): string {
  switch (t.type) {
    case "level":
      return `${CMP_WORDS[t.cmp]} ${fmtScaled(big(t.level), expo)}`;
    case "move":
      return `at least ${bpsPercent(t.bps)}% ${t.bps > 0 ? "above" : "below"} its opening price`;
    case "range":
      return `at least ${fmtScaled(big(t.low), expo)} and below ${fmtScaled(big(t.high), expo)}`;
  }
}

/** render::price_test_symbol: "≥ 80.00", "≥ open + 5.00%", "in [70.00, 80.00)". */
export function priceTestSymbol(t: PriceTestJson, expo: number): string {
  switch (t.type) {
    case "level":
      return `${CMP_SYMBOL[t.cmp]} ${fmtScaled(big(t.level), expo)}`;
    case "move":
      return `${t.bps > 0 ? "≥" : "≤"} open ${t.bps > 0 ? "+" : "−"} ${bpsPercent(t.bps)}%`;
    case "range":
      return `in [${fmtScaled(big(t.low), expo)}, ${fmtScaled(big(t.high), expo)})`;
  }
}

/** view::price_test_json: the test with each price also in the feed's units. */
export function priceTestView(t: PriceTestJson, expo: number): PriceTestJson {
  switch (t.type) {
    case "level":
      return { type: "level", cmp: t.cmp, level: String(t.level), level_display: fmtScaled(big(t.level), expo) };
    case "move":
      return { type: "move", bps: t.bps };
    case "range":
      return { type: "range", low: String(t.low), high: String(t.high), low_display: fmtScaled(big(t.low), expo), high_display: fmtScaled(big(t.high), expo) };
  }
}

/** A price test from the spec form (bigints) to the view form (decimal text). */
export function priceTestFromSpec(t: PriceTestSpec): PriceTestJson {
  switch (t.type) {
    case "level":
      return { type: "level", cmp: t.cmp, level: t.level.toString() };
    case "move":
      return { type: "move", bps: t.bps };
    case "range":
      return { type: "range", low: t.low.toString(), high: t.high.toString() };
  }
}

/** view::rule_json for a price rule (what the gateway shows as `rule`). */
export function pythRuleView(r: { feed_id: string; expo: number; mint: string; test: PriceTestJson; max_conf_bps: number; max_delay_secs: number; witnesses: string[]; threshold: number }): PythRuleView {
  const feed = feedById(r.feed_id);
  return {
    feed_id: r.feed_id,
    feed_symbol: feed?.symbol,
    feed_account: feed?.account,
    mint: r.mint,
    expo: r.expo,
    test: priceTestView(r.test, r.expo),
    test_text: priceTestWords(r.test, r.expo),
    max_conf_bps: r.max_conf_bps,
    max_delay_secs: r.max_delay_secs,
    witnesses: r.witnesses,
    threshold: r.threshold,
    fault_tolerance: faultTolerance(r.witnesses.length, r.threshold),
    volume_sources: Array.from({ length: PRICE_SOURCES }, (_, i) => marketDataUrl(r.mint, i)),
    min_daily_volume_usd: MIN_DAILY_VOLUME_USD,
    max_price_gap_bps: MAX_PRICE_GAP_BPS,
  };
}

/** The price fields of a rule view (the caller has checked rule_kind). */
export function pythRule(rule: RuleView): PythRuleView {
  return rule as unknown as PythRuleView;
}

/** A price rule's test, or a level test read from an older view shape (cmp + threshold). */
export function testOf(rule: RuleView): PriceTestJson {
  if (rule.test && typeof rule.test === "object") return rule.test as PriceTestJson;
  return { type: "level", cmp: (rule.cmp ?? "gte") as CmpName, level: String(rule.threshold ?? 0) };
}

/** "$50,000,000" */
export function usdWhole(x: number): string {
  return `$${x.toLocaleString("en-US")}`;
}

// ---------------------------------------------------------------- readings for the opening steps

/** One witness's verified reading (signature checked against the address it was asked as). */
export interface PriceReading {
  witness: string;
  result: number;
  extracted: string;
  fetchedAt: number;
  httpStatus: number;
  contentSha256: string;
  /** r ‖ s ‖ v, hex. */
  signature: string;
  reason: string;
}

/** n − f volume readings the program accepts now (a minute's room for signing and sending). */
export function volumeEvidence(readings: PriceReading[], k: number, now: number): PriceReading[] | null {
  const seen = new Set<string>();
  const picked = readings
    .filter((r) => r.result === WEB_RESULT.holds && r.fetchedAt >= now - VOLUME_MAX_AGE_SECS + 60 && r.fetchedAt <= now + CLOCK_SKEW_SECS)
    .filter((r) => (seen.has(r.witness.toLowerCase()) ? false : (seen.add(r.witness.toLowerCase()), true)))
    .slice(0, k);
  return picked.length >= k ? picked : null;
}

/**
 * n − f price readings the program accepts with a Pyth reading of `price`
 * published at `publish`: fetched within the window around it (with room for
 * the account to move on a little before the transaction lands) and within
 * the allowed gap of it.
 */
export function priceEvidence(readings: PriceReading[], k: number, expo: number, price: bigint, publish: number): PriceReading[] | null {
  const seen = new Set<string>();
  const picked = readings
    .filter((r) => {
      if (r.result !== WEB_RESULT.holds) return false;
      if (r.fetchedAt < publish - PRICE_WITNESS_WINDOW_SECS + 30 || r.fetchedAt > publish + PRICE_WITNESS_WINDOW_SECS) return false;
      const seenPrice = decimalInExpo(r.extracted, expo);
      if (seenPrice === null) return false;
      const gap = seenPrice > price ? seenPrice - price : price - seenPrice;
      return gap * 10_000n <= BigInt(MAX_PRICE_GAP_BPS) * price;
    })
    .filter((r) => (seen.has(r.witness.toLowerCase()) ? false : (seen.add(r.witness.toLowerCase()), true)))
    .slice(0, k);
  return picked.length >= k ? picked : null;
}

// ---------------------------------------------------------------- prices for people

/** A plain decimal ("59379.36538639") as an exact scaled integer, or null. */
export function decimalParts(text: string): { v: bigint; scale: number } | null {
  const m = /^(-?)(\d+)(?:\.(\d+))?$/.exec(text.trim());
  if (!m) return null;
  const frac = m[3] ?? "";
  const v = BigInt(m[2] + frac);
  return { v: m[1] ? -v : v, scale: frac.length };
}

/** Which way a shown price is rounded: "up" for "or higher", "down" for "or lower". */
export type Rounding = "up" | "down" | "nearest";

/**
 * How many decimals a price shows (render::display_decimals): cents from 1 up;
 * below 1, four significant digits. Never more than `max`, the feed's own
 * precision, where every price is exact.
 */
export function displayDecimals(v: bigint, scale: number, max: number): number {
  const a = v < 0n ? -v : v;
  const one = 10n ** BigInt(scale);
  let d = 2;
  if (a > 0n && a < one) {
    let zeros = 0;
    for (let x = a * 10n; x < one; x *= 10n) zeros++;
    d = Math.max(2, zeros + 4);
  }
  return Math.max(0, Math.min(d, max));
}

/** v / 10^scale rounded to `d` decimals, in units of 10^-d. */
export function roundTo(v: bigint, scale: number, d: number, mode: Rounding): bigint {
  if (d >= scale) return v * 10n ** BigInt(d - scale);
  const div = 10n ** BigInt(scale - d);
  const q = v / div; // toward zero
  const r = v % div;
  if (r === 0n) return q;
  if (mode === "nearest") return (r < 0n ? -r : r) * 2n >= div ? q + (v < 0n ? -1n : 1n) : q;
  if (mode === "up") return v > 0n ? q + 1n : q;
  return v < 0n ? q - 1n : q;
}

/** Units of 10^-d as plain decimal text with exactly d decimals: (5759798n, 2) → "57597.98". */
export function unitsText(units: bigint, d: number): string {
  const neg = units < 0n;
  const a = (neg ? -units : units).toString().padStart(d + 1, "0");
  const whole = a.slice(0, a.length - d);
  return `${neg ? "-" : ""}${whole}${d > 0 ? `.${a.slice(a.length - d)}` : ""}`;
}

/**
 * render::move_level: the closing price a move market compares with, as the
 * program does (YES iff price·10⁴ ≥ open·(10⁴ + bps) for a rise, ≤ for a fall;
 * state.rs PriceTest::Move), shown to cents (fewer than four significant digits
 * below $1) and rounded the safe way: up for a rise ("or higher"), down for a
 * fall ("or lower"). Any price at the precision shown is then on the side the
 * figure says. `open` is in the feed's units (10^expo).
 */
export function moveLevel(open: bigint, expo: number, bps: number): string {
  const v = open * BigInt(10_000 + bps);
  const scale = -expo + 4;
  const d = displayDecimals(v, scale, Math.max(0, -expo));
  return unitsText(roundTo(v, scale, d, bps > 0 ? "up" : "down"), d);
}

/** Which way a level is rounded so "at or above $X" (and the rest) stays exactly right at the precision shown; null: shown exactly. */
export const LEVEL_ROUNDING: Record<CmpName, Rounding | null> = { gte: "up", gt: "down", lte: "down", lt: "up", eq: null, ne: null };

/**
 * A price for people: "$58,000", "$70.50", "$57,597.98", "$0.001235", "0.05 ETH".
 * Cents from $1 up (whole dollars without them), four significant digits below.
 * `text` is an exact decimal; `round` says which way to round it (null: as it is).
 */
export function priceForPeople(text: string, quote: string | null, round: Rounding | null = "nearest"): string {
  const p = decimalParts(text);
  if (!p) return quote === "USD" ? `$${text}` : quote ? `${text} ${quote}` : text;
  let plain: string;
  if (round === null) {
    plain = trimDecimals(unitsText(p.v, p.scale), p.scale);
  } else {
    // Past the text's own decimals the value is exact anyway: zeros, trimmed below.
    const d = displayDecimals(p.v, p.scale, 18);
    plain = trimDecimals(unitsText(roundTo(p.v, p.scale, d, round), d), d);
  }
  const [whole, frac] = plain.split(".");
  const neg = whole.startsWith("-");
  const grouped = `${neg ? "-" : ""}${(neg ? whole.slice(1) : whole).replace(/\B(?=(\d{3})+(?!\d))/g, ",")}${frac ? `.${frac}` : ""}`;
  if (quote === "USD") return neg ? `-$${grouped.slice(1)}` : `$${grouped}`;
  return quote ? `${grouped} ${quote}` : grouped;
}

/** Whole numbers lose their zero decimals ("58000.00" → "58000"); others show at least two ("0.5000" → "0.50", "70.5" → "70.50"). */
function trimDecimals(t: string, d: number): string {
  if (d === 0 || !t.includes(".")) return t;
  const [whole, frac] = t.split(".");
  if (/^0+$/.test(frac)) return whole;
  let f = frac.padEnd(2, "0");
  while (f.length > 2 && f.endsWith("0")) f = f.slice(0, -1);
  return `${whole}.${f}`;
}

/** A move in percent without trailing zeros: 300 → "3", -250 → "2.5", 1 → "0.01". */
export function movePercent(bps: number): string {
  const a = Math.abs(bps);
  const frac = String(a % 100).padStart(2, "0").replace(/0+$/, "");
  return `${Math.floor(a / 100)}${frac ? `.${frac}` : ""}`;
}
