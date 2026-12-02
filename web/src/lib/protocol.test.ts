/**
 * Cross-checks the TypeScript ports against values computed by the Rust
 * program code (rust-vectors.json is printed by a small Rust program that
 * calls predicant::state::EventSpec::event_id, predicant::lmsr and
 * predicant::clearing directly; see web/README.md, "Test vectors").
 */
import { BorshCoder, Idl } from "@anchor-lang/core";
import BN from "bn.js";
import { PublicKey } from "@solana/web3.js";
import { describe, expect, it } from "vitest";
import idl from "../idl/predicant.json";
import { findMask, quote, sharesForBudget, PendingOrder } from "./clearing";
import { SIDE } from "./constants";
import { bytesToHex, encodeEventSpec, eventIdHex, EventSpec, hexToBytes, voteCommitment } from "./eventspec";
import { cost, opening, priceYes, split, stateFromPrice, worstCaseLoss } from "./lmsr";
import { batchPda, bondPda, marketPda, votePda, yesMintPda } from "./pda";
import v from "./rust-vectors.json";

const SOL_FEED = "ef0d8b6fda2ceba41da15d4095d1da392a0d2f8ed0c6c7bc0f4cfac8c280b56d";
const CREATOR = new PublicKey("9WzDXwBbmkg8ZTbNMqUxvQRAyrZzDsGYdLVL9zYtAWWM");

const specs: Record<string, EventSpec> = {
  pyth: { version: 1, closeTs: 1_796_000_000, rule: { kind: "pyth_price", feedId: SOL_FEED, cmp: "gte", threshold: 8_000_000_000n, expo: -8, maxConfBps: 100, maxDelaySecs: 60 } },
  pyth_lt: { version: 1, closeTs: 1_765_000_123, rule: { kind: "pyth_price", feedId: SOL_FEED, cmp: "lt", threshold: -123n, expo: -2, maxConfBps: 250, maxDelaySecs: 3600 } },
  supply: { version: 1, closeTs: 1_800_000_000, rule: { kind: "token_supply", mint: "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU", cmp: "gt", threshold: 1_000_000_000_000n } },
  balance: { version: 1, closeTs: 1_797_000_000, rule: { kind: "token_balance", account: "7UVimffxr9ow1uXYxsr4LHAcV58mLzhmwaeKvJ1pjLiE", cmp: "gte", threshold: 10_000_000_000n } },
  question: {
    version: 1,
    closeTs: 1_798_000_000,
    rule: { kind: "question", text: "Will the Solana Foundation announce the hackathon winners before 2027-01-15?", source: "solana.org/news", proposalBond: 20_000_000n },
  },
  question_utf8: { version: 1, closeTs: 1_798_000_001, rule: { kind: "question", text: "Café ≥ 3 ☕?", source: "", proposalBond: 1n } },
};

describe("EventSpec borsh and event id", () => {
  for (const [name, spec] of Object.entries(specs)) {
    const want = (v.events as Record<string, { borsh: string; event_id: string }>)[name];
    it(`${name}: bytes and sha256 match Rust`, () => {
      expect(bytesToHex(encodeEventSpec(spec))).toBe(want.borsh);
      expect(eventIdHex(spec)).toBe(want.event_id);
    });
  }

  it("matches Anchor's borsh coder for the IDL's EventSpec type", () => {
    const coder = new BorshCoder(idl as unknown as Idl);
    const anchorBytes = coder.types.encode("EventSpec", {
      version: 1,
      // The raw IDL keeps the Rust names (Program converts them to camelCase).
      rule: { PythPrice: { feed_id: Array.from(hexToBytes(SOL_FEED)), cmp: { Gte: {} }, threshold: new BN(8_000_000_000), expo: -8, max_conf_bps: 100, max_delay_secs: 60 } },
      close_ts: new BN(1_796_000_000),
    });
    expect(bytesToHex(new Uint8Array(anchorBytes))).toBe(bytesToHex(encodeEventSpec(specs.pyth)));
  });

  it("refuses values that do not fit their field", () => {
    expect(() => encodeEventSpec({ ...specs.supply, rule: { kind: "token_supply", mint: CREATOR.toBase58(), cmp: "gt", threshold: -1n } })).toThrow();
  });
});

describe("PDAs", () => {
  it("derive the same addresses as the Rust SDK", () => {
    for (const name of Object.keys(specs)) {
      const want = (v.events as Record<string, { event_id: string; market: string; batch3: string; yes_mint: string; bond1: string; vote: string }>)[name];
      const market = marketPda(hexToBytes(want.event_id), CREATOR);
      expect(market.toBase58()).toBe(want.market);
      expect(batchPda(market, 3n).toBase58()).toBe(want.batch3);
      expect(yesMintPda(market).toBase58()).toBe(want.yes_mint);
      expect(bondPda(market, 1).toBase58()).toBe(want.bond1);
      expect(votePda(market, CREATOR).toBase58()).toBe(want.vote);
    }
  });

  it("vote commitment matches sha256(choice || salt || voter)", () => {
    expect(bytesToHex(voteCommitment(1, new Uint8Array(32).fill(7), CREATOR))).toBe(v.commitment);
  });
});

describe("LMSR", () => {
  it("cost and price match the fixed-point program", () => {
    for (const c of v.costs) {
      const s = { qYes: Number(c.q_yes), qNo: Number(c.q_no), b: c.b };
      expect(Math.abs(cost(s) - c.cost)).toBeLessThan(1e-3);
      expect(Math.abs(priceYes(s) - c.price_yes)).toBeLessThan(1e-9);
    }
  });

  it("opening offsets and subsidy match", () => {
    for (const o of v.openings) {
      const got = opening(o.b, o.bps);
      expect(Math.abs(got.qYes - Number(o.q_yes))).toBeLessThanOrEqual(1);
      expect(Math.abs(got.qNo - Number(o.q_no))).toBeLessThanOrEqual(1);
      expect(Math.abs(got.subsidy - o.subsidy)).toBeLessThanOrEqual(1);
      // and the subsidy covers the worst case
      expect(got.subsidy).toBeGreaterThanOrEqual(worstCaseLoss(o.b, o.bps / 10_000));
    }
  });

  it("the Shapley split matches", () => {
    for (const x of v.splits) {
      const s = { qYes: Number(x.q_yes), qNo: Number(x.q_no), b: x.b };
      const sp = split(s, Number(x.d_yes), Number(x.d_no));
      expect(Math.abs(sp.yes - x.yes)).toBeLessThan(1e-3);
      expect(Math.abs(sp.no - x.no)).toBeLessThan(1e-3);
      expect(Math.abs(sp.priceYesAfter - x.price_yes_after)).toBeLessThan(1e-9);
      expect(Math.abs(sp.midPriceYes - x.mid_price_yes)).toBeLessThan(1e-9);
    }
  });

  it("rebuilds an equivalent state from the price alone", () => {
    const s = { qYes: Number(v.state_6200.q_yes), qNo: 0, b: v.state_6200.b };
    const r = stateFromPrice(s.b, priceYes(s));
    expect(Math.abs(split(r, 10_000_000, 0).yes - split(s, 10_000_000, 0).yes)).toBeLessThan(1e-3);
  });
});

describe("batch quotes", () => {
  const state = { qYes: Number(v.state_6200.q_yes), qNo: Number(v.state_6200.q_no), b: v.state_6200.b };
  const pending: PendingOrder[] = [
    { side: SIDE.yes, isBuy: true, shares: 10_000_000n, limit: 9_000_000n },
    { side: SIDE.no, isBuy: true, shares: 4_000_000n, limit: 2_000_000n },
    { side: SIDE.yes, isBuy: false, shares: 2_000_000n, limit: 1_000_000n },
  ];

  for (const q of v.quotes) {
    for (const mode of ["alone", "with_pending"] as const) {
      it(`${q.is_buy ? "buy" : "sell"} ${q.side === 1 ? "YES" : "NO"} ${q.shares} (${mode}) matches`, () => {
        const want = q[mode] as { amount: number; fee: number; avg_price: number; price_yes_after: number; suggested_limit: number } | null;
        const got = quote(state, mode === "alone" ? [] : pending, v.state_6200.fee_bps, q.side === 1 ? "yes" : "no", q.is_buy ? "buy" : "sell", BigInt(q.shares), q.slippage_bps);
        expect(want).not.toBeNull();
        expect(got).not.toBeNull();
        // Floating point against I80F48: one base unit of rounding either way.
        expect(Math.abs(Number(got!.amount) - want!.amount)).toBeLessThanOrEqual(1);
        expect(Math.abs(Number(got!.fee) - want!.fee)).toBeLessThanOrEqual(1);
        expect(Math.abs(Number(got!.suggestedLimit) - want!.suggested_limit)).toBeLessThanOrEqual(2);
        expect(Math.abs(got!.priceYesAfter - want!.price_yes_after)).toBeLessThan(1e-9);
      });
    }
  }

  it("leaves out only the strictest order, as keepers do", () => {
    const orders: PendingOrder[] = [
      { side: SIDE.yes, isBuy: true, shares: 20_000_000n, limit: 20_000_000n },
      { side: SIDE.yes, isBuy: true, shares: 20_000_000n, limit: 9_000_000n },
      { side: SIDE.yes, isBuy: true, shares: 20_000_000n, limit: 20_000_000n },
    ];
    const { mask, clearing } = findMask({ qYes: 0, qNo: 0, b: 50_000_000 }, orders, 0);
    expect(mask).toBe(v.strict.mask);
    clearing.fills.forEach((f, i) => {
      expect(f.state === "filled" ? 1 : 2).toBe(v.strict.fills[i].state);
      expect(Math.abs(Number(f.amount) - v.strict.fills[i].amount)).toBeLessThanOrEqual(1);
    });
  });

  it("spends no more than the budget", () => {
    const q = sharesForBudget(state, pending, 100, "yes", 10_000_000n, 0)!;
    expect(q.amount + q.fee).toBeLessThanOrEqual(10_000_000n);
    const more = quote(state, pending, 100, "yes", "buy", q.shares + 2n, 0)!;
    expect(more.amount + more.fee).toBeGreaterThan(10_000_000n);
  });

  it("drops the fewest strictest orders per group, across groups, as the program does", () => {
    const mixed: PendingOrder[] = [
      { side: SIDE.yes, isBuy: true, shares: 30_000_000n, limit: 30_000_000n },
      { side: SIDE.yes, isBuy: true, shares: 30_000_000n, limit: 8_000_000n },
      { side: SIDE.no, isBuy: false, shares: 10_000_000n, limit: 9_000_000n },
      { side: SIDE.yes, isBuy: true, shares: 25_000_000n, limit: 9_000_000n },
      { side: SIDE.no, isBuy: true, shares: 12_000_000n, limit: 12_000_000n },
      { side: SIDE.no, isBuy: false, shares: 5_000_000n, limit: 0n },
    ];
    const { mask, clearing } = findMask(state, mixed, 100);
    expect(mask).toBe(v.mixed.mask);
    clearing.fills.forEach((f, i) => {
      expect(f.state === "filled" ? 1 : 2).toBe(v.mixed.fills[i].state);
      expect(Math.abs(Number(f.amount) - v.mixed.fills[i].amount)).toBeLessThanOrEqual(1);
      expect(Math.abs(Number(f.fee) - v.mixed.fills[i].fee)).toBeLessThanOrEqual(1);
    });
  });

  it("budget buys leave slippage headroom and use the whole budget as the limit", () => {
    const pendings = [[], pending, pending];
    v.budgets.forEach((b, i) => {
      const q = sharesForBudget(state, pendings[i], 100, b.side === 1 ? "yes" : "no", BigInt(b.budget), b.slippage_bps)!;
      expect(q.suggestedLimit).toBe(BigInt(b.budget));
      // Same size as the Rust bisection, to within a millionth.
      expect(Math.abs(Number(q.shares) - b.shares) / b.shares).toBeLessThan(1e-6);
      expect(Number(q.amount + q.fee)).toBeLessThanOrEqual(Math.floor((b.budget * 10_000) / (10_000 + b.slippage_bps)));
    });
  });

  it("returns no quote when the open batch already holds 32 orders", () => {
    const one: PendingOrder = { side: SIDE.yes, isBuy: true, shares: 1_000_000n, limit: 1_000_000n };
    expect(quote(state, Array(31).fill(one), 100, "yes", "buy", 1_000_000n, 0) !== null).toBe(v.quote_31_pending_ok);
    expect(quote(state, Array(32).fill(one), 100, "yes", "buy", 1_000_000n, 0)).toBeNull();
  });
});
