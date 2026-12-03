// What an INVALID market pays (program: invalid.rs; SDK: view::invalid_json and
// render::invalid_text). Each YES token pays the market's own YES price averaged
// over time up to the end of trading, each NO token the rest. Markets opened
// before that rule, and retired question markets, pay half.

import type { InvalidTerms, MarketStatus, Outcome, RuleKind } from "./types";

export const PPM = 1_000_000;
export const HALF_PPM = 500_000;

/** The parts of a decoded market account these terms depend on. */
export interface InvalidInputs {
  status: MarketStatus;
  outcome: Outcome;
  rule_kind: RuleKind;
  price_avg_ppm: number;
  price_avg_ts: number;
  invalid_yes_ppm: number;
}

/** Mirrors view::invalid_json. */
export function invalidTerms(m: InvalidInputs): InvalidTerms {
  const half = m.price_avg_ts === 0 || m.rule_kind === "question";
  const settledInvalid = m.status === "settled" && m.outcome === "invalid";
  const yesPpm = m.price_avg_ts === 0 ? HALF_PPM : Math.min(m.invalid_yes_ppm, PPM);
  const yesPays = settledInvalid ? yesPpm / PPM : half ? 0.5 : null;
  return {
    terms: half ? "half" : "closing_average",
    price_avg: m.price_avg_ts === 0 ? null : m.price_avg_ppm / PPM,
    price_avg_ts: m.price_avg_ts === 0 ? null : m.price_avg_ts,
    yes_pays: yesPays,
    no_pays: yesPays == null ? null : 1 - yesPays,
    text: invalidText(m),
  };
}

/** Mirrors render::invalid_text. */
export function invalidText(m: InvalidInputs): string {
  if (m.status === "settled" && m.outcome === "invalid") {
    const y = (m.price_avg_ts === 0 ? HALF_PPM : Math.min(m.invalid_yes_ppm, PPM)) / PPM;
    return `It settled INVALID: each YES token redeems for ${y.toFixed(4)} and each NO token for ${(1 - y).toFixed(4)}.`;
  }
  if (m.price_avg_ts === 0 || m.rule_kind === "question") {
    return "If it settles INVALID, every YES and NO token redeems for half.";
  }
  return (
    "If it settles INVALID, nobody wins: each YES token redeems for the market's own YES price averaged over the " +
    "hours before trading ended (a price has to hold for about an hour to count fully), and each NO token for the " +
    `rest. The average so far is ${(m.price_avg_ppm / PPM).toFixed(4)}.`
  );
}

/** What redeeming `yes` and `no` token units pays after INVALID (program: invalid::payout), rounded down. */
export function invalidPayout(yes: number, no: number, yesPays: number | null | undefined): number {
  const p = BigInt(Math.round(Math.min(Math.max(yesPays ?? 0.5, 0), 1) * PPM));
  const v = (BigInt(Math.trunc(yes)) * p + BigInt(Math.trunc(no)) * (BigInt(PPM) - p)) / BigInt(PPM);
  return Number(v);
}

/** A short clause for "Anyone can settle the market INVALID: …". */
export function invalidPaysWords(m: { invalid?: InvalidTerms }): string {
  return m.invalid?.terms === "closing_average"
    ? "nobody wins, and each YES token pays the market's averaged closing price (each NO token the rest)"
    : "every token pays half";
}

/** For a market settled INVALID: what each token pays ("each YES token pays 0.62 and each NO token 0.38"). */
export function settledInvalidWords(m: { invalid?: InvalidTerms }): string {
  const y = m.invalid?.yes_pays;
  if (y == null || m.invalid?.terms === "half") return "every token pays half";
  return `each YES token pays ${y.toFixed(2)} and each NO token ${(1 - y).toFixed(2)}`;
}

/** What a settled market pays for these holdings (YES, NO or INVALID). */
export function redeemable(m: { status: MarketStatus; outcome: Outcome; invalid?: InvalidTerms }, yes: number, no: number): number {
  if (m.status !== "settled") return 0;
  if (m.outcome === "yes") return yes;
  if (m.outcome === "no") return no;
  if (m.outcome === "invalid") return invalidPayout(yes, no, m.invalid?.yes_pays ?? 0.5);
  return 0;
}
