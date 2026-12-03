// The witness payoff on screen: the market page's backing line, the
// Witnesses page's table and phone cards, and the explainer's numbers.
import { createElement, ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it } from "vitest";
import { CASH_MINT } from "../lib/cash";
import { mockSource } from "../lib/mock";
import type { MarketView, WitnessBoardView, WitnessPayoffView, WitnessView } from "../lib/types";
import { EarnsAndRisks } from "../pages/Witnesses";
import { BackingLine, dollars, PayoffCards, PayoffTable, percent, PriceWitnessNote } from "./WitnessPayoff";

const NOW = Math.floor(Date.now() / 1000);
const DAY = 86_400;
const A = "0x" + "aa".repeat(20);
const B = "0x" + "bb".repeat(20);

function html(el: ReactElement): string {
  return renderToStaticMarkup(createElement(MemoryRouter, null, el)).replace(/<!-- -->/g, "");
}

function text(el: ReactElement): string {
  return html(el)
    .replace(/<[^>]+>/g, " ")
    .replace(/&#x27;/g, "'")
    .replace(/&amp;/g, "&")
    .replace(/\s+/g, " ")
    .replace(/ ([.,:;)])/g, "$1");
}

function witness(address: string, name: string, over: Partial<WitnessView> = {}): WitnessView {
  return {
    address,
    account: "Acct111111111111111111111111111111111111111",
    operator: "Op",
    name,
    endpoint: "https://w.example",
    stake: 2_000_000_000,
    registered_slot: 1,
    unbond_at_slot: 0,
    slashed: false,
    attestations: 3,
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
    paid_by_result: { holds: 9, does_not_hold: 2, malformed: 0, fetch_failed: 1 },
    markets_paid: 12,
    first_paid_ts: NOW - 50 * DAY,
    last_paid_ts: NOW - DAY,
    backing: { markets: 2, web_markets: 2, price_markets: 0, addresses: ["M1", "M2"], at_stake: [{ mint: CASH_MINT, decimals: 6, amount: 84_000_000 }] },
    registered_ts: NOW - 60 * DAY,
    ...over,
  };
}

const market = (over: Partial<MarketView> = {}) =>
  ({ address: "M1", rule_kind: "web_proof", rule: { witnesses: [A, B] }, status: "trading", collateral_mint: CASH_MINT, collateral_decimals: 6, vault_balance: 10_000_000_000, ...over }) as MarketView;

describe("formatting", () => {
  it("rounds dollars and percentages to what matters", () => {
    expect(dollars(0.75)).toBe("$0.75");
    expect(dollars(1880.4)).toBe("$1,880");
    expect(percent(0.0132)).toBe("1.3%");
    expect(percent(0.184)).toBe("18%");
    expect(percent(0.0004)).toBe("under 0.1%");
  });
});

describe("market page backing line", () => {
  const reg = [witness(A, "One", { stake: 3_000_000_000 }), witness(B, "Two", { stake: 1_000_000_000 })];

  it("states the stake, its dollar value, the quorum's share of the money, and links to the witnesses", () => {
    const m = market({ rule: { witnesses: [A, B], threshold: 2 } });
    const out = text(createElement(BackingLine, { m, registry: reg, solUsd: 150 }));
    expect(out).toContain("Backed by 2 witnesses with 4 SOL (≈ $600) staked. Both must sign to settle it; that stake is ≈ 6% of the money in it now.");
    expect(html(createElement(BackingLine, { m, registry: reg, solUsd: 150 }))).toContain('href="/witnesses"');
  });

  it("names the cheapest quorum when fewer than all must sign, and says when stake outweighs the market", () => {
    const four = [...reg, witness("0x" + "cc".repeat(20), "Three", { stake: 2_000_000_000 }), witness("0x" + "dd".repeat(20), "Four", { stake: 5_000_000_000 })];
    const m = market({ rule: { witnesses: four.map((w) => w.address), threshold: 3 }, vault_balance: 400_000_000 });
    const out = text(createElement(BackingLine, { m, registry: four, solUsd: 150 }));
    // Lowest three: 1 + 2 + 3 SOL = 6 SOL = $900 against $400.
    expect(out).toContain("Backed by 4 witnesses with 11 SOL (≈ $1,650) staked. The 3 needed to settle it hold at least 6 SOL (≈ $900), ≈ 2.3× the money in it now.");
  });

  it("drops the dollar parts without a SOL price, and counts witnesses no longer registered", () => {
    const out = text(createElement(BackingLine, { m: market({ rule: { witnesses: [A, B, "0x" + "cc".repeat(20)], threshold: 3 } }), registry: reg, solUsd: null }));
    expect(out).toContain("Backed by 2 witnesses with 4 SOL staked (1 of the 3 listed is no longer registered). All 3 must sign to settle it.");
    expect(out).not.toContain("$");
  });

  it("gives price markets a plain note and no stake figure", () => {
    expect(text(createElement(BackingLine, { m: market({ rule_kind: "pyth_price" }), registry: reg, solUsd: 150 }))).toBe("");
    const out = text(createElement(PriceWitnessNote, { m: market({ rule_kind: "pyth_price" }) }));
    expect(out).toContain("Its witnesses checked trading volume and the opening price before trading; Pyth's price decides the result.");
    expect(out).not.toMatch(/SOL|%/);
    expect(text(createElement(PriceWitnessNote, { m: market({ rule_kind: "pyth_price", opened: false }) }))).toContain("before trading starts");
  });
});

describe("witness registry", () => {
  const board = (earnings: WitnessBoardView["earnings"], ws: WitnessView[]): WitnessBoardView => ({ slot: 10, sol_usd: 150, earnings, witnesses: ws });

  it("shows stake, earnings, return, backing, lock-up and status per witness", () => {
    const b = board("events", [
      witness(A, "Northwind", { payoff: payoff() }),
      witness(B, "Lantern", { slashed: true, stake: 0, active: false, payoff: payoff({ backing: { markets: 0, web_markets: 0, price_markets: 0, addresses: [], at_stake: [] } }) }),
    ]);
    const out = text(createElement(PayoffTable, { board: b, ctx: { slot: 10, nowSecs: NOW } }));
    // 2 SOL at $150 = $300; $3 earned = 1% so far over 60 days ≈ 6.1% a year.
    expect(out).toContain("2 SOL ≈ $300");
    expect(out).toContain("$3.00 12 paid readings");
    expect(out).toContain("1% so far ≈ 6.1% a year");
    expect(out).toContain("2 markets $84.00 in them");
    expect(out).toContain("Earliest, if it unbonds today");
    expect(out).toContain("Active");
    expect(out).toContain("Slashed");
    expect(out).toContain("Stake taken");
    const cards = text(createElement(PayoffCards, { board: b, ctx: { slot: 10, nowSecs: NOW } }));
    expect(cards).toContain("Return on stake 1% so far ≈ 6.1% a year");
    expect(html(createElement(PayoffCards, { board: b, ctx: { slot: 10, nowSecs: NOW } })).match(/data-testid="witness-card"/g)).toHaveLength(2);
  });

  it("says earnings need the gateway when the source can't know them, never $0", () => {
    const b = board("none", [witness(A, "Northwind", { payoff: payoff({ earned: null, paid_readings: null, markets_paid: null, paid_by_result: null, registered_ts: null }) })]);
    const out = text(createElement(PayoffTable, { board: b, ctx: { slot: 10, nowSecs: NOW } }));
    expect(out).toContain("Needs the gateway");
    expect(out).not.toContain("$0.00");
    expect(out).toContain("2 markets");
  });

  it("holds back the yearly figure for a new witness", () => {
    const b = board("events", [witness(A, "New", { payoff: payoff({ registered_ts: NOW - 2 * DAY }) })]);
    expect(text(createElement(PayoffTable, { board: b, ctx: { slot: 10, nowSecs: NOW } }))).toContain("too soon to annualise");
  });
});

describe("earns and risks explainer", () => {
  it("gives the fee, the recent pace, the lock-up and the one slashable offence", () => {
    const out = text(createElement(EarnsAndRisks, { pace: { webMarkets: 12, priceMarkets: 3, meanListed: 4, meanFeeUsd: 0.25, perWitnessUsd: 3, days: 30 } }));
    expect(out).toContain("0.25 pUSDC per paid reading");
    expect(out).toContain("In the last 30 days, 12 web markets listed 4 witnesses each on average. A witness listed in all of them was paid $3.00.");
    expect(out).toContain("pay no fee (3 in the last 30 days)");
    expect(out).toContain("0.1 SOL minimum stake");
    expect(out).toContain("about 7 days later");
    expect(out).toContain("One thing costs the whole stake: signing two different readings of the same fetch");
    expect(out).toContain("A wrong reading on its own is not slashed today.");
    expect(out).toContain("delegation) is planned");
    expect(out).not.toMatch(/!/);
  });
});

describe("demo source", () => {
  it("gives every witness a full payoff and a SOL price", async () => {
    const b = await mockSource().witnessBoard();
    expect(b.earnings).toBe("demo");
    expect(b.sol_usd).toBeGreaterThan(0);
    expect(b.witnesses.length).toBeGreaterThan(0);
    for (const w of b.witnesses) {
      expect(w.payoff?.earned).not.toBeNull();
      expect(w.payoff?.registered_ts).toBeGreaterThan(0);
    }
    expect(b.witnesses.some((w) => (w.payoff?.backing.markets ?? 0) > 0)).toBe(true);
  });
});
