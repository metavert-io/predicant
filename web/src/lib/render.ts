/**
 * Plain-language rendering of a market's rule. Like crates/predicant-sdk/src/render.rs,
 * every word is generated from the rule itself, never typed by a creator, so a
 * market cannot say something its rule does not do.
 */
import { config } from "./config";
import { feedById } from "./constants";
import { fmtScaled, shortAddr } from "./format";
import type { CmpName, MarketView, RuleKind, RuleView } from "./types";

export const CMP_SYMBOL: Record<CmpName, string> = { gte: "≥", gt: ">", lte: "≤", lt: "<" };
export const CMP_WORDS: Record<CmpName, string> = { gte: "at or above", gt: "above", lte: "at or below", lt: "below" };
const CMP_HOLD: Record<CmpName, string> = { gte: "at least", gt: "more than", lte: "at most", lt: "less than" };

export function fmtTimeUtc(ts: number): string {
  const d = new Date(ts * 1000);
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getUTCFullYear()}-${p(d.getUTCMonth() + 1)}-${p(d.getUTCDate())} ${p(d.getUTCHours())}:${p(d.getUTCMinutes())}:${p(d.getUTCSeconds())} UTC`;
}

function shortWhen(ts: number): string {
  const d = new Date(ts * 1000);
  const day = d.toLocaleDateString("en-GB", { timeZone: "UTC", day: "numeric", month: "short", year: "numeric" });
  const time = d.toLocaleTimeString("en-GB", { timeZone: "UTC", hour: "2-digit", minute: "2-digit" });
  return `${day}, ${time} UTC`;
}

export function feedName(rule: RuleView): string {
  if (rule.feed_symbol) return String(rule.feed_symbol);
  const f = rule.feed_id ? feedById(String(rule.feed_id)) : undefined;
  return f ? f.symbol : `Pyth feed ${String(rule.feed_id ?? "").slice(0, 12)}…`;
}

/** Threshold of a token rule in whole tokens when the decimals are known. */
export function tokenAmount(rule: RuleView, value: number): string {
  const dec = typeof rule.token_decimals === "number" ? rule.token_decimals : undefined;
  const sym = typeof rule.token_symbol === "string" ? ` ${rule.token_symbol}` : "";
  if (dec === undefined) return `${value.toLocaleString("en-US")} base units`;
  return `${(value / 10 ** dec).toLocaleString("en-US", { maximumFractionDigits: dec })}${sym}`;
}

function priceDisplay(rule: RuleView): string {
  return rule.threshold_display ? String(rule.threshold_display) : fmtScaled(Number(rule.threshold ?? 0), Number(rule.expo ?? 0));
}

/** One-line title in the gateway's format, e.g. "SOL/USD ≥ 80.00 at 2026-12-05 21:00:00 UTC". */
export function title(kind: RuleKind, rule: RuleView, closeTs: number): string {
  const when = fmtTimeUtc(closeTs);
  const cmp = (rule.cmp ?? "gte") as CmpName;
  switch (kind) {
    case "pyth_price":
      return `${feedName(rule)} ${CMP_SYMBOL[cmp]} ${priceDisplay(rule)} at ${when}`;
    case "token_supply":
      return `Supply of ${String(rule.mint).slice(0, 8)}… ${CMP_SYMBOL[cmp]} ${rule.threshold} at ${when}`;
    case "token_balance":
      return `Balance of ${String(rule.account).slice(0, 8)}… ${CMP_SYMBOL[cmp]} ${rule.threshold} at ${when}`;
    case "question":
      return String(rule.text ?? "");
  }
}

/** The full rule in words (same text as render::rule_text). */
export function ruleText(kind: RuleKind, rule: RuleView, closeTs: number): string {
  const when = fmtTimeUtc(closeTs);
  const cmp = (rule.cmp ?? "gte") as CmpName;
  switch (kind) {
    case "pyth_price":
      return (
        `YES if the ${feedName(rule)} price is ${CMP_WORDS[cmp]} ${priceDisplay(rule)} in the first Pyth reading published at or after ${when}. ` +
        `The reading must be verified on-chain by the Pyth receiver program, published no later than ${rule.max_delay_secs} seconds ` +
        `after close, and have a confidence interval no wider than ${(Number(rule.max_conf_bps) / 100).toFixed(2)}% of the price. If several readings are ` +
        `posted, the one published earliest wins. If no acceptable reading is posted in time, the market settles ` +
        `INVALID and every YES and NO token redeems for half.`
      );
    case "token_supply":
      return `YES if the total supply of SPL mint ${rule.mint} is ${CMP_WORDS[cmp]} ${rule.threshold} (base units) when it is first read on-chain at or after ${when}. Anyone can post the reading; the first one is final.`;
    case "token_balance":
      return `YES if SPL token account ${rule.account} holds ${CMP_WORDS[cmp]} ${rule.threshold} (base units) when it is first read on-chain at or after ${when}. Anyone can post the reading; the first one is final.`;
    case "question":
      return `"${rule.text}" Source named by the creator: ${rule.source}. After ${when}, anyone may propose an outcome with a bond of ${rule.proposal_bond} base units. Anyone may dispute by doubling the bond; after two disputes the outcome goes to a staked commit–reveal vote in which INVALID is also a choice.`;
  }
}

/** The market as a plain question, for headings: "Will SOL/USD be at or above $80.00 on 5 Dec 2026, 21:00 UTC?" */
export function headline(m: Pick<MarketView, "rule_kind" | "rule" | "close_ts">): string {
  const r = m.rule;
  const cmp = (r.cmp ?? "gte") as CmpName;
  const when = shortWhen(m.close_ts);
  switch (m.rule_kind) {
    case "pyth_price": {
      const name = feedName(r);
      const usd = name.endsWith("/USD") ? "$" : "";
      return `Will ${name} be ${CMP_WORDS[cmp]} ${usd}${priceDisplay(r)} on ${when}?`;
    }
    case "token_balance": {
      const who = `token account ${shortAddr(String(r.account))}`;
      return `Will ${who} hold ${CMP_HOLD[cmp]} ${tokenAmount(r, Number(r.threshold))} on ${when}?`;
    }
    case "token_supply": {
      const who = `token ${shortAddr(String(r.mint))}`;
      return `Will the supply of ${who} be ${CMP_HOLD[cmp]} ${tokenAmount(r, Number(r.threshold))} on ${when}?`;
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
  question: "Question",
};

export function isCollateral(mint: string): boolean {
  return !!config.collateralMint && config.collateralMint === mint;
}

/** Who and what decides the market, in a sentence. */
export function sourceLine(m: MarketView): string {
  switch (m.rule_kind) {
    case "pyth_price":
      return `The ${feedName(m.rule)} price from Pyth, verified on Solana by the Pyth receiver program.`;
    case "token_balance":
      return "The token account's balance, read straight from Solana at or after close.";
    case "token_supply":
      return "The token's total supply, read straight from Solana at or after close.";
    case "question":
      return `People with money at stake. The creator named ${m.rule.source ? `“${m.rule.source}”` : "no source"} as the place to check.`;
  }
}
