/**
 * Plain-language rendering of a market's rule. Like crates/predicant-sdk/src/render.rs,
 * every word is generated from the rule itself, never typed by a creator, so a
 * market cannot say something its rule does not do.
 */
import { config } from "./config";
import { feedById } from "./constants";
import { fmtScaled, fmtWhen, shortAddr, type WhenOptions } from "./format";
import type { CmpName, MarketLabels, MarketView, RuleKind, RuleView, SourceView, StakeCapView, WebRuleView } from "./types";
import { STAKE_CAP_MULTIPLE } from "./constants";
import { bpsPercent, durationWords, INVALID_GRACE_SECS, LEVEL_ROUNDING, type Rounding, MAX_PRICE_GAP_BPS, MIN_DAILY_VOLUME_USD, moveLevel, movePercent, priceForPeople, priceTestSymbol, priceTestWords, PRICE_SPACING_SECS, pythRule, testOf } from "./price";
import { CMP_SYMBOL, CMP_WORDS, checkShort, fmtTimeUtc, hostOf, invalidPayout, recognize, ruleSources, sourcesNeeded, webRuleSymbolic, webRuleText, webTitle } from "./webproof";

export { CMP_SYMBOL, CMP_WORDS, fmtTimeUtc };
const CMP_HOLD: Record<CmpName, string> = { gte: "at least", gt: "more than", lte: "at most", lt: "less than", eq: "exactly", ne: "anything but" };

/** The web-proof fields of a rule view (the caller has checked rule_kind). */
export function webRule(rule: RuleView): WebRuleView {
  return rule as unknown as WebRuleView;
}

export function feedName(rule: RuleView): string {
  if (rule.feed_symbol) return String(rule.feed_symbol);
  const f = rule.feed_id ? feedById(String(rule.feed_id)) : undefined;
  return f ? f.symbol : `Pyth feed ${String(rule.feed_id ?? "").slice(0, 12)}…`;
}

/**
 * A price of this market's feed for people ("$46,273.71"), from the exact
 * decimal the chain recorded ("46273.70692015"). The quote comes from the feed's
 * name (BTC/USD: dollars); an unknown feed is shown in dollars as before.
 */
export function feedPrice(rule: RuleView, text: string): string {
  const feed = feedName(rule);
  const quote = /^[A-Z0-9]+\/[A-Z0-9]+$/.test(feed) ? feed.split("/")[1] : "USD";
  return priceForPeople(text, quote);
}

/** Threshold of a token rule in whole tokens when the decimals are known. */
export function tokenAmount(rule: RuleView, value: number): string {
  const dec = typeof rule.token_decimals === "number" ? rule.token_decimals : undefined;
  const sym = typeof rule.token_symbol === "string" ? ` ${rule.token_symbol}` : "";
  if (dec === undefined) return `${value.toLocaleString("en-US")} base units`;
  return `${(value / 10 ** dec).toLocaleString("en-US", { maximumFractionDigits: dec })}${sym}`;
}

const expoOf = (rule: RuleView) => Number(rule.expo ?? 0);

/** One-line title in the gateway's format, e.g. "SOL/USD ≥ 80.00 at 2026-12-05 21:00:00 UTC". */
export function title(kind: RuleKind, rule: RuleView, closeTs: number): string {
  const when = fmtTimeUtc(closeTs);
  const cmp = (rule.cmp ?? "gte") as CmpName;
  switch (kind) {
    case "pyth_price":
      return `${feedName(rule)} ${priceTestSymbol(testOf(rule), expoOf(rule))} at ${when}`;
    case "token_supply":
      return `Supply of ${String(rule.mint).slice(0, 8)}… ${CMP_SYMBOL[cmp]} ${rule.threshold} at ${when}`;
    case "token_balance":
      return `Balance of ${String(rule.account).slice(0, 8)}… ${CMP_SYMBOL[cmp]} ${rule.threshold} at ${when}`;
    case "web_proof":
      return webTitle(webRule(rule), closeTs);
    case "question":
      return String(rule.text ?? "");
  }
}

/**
 * render::market_title: `title`, except that a price market moving from its opening
 * price names the level once trading has opened ("BTC/USD ≤ 57597.98 (open − 3.00%) at …").
 */
export function marketTitle(kind: RuleKind, rule: RuleView, closeTs: number, open: Partial<Pick<MarketView, "open_price" | "open_publish_time">> = {}): string {
  const t = kind === "pyth_price" ? testOf(rule) : null;
  const price = openPriceOf(open);
  if (t?.type !== "move" || price === null) return title(kind, rule, closeTs);
  const sym = priceTestSymbol(t, expoOf(rule)).replace(/^[≥≤] /, "");
  return `${feedName(rule)} ${t.bps > 0 ? "≥" : "≤"} ${moveLevel(price, expoOf(rule), t.bps)} (${sym}) at ${fmtTimeUtc(closeTs)}`;
}

/** The full rule in words (same text as render::rule_text). */
/**
 * The full rule in words. `half`: the market pays half on INVALID (opened before
 * the program kept a price average); leave it false for a new market.
 */
export function ruleText(kind: RuleKind, rule: RuleView, closeTs: number, half = false): string {
  const when = fmtTimeUtc(closeTs);
  const cmp = (rule.cmp ?? "gte") as CmpName;
  switch (kind) {
    case "pyth_price": {
      const p = pythRule(rule);
      return (
        `YES if the ${feedName(rule)} price is ${priceTestWords(testOf(rule), expoOf(rule))} at ${when}, judged by the median of three Pyth readings: the feed's ` +
        `first update published at or after close, ${PRICE_SPACING_SECS} seconds after and ${2 * PRICE_SPACING_SECS} seconds after. Each must be ` +
        `verified on-chain by the Pyth receiver program, published no later than ${rule.max_delay_secs} seconds after close, and ` +
        `have a confidence interval no wider than ${bpsPercent(Number(rule.max_conf_bps))}% of the price. Anyone may post a reading; if all three ` +
        `haven't been posted ${durationWords(INVALID_GRACE_SECS)} after that window, the market settles INVALID: ${invalidPayout(half)}. Before it opened, ${p.threshold} of its ${(p.witnesses ?? []).length} listed witnesses ` +
        `showed that the token (Solana mint ${p.mint}) traded at least $${MIN_DAILY_VOLUME_USD} in the previous day and that its price ` +
        `agreed with the feed to within ${MAX_PRICE_GAP_BPS / 100}%; the opening price is the verified Pyth reading recorded then.`
      );
    }
    case "token_supply":
      return `YES if the total supply of SPL mint ${rule.mint} is ${CMP_WORDS[cmp]} ${rule.threshold} (base units) when it is first read on-chain at or after ${when}. Anyone can post the reading; the first one is final.`;
    case "token_balance":
      return `YES if SPL token account ${rule.account} holds ${CMP_WORDS[cmp]} ${rule.threshold} (base units) when it is first read on-chain at or after ${when}. Anyone can post the reading; the first one is final.`;
    case "web_proof":
      return webRuleText(webRule(rule), closeTs, half);
    case "question":
      return `"${rule.text}" This kind of market (decided by votes) is retired. Nobody decides it: after ${when} it settles INVALID and every YES and NO token redeems for half.`;
  }
}

/** The rule as a deterministic listing of exactly what code checks (same text as view::rule_symbolic). */
export function ruleSymbolic(kind: RuleKind, rule: RuleView, closeTs: number, createdTs: number): string {
  const close = fmtTimeUtc(closeTs);
  const cmp = (rule.cmp ?? "gte") as CmpName;
  switch (kind) {
    case "pyth_price": {
      const feed = rule.feed_id ? feedById(String(rule.feed_id))?.symbol ?? String(rule.feed_id) : "";
      const p = pythRule(rule);
      return [
        "rule        pyth_price",
        `feed        ${feed}`,
        `mint        ${p.mint}`,
        `open        ${p.threshold} of ${(p.witnesses ?? []).length} witnesses: 24h volume >= $${MIN_DAILY_VOLUME_USD} and price within ${bpsPercent(MAX_PRICE_GAP_BPS)}% of`,
        "            a verified Pyth reading (<= 60s old), recorded as the opening price",
        `reading     first PriceUpdateV2 with publish_time >= ${close}`,
        `            and publish_time <= close + ${rule.max_delay_secs}s, verified by the Pyth receiver`,
        `            conf <= ${bpsPercent(Number(rule.max_conf_bps))}% of price; earliest valid reading replaces later ones`,
        `YES  iff    price ${priceTestSymbol(testOf(rule), expoOf(rule))}`,
        `INVALID     if no valid reading is posted by close + ${rule.max_delay_secs}s + ${INVALID_GRACE_SECS}s`,
      ].join("\n");
    }
    case "token_supply":
      return [
        "rule        token_supply",
        `mint        ${rule.mint}`,
        `reading     supply at the first observation at or after ${close}`,
        "            (observation must be alone in its transaction; closed mint reads 0)",
        `YES  iff    supply ${CMP_SYMBOL[cmp]} ${rule.threshold}`,
      ].join("\n");
    case "token_balance":
      return [
        "rule        token_balance",
        `account     ${rule.account}`,
        `reading     amount at the first observation at or after ${close}`,
        "            (observation must be alone in its transaction; closed account reads 0)",
        `YES  iff    amount ${CMP_SYMBOL[cmp]} ${rule.threshold}`,
      ].join("\n");
    case "web_proof":
      return webRuleSymbolic(webRule(rule), closeTs, createdTs);
    case "question":
      return `rule        retired_question\nresult      INVALID after ${close} (every token pays 0.5)`;
  }
}

/**
 * A price market's opening price in the feed's units, once it is recorded
 * (open_publish_time set), else null.
 */
export function openPriceOf(m: Partial<Pick<MarketView, "open_price" | "open_publish_time">>): bigint | null {
  if (!m.open_publish_time || m.open_publish_time <= 0 || !m.open_price || !/^\d+$/.test(m.open_price)) return null;
  const p = BigInt(m.open_price);
  return p > 0n ? p : null;
}

const LEVEL_PHRASE: Record<CmpName, (x: string) => string> = {
  gte: (x) => `${x} or higher`,
  gt: (x) => `above ${x}`,
  lte: (x) => `${x} or lower`,
  lt: (x) => `below ${x}`,
  eq: (x) => `exactly ${x}`,
  ne: (x) => `anything but ${x}`,
};

/**
 * The market as a plain question, for headings: "Will SOL/USD be $80 or higher at 21:00 UTC, Sat 5 Dec?".
 * A price market that moves from its opening price reads as the dollar level once
 * trading has opened ("Will BTC/USD be $57,597.98 or lower at …?"), rounded the safe
 * way (price.ts moveLevel). A template market with the gateway's `labels` is named
 * by teams or station ("Will the Boston Celtics beat the New York Knicks (Dec 7)?");
 * without them (no gateway) by its ids. Times go through fmtWhen.
 */
export function headline(
  m: Pick<MarketView, "rule_kind" | "rule" | "close_ts"> & Partial<Pick<MarketView, "open_price" | "open_publish_time">> & { labels?: MarketLabels | null },
  o: WhenOptions = {},
): string {
  const r = m.rule;
  const cmp = (r.cmp ?? "gte") as CmpName;
  const when = fmtWhen(m.close_ts, o);
  switch (m.rule_kind) {
    case "pyth_price": {
      const name = feedName(r);
      const quote = name.endsWith("/USD") ? "USD" : null;
      const t = testOf(r);
      const e = expoOf(r);
      const price = (units: string | number, round: Rounding | null) => priceForPeople(fmtScaled(BigInt(units), e), quote, round);
      if (t.type === "level") return `Will ${name} be ${LEVEL_PHRASE[t.cmp](price(t.level, LEVEL_ROUNDING[t.cmp]))} at ${when}?`;
      if (t.type === "move") {
        const open = openPriceOf(m);
        if (open === null) return `Will ${name} be at least ${movePercent(t.bps)}% ${t.bps > 0 ? "above" : "below"} its price when trading opens, at ${when}?`;
        const level = priceForPeople(moveLevel(open, e, t.bps), quote, null);
        return `Will ${name} be ${t.bps > 0 ? `${level} or higher` : `${level} or lower`} at ${when}?`;
      }
      return `Will ${name} be at least ${price(t.low, "up")} and below ${price(t.high, "up")} at ${when}?`;
    }
    case "token_balance": {
      const who = `token account ${shortAddr(String(r.account))}`;
      return `Will ${who} hold ${CMP_HOLD[cmp]} ${tokenAmount(r, Number(r.threshold))} at ${when}?`;
    }
    case "token_supply": {
      const who = `token ${shortAddr(String(r.mint))}`;
      return `Will the supply of ${who} be ${CMP_HOLD[cmp]} ${tokenAmount(r, Number(r.threshold))} at ${when}?`;
    }
    case "web_proof": {
      // The headline names the first listed source; the market page lists every one.
      const w = webRule(r);
      const first = ruleSources(w)[0];
      if (!first) return `Web market closing ${when}`;
      const known = recognize({ url: first.url, check: first.check, mode: w.mode });
      if (known) return known.headline(when, m.labels);
      if (first.check.type === "text_contains") {
        return w.mode === "before_deadline" ? `Will ${hostOf(first.url)} show “${first.check.text}” before ${when}?` : `Does ${hostOf(first.url)} show “${first.check.text}” in its final record?`;
      }
      return `${hostOf(first.url)}: ${checkShort(first.check)}${w.mode === "before_deadline" ? ` before ${when}` : ""}?`;
    }
    case "question": {
      const t = String(r.text ?? "").trim();
      return t;
    }
  }
}

export const KIND_LABEL: Record<RuleKind, string> = {
  pyth_price: "Price",
  token_balance: "Wallet balance",
  token_supply: "Token supply",
  web_proof: "Web proof",
  question: "Retired question",
};

export function isCollateral(mint: string): boolean {
  return !!config.collateralMint && config.collateralMint === mint;
}

/** Every source a web market reads (empty for other kinds). */
export function sourcesOf(m: Pick<MarketView, "rule_kind" | "rule">): SourceView[] {
  return m.rule_kind === "web_proof" ? ruleSources(webRule(m.rule)) : [];
}

/** The sources in a few words for a card: "statsapi.mlb.com + site.api.espn.com (all agree)". */
export function sourcesLabel(m: Pick<MarketView, "rule_kind" | "rule">): string {
  const list = sourcesOf(m);
  if (list.length <= 1) return list[0]?.host ?? "";
  const need = sourcesNeeded(webRule(m.rule));
  const hosts = [...new Set(list.map((x) => x.host))].join(" + ");
  return `${hosts} (${need === list.length ? "all agree" : need === 1 ? "any one" : `${need} of ${list.length}`})`;
}

/** What the outcome follows from, in a sentence. */
export function sourceLine(m: MarketView): string {
  switch (m.rule_kind) {
    case "pyth_price": {
      const p = pythRule(m.rule);
      const n = (p.witnesses ?? []).length;
      return `The ${feedName(m.rule)} price from Pyth, verified on Solana by the Pyth receiver program. Before it opened, ${p.threshold} of ${n} listed witnesses showed the token trades at least $50M a day and that its price agreed with Pyth.`;
    }
    case "token_balance":
      return "The token account's balance, read straight from Solana at or after close. (Balance markets are retired: no new ones can be created.)";
    case "token_supply":
      return "The token's total supply, read straight from Solana at or after close. (Supply markets are retired: no new ones can be created.)";
    case "web_proof": {
      const w = webRule(m.rule);
      const sources = ruleSources(w);
      const need = sourcesNeeded(w);
      const hosts = sources.map((x) => x.host).join(sources.length === 2 ? " and " : ", ");
      const agree =
        sources.length === 1
          ? ""
          : need === sources.length
            ? `, on each of the ${sources.length} sources`
            : need === 1
              ? `, on any one of the ${sources.length} sources`
              : `, on ${need} of the ${sources.length} sources`;
      return `The signed readings of ${hosts} by the ${w.witnesses.length} witnesses listed when the market was created: ${w.threshold} must agree${agree}. The program checks every signature; no one adjudicates.`;
    }
    case "question":
      return "No reading: question markets decided by votes are retired. This one settles INVALID after close, and every token pays half.";
  }
}

/** render::schedule_text: when trading stops and when the result is read, for a market whose creator stops trading early. */
export function scheduleText(closeTs: number, tradingEndTs: number | null | undefined): string | null {
  if (!tradingEndTs || tradingEndTs <= 0 || tradingEndTs >= closeTs) return null;
  return `Trading stops at ${fmtTimeUtc(tradingEndTs)}, before the result is read at ${fmtTimeUtc(closeTs)} (orders close a few seconds earlier).`;
}

/** render::fmt_dollars: base units as dollars, rounded down to the cent, a unit taken as $1 ("$5,097.45"). */
export function fmtDollars(units: number | bigint, decimals: number): string {
  const cents = (BigInt(units) * 100n) / 10n ** BigInt(decimals);
  const whole = (cents / 100n).toString().replace(/\B(?=(\d{3})+(?!\d))/g, ",");
  return `$${whole}.${(cents % 100n).toString().padStart(2, "0")}`;
}

function fmtSol(lamports: number): string {
  return (lamports / 1e9).toFixed(4).replace(/0+$/, "").replace(/\.$/, "");
}

/** render::stake_cap_text: the most a web market can hold because of its witnesses' stake. */
export function stakeCapText(cap: number, quorumLamports: number, threshold: number, decimals: number): string {
  return (
    `This market can hold at most ${fmtDollars(cap, decimals)}: ${STAKE_CAP_MULTIPLE}× its witnesses' stake (the ${threshold} least-staked who can settle it put up ${fmtSol(quorumLamports)} SOL, valued when it opened). ` +
    "The stake makes a false result costly for them; it isn't insurance and doesn't repay traders."
  );
}

/** view::stake_cap_json from a decoded market. */
export function stakeCapView(kind: RuleKind | string, rule: unknown, cap: number, quorumLamports: number, decimals: number): StakeCapView | null {
  if (kind !== "web_proof" || cap <= 0) return null;
  const threshold = (rule as { threshold?: number }).threshold ?? 0;
  return { multiple: STAKE_CAP_MULTIPLE, quorum_stake_lamports: quorumLamports, cap, text: stakeCapText(cap, quorumLamports, threshold, decimals) };
}
