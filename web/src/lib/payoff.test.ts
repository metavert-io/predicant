import { describe, expect, it } from "vitest";
import { CASH_MINT } from "./cash";
import { slotsToSeconds } from "./format";
import {
  cashValue,
  listingPace,
  lockedUntil,
  marketBacking,
  MIN_AGE_TO_ANNUALISE_SECS,
  payoffsFromAccounts,
  ratioWords,
  summarise,
  UNBOND_SLOTS,
  witnessAge,
} from "./payoff";
import type { MarketView, WitnessPayoffView, WitnessView } from "./types";

const NOW = 1_800_000_000;
const DAY = 86_400;
const A = "0x" + "aa".repeat(20);
const B = "0x" + "bb".repeat(20);
const C = "0x" + "cc".repeat(20);

function witness(address: string, over: Partial<WitnessView> = {}): WitnessView {
  return {
    address,
    account: "Acct",
    operator: "Op",
    name: "w",
    endpoint: "https://w.example",
    stake: 2_000_000_000,
    registered_slot: 1_000,
    unbond_at_slot: 0,
    slashed: false,
    attestations: 0,
    last_attested_slot: 0,
    active: true,
    obligations_until: 0,
    ...over,
  };
}

function payoff(over: Partial<WitnessPayoffView> = {}): WitnessPayoffView {
  return {
    earned: [{ mint: CASH_MINT, decimals: 6, amount: 3_000_000 }],
    paid_readings: 12,
    paid_by_result: null,
    markets_paid: 12,
    first_paid_ts: null,
    last_paid_ts: null,
    backing: { markets: 0, web_markets: 0, price_markets: 0, addresses: [], at_stake: [] },
    registered_ts: NOW - 60 * DAY,
    ...over,
  };
}

function market(address: string, over: Partial<MarketView> = {}): MarketView {
  return {
    address,
    rule_kind: "web_proof",
    rule: { witnesses: [A, B] },
    status: "trading",
    collateral_mint: CASH_MINT,
    collateral_decimals: 6,
    vault_balance: 50_000_000,
    witness_fee: 250_000,
    created_ts: NOW - DAY,
    ...over,
  } as MarketView;
}

describe("witness payoff maths", () => {
  it("values only the app's dollar and keeps unknown as unknown", () => {
    expect(cashValue(null)).toBeNull();
    expect(cashValue([])).toEqual({ usd: 0, otherTokens: 0 });
    expect(cashValue([{ mint: CASH_MINT, decimals: 6, amount: 1_250_000 }, { mint: "Other", decimals: 9, amount: 5 }, { mint: null, decimals: 0, amount: 1 }])).toEqual({ usd: 1.25, otherTokens: 2 });
  });

  it("dates a witness by its registration time, else estimates from slots", () => {
    expect(witnessAge(witness(A, { payoff: payoff({ registered_ts: NOW - 10 * DAY }) }), 5_000, NOW)).toEqual({ secs: 10 * DAY, estimated: false });
    const est = witnessAge(witness(A, { registered_slot: 1_000 }), 1_000 + 100_000, NOW)!;
    expect(est.estimated).toBe(true);
    expect(est.secs).toBeCloseTo(slotsToSeconds(100_000));
    expect(witnessAge(witness(A), 0, NOW)).toBeNull();
  });

  it("locks an active stake for the unbond period or its obligations, whichever is later", () => {
    const unbond = slotsToSeconds(UNBOND_SLOTS);
    expect(lockedUntil(witness(A), 100, NOW)).toBe(NOW + unbond);
    expect(lockedUntil(witness(A, { obligations_until: NOW + 40 * DAY }), 100, NOW)).toBe(NOW + 40 * DAY);
    // Unbonding: at its unbond slot, not before its markets are done.
    expect(lockedUntil(witness(A, { unbond_at_slot: 1_100 }), 100, NOW)).toBe(NOW + slotsToSeconds(1_000));
    expect(lockedUntil(witness(A, { unbond_at_slot: 1_100, obligations_until: NOW + 5 * DAY }), 100, NOW)).toBe(NOW + 5 * DAY);
    expect(lockedUntil(witness(A, { slashed: true }), 100, NOW)).toBeNull();
  });

  it("works out return on stake and annualises only after a week", () => {
    // 2 SOL at $150 = $300 staked; $3 earned = 1% in 60 days.
    const s = summarise(witness(A, { payoff: payoff() }), { slot: 0, nowSecs: NOW, solUsd: 150 });
    expect(s.stakeUsd).toBe(300);
    expect(s.earnedUsd).toBe(3);
    expect(s.returnOnStake).toBeCloseTo(0.01);
    expect(s.annualised).toBeCloseTo(0.01 * (365 / 60));
    expect(s.state).toBe("active");

    const young = summarise(witness(A, { payoff: payoff({ registered_ts: NOW - MIN_AGE_TO_ANNUALISE_SECS + 60 }) }), { slot: 0, nowSecs: NOW, solUsd: 150 });
    expect(young.returnOnStake).toBeCloseTo(0.01);
    expect(young.annualised).toBeNull();

    // No SOL price: no dollar stake, no return; unknown earnings stay null.
    expect(summarise(witness(A, { payoff: payoff() }), { slot: 0, nowSecs: NOW, solUsd: null }).returnOnStake).toBeNull();
    const unknown = summarise(witness(A, { payoff: payoff({ earned: null, paid_readings: null }) }), { slot: 0, nowSecs: NOW, solUsd: 150 });
    expect(unknown.earnedUsd).toBeNull();
    expect(unknown.paidReadings).toBeNull();
    expect(unknown.returnOnStake).toBeNull();
    expect(summarise(witness(A, { slashed: true, stake: 0 }), { slot: 0, nowSecs: NOW, solUsd: 150 }).state).toBe("slashed");
  });

  it("builds payoffs from accounts: backing from unsettled markets, one fee per receipt", () => {
    const markets = [
      market("M1"),
      market("M2", { status: "settled", vault_balance: 1_000_000 }),
      market("M3", { rule_kind: "pyth_price", rule: { witnesses: [A.toUpperCase().replace("0X", "0x")] }, vault_balance: 10_000_000, witness_fee: 0 }),
    ];
    const ws = [witness(A), witness(B), witness(C)];
    const withReceipts = payoffsFromAccounts(ws, markets, new Map([["M2", new Set([A, B])], ["M1", new Set([A])]]));
    const a = withReceipts.get(A)!;
    expect(a.backing).toMatchObject({ markets: 2, web_markets: 1, price_markets: 1 });
    expect(a.backing.at_stake).toEqual([{ mint: CASH_MINT, decimals: 6, amount: 50_000_000 }]); // the web market only
    expect(a.earned).toEqual([{ mint: CASH_MINT, decimals: 6, amount: 500_000 }]);
    expect([a.paid_readings, a.markets_paid, a.first_paid_ts, a.paid_by_result]).toEqual([2, 2, null, null]);
    expect(withReceipts.get(B)!.paid_readings).toBe(1);
    expect(withReceipts.get(C)!.backing.markets).toBe(0);
    expect(withReceipts.get(C)!.earned).toEqual([]);

    // Receipts unreadable: earnings unknown, not zero; backing still known.
    const without = payoffsFromAccounts(ws, markets, null).get(A)!;
    expect(without.earned).toBeNull();
    expect(without.paid_readings).toBeNull();
    expect(without.backing.markets).toBe(2);
  });

  it("measures a web market's witness stake, and its cheapest quorum's, against the money in it", () => {
    const reg = [witness(A, { stake: 4_000_000_000 }), witness(B, { stake: 1_000_000_000 })];
    // 3 listed (C isn't registered), 2 must sign: the cheapest quorum is C (0) + B (1 SOL).
    const b = marketBacking(market("M", { rule: { witnesses: [A, B, C], threshold: 2 }, vault_balance: 5_000_000_000 }), reg, 150)!;
    expect(b).toMatchObject({ listed: 3, registered: 2, threshold: 2, stakeSol: 5, stakeUsd: 750, quorumSol: 1, quorumUsd: 150, moneyUsd: 5_000 });
    expect(b.ratio).toBeCloseTo(0.03);
    expect(ratioWords(b.ratio!)).toBe("≈ 3% of the money in it now");
    // A slashed witness's stake counts as nothing.
    const slashed = marketBacking(market("M", { rule: { witnesses: [A, B], threshold: 2 } }), [reg[0], witness(B, { stake: 1_000_000_000, slashed: true })], 150)!;
    expect([slashed.stakeSol, slashed.quorumSol]).toEqual([4, 4]);
    expect(ratioWords(0.004)).toBe("≈ under 1% of the money in it now");
    expect(ratioWords(1)).toBe("≈ the money in it now");
    expect(ratioWords(2.54, "what this market can hold")).toBe("≈ 2.5× what this market can hold");
    // A market opened with a stake cap: the quorum's stake against what it can hold, not what it holds.
    const capped = marketBacking(
      market("M", { rule: { witnesses: [A, B, C], threshold: 2 }, vault_balance: 5_000_000_000, stake_cap: { multiple: 20, quorum_stake_lamports: 1_000_000_000, cap: 3_000_000_000, text: null } }),
      reg,
      150,
    )!;
    expect(capped).toMatchObject({ moneyUsd: 5_000, capUsd: 3_000 });
    expect(capped.ratio).toBeCloseTo(0.05);
    // Empty market or no price: no ratio. A market in another token: no dollar amount.
    expect(marketBacking(market("M", { vault_balance: 0 }), reg, 150)!.ratio).toBeNull();
    expect(marketBacking(market("M"), reg, null)!.ratio).toBeNull();
    expect(marketBacking(market("M", { collateral_mint: "Other" }), reg, 150)!.moneyUsd).toBeNull();
    // Only web markets: a price market's witnesses don't decide its result.
    expect(marketBacking(market("M", { rule_kind: "pyth_price" }), reg, 150)).toBeNull();
    expect(marketBacking(market("M", { rule_kind: "token_supply", rule: {} }), reg, 150)).toBeNull();
  });

  it("counts how often markets list witnesses lately", () => {
    const p = listingPace(
      [
        market("W1", { rule: { witnesses: [A, B, C] } }),
        market("W2", { witness_fee: 500_000 }),
        market("Old", { created_ts: NOW - 40 * DAY }),
        market("P1", { rule_kind: "pyth_price" }),
      ],
      NOW,
    );
    expect(p).toMatchObject({ webMarkets: 2, priceMarkets: 1, meanListed: 2.5, days: 30 });
    expect(p.meanFeeUsd).toBeCloseTo(0.375);
    expect(p.perWitnessUsd).toBeCloseTo(0.75);
    expect(listingPace([], NOW).meanFeeUsd).toBe(0.25);
  });
});
