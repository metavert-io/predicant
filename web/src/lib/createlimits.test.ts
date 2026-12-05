/**
 * What create_market accepts, checked against the program's own constants
 * (rust-vectors.json "price.create", printed from instructions/create_market.rs):
 * a price market made on the Create page once asked for a 60-second reading
 * window, below the program's 90, and every one failed with BadRule (6006).
 */
import { describe, expect, it } from "vitest";
import { PRICE_RULE_LIMITS } from "../components/PriceRulePicker";
import { FEEDS, MIN_BATCH_SLOTS, MIN_TRADING_SECS, PRE_CLOSE_HALT_SECS } from "./constants";
import type { PythRuleSpec } from "./eventspec";
import { DEFAULT_MAX_CONF_BPS, MIN_PRICE_DELAY_SECS, PRICE_READINGS, PRICE_SPACING_SECS, priceRuleProblem } from "./price";
import v from "./rust-vectors.json";
import { MAX_FEE_RATE_BPS, MIN_NO_WINDOW_SECS, MIN_PRICE_CHALLENGE_SLOTS, MIN_WEB_CHALLENGE_SLOTS } from "./webproof";

const c = v.price.create;
const sol = FEEDS.find((f) => f.symbol === "SOL/USD")!;
const W = ["0x" + "11".repeat(20), "0x" + "22".repeat(20), "0x" + "33".repeat(20), "0x" + "44".repeat(20)];

function rule(over: Partial<PythRuleSpec> = {}): PythRuleSpec {
  return {
    kind: "pyth_price",
    feedId: sol.feedIdHex,
    expo: sol.expo,
    mint: sol.mint,
    test: { type: "level", cmp: "gte", level: 200_00000000n },
    ...PRICE_RULE_LIMITS,
    witnesses: W,
    threshold: 3,
    ...over,
  };
}

describe("create_market's limits", () => {
  it("are the program's", () => {
    expect(MIN_PRICE_DELAY_SECS).toBe(c.min_price_delay_secs);
    expect([PRICE_SPACING_SECS, PRICE_READINGS]).toEqual([c.price_spacing_secs, c.price_readings]);
    expect([MIN_PRICE_CHALLENGE_SLOTS, MIN_WEB_CHALLENGE_SLOTS]).toEqual([c.min_price_challenge_slots, c.min_web_challenge_slots]);
    expect([MIN_BATCH_SLOTS, MAX_FEE_RATE_BPS, MIN_TRADING_SECS, MIN_NO_WINDOW_SECS, PRE_CLOSE_HALT_SECS]).toEqual([
      c.min_batch_slots,
      c.max_fee_rate_bps,
      c.min_trading_secs,
      c.min_no_window_secs,
      c.pre_close_halt_secs,
    ]);
  });

  it("are met by every price rule the Create page builds", () => {
    expect(PRICE_RULE_LIMITS.maxDelaySecs).toBeGreaterThanOrEqual(c.min_price_delay_secs);
    expect(PRICE_RULE_LIMITS.maxConfBps).toBe(DEFAULT_MAX_CONF_BPS);
    expect(priceRuleProblem(rule())).toBeNull();
    for (const test of [{ type: "move", bps: 500 }, { type: "move", bps: -500 }, { type: "range", low: 1n, high: 2n }] as const) expect(priceRuleProblem(rule({ test }))).toBeNull();
  });

  it("refuse what the program refuses, before anything is signed", () => {
    expect(priceRuleProblem(rule({ maxDelaySecs: 60 }))).toMatch(/at least 90 seconds/);
    expect(priceRuleProblem(rule({ maxDelaySecs: c.min_price_delay_secs - 1 }))).not.toBeNull();
    expect(priceRuleProblem(rule({ maxDelaySecs: 86_401 }))).not.toBeNull();
    expect(priceRuleProblem(rule({ maxConfBps: 0 }))).not.toBeNull();
    expect(priceRuleProblem(rule({ maxConfBps: 10_001 }))).not.toBeNull();
    expect(priceRuleProblem(rule({ mint: FEEDS.find((f) => f.mint !== sol.mint)!.mint }))).toMatch(/doesn't price/);
    expect(priceRuleProblem(rule({ test: { type: "move", bps: 0 } }))).not.toBeNull();
    expect(priceRuleProblem(rule({ test: { type: "move", bps: -10_000 } }))).not.toBeNull();
    expect(priceRuleProblem(rule({ test: { type: "range", low: 5n, high: 5n } }))).not.toBeNull();
    expect(priceRuleProblem(rule({ witnesses: [] }))).not.toBeNull();
    expect(priceRuleProblem(rule({ witnesses: [W[0], W[0].toUpperCase().replace("0X", "0x")], threshold: 2 }))).toMatch(/twice/);
    // 4 witnesses: 3 or 4 readings (n ≥ 3f + 1); 2 is too few.
    expect(priceRuleProblem(rule({ threshold: 2 }))).not.toBeNull();
    expect(priceRuleProblem(rule({ threshold: 4 }))).toBeNull();
  });
});
