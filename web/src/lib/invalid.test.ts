import { describe, expect, it } from "vitest";
import { invalidPayout, invalidPaysWords, invalidTerms, redeemable } from "./invalid";

const base = { status: "trading" as const, outcome: "none" as const, rule_kind: "pyth_price" as const };

describe("INVALID terms", () => {
  it("pays the averaged closing price, rounded down like the program", () => {
    expect(invalidPayout(1_000_000, 0, 0.8)).toBe(800_000);
    expect(invalidPayout(0, 1_000_000, 0.8)).toBe(200_000);
    expect(invalidPayout(3, 0, 0.5)).toBe(1);
    expect(invalidPayout(7, 5, 0.5)).toBe(6);
    // Past 2^53 the arithmetic stays exact.
    expect(invalidPayout(4e15, 4e15, 0.123457)).toBe(4e15);
  });

  it("describes markets under the new rule, old markets and settled ones", () => {
    const open = invalidTerms({ ...base, price_avg_ppm: 742_000, price_avg_ts: 1_800_000_000, invalid_yes_ppm: 0 });
    expect(open.terms).toBe("closing_average");
    expect(open.yes_pays).toBeNull();
    expect(open.text).toContain("The average so far is 0.7420.");
    const old = invalidTerms({ ...base, price_avg_ppm: 0, price_avg_ts: 0, invalid_yes_ppm: 0 });
    expect(old.terms).toBe("half");
    expect(old.yes_pays).toBe(0.5);
    expect(old.text).toBe("If it settles INVALID, every YES and NO token redeems for half.");
    const settled = invalidTerms({ ...base, status: "settled", outcome: "invalid", price_avg_ppm: 742_000, price_avg_ts: 1_800_000_000, invalid_yes_ppm: 743_210 });
    expect(settled.yes_pays).toBeCloseTo(0.74321, 9);
    expect(settled.text).toBe("It settled INVALID: each YES token redeems for 0.7432 and each NO token for 0.2568.");
    expect(redeemable({ status: "settled", outcome: "invalid", invalid: settled }, 1_000_000, 1_000_000)).toBe(1_000_000);
    expect(redeemable({ status: "settled", outcome: "invalid", invalid: settled }, 1_000_000, 0)).toBe(743_210);
    // Old gateways send no terms: half.
    expect(redeemable({ status: "settled", outcome: "invalid" }, 10, 0)).toBe(5);
    expect(invalidPaysWords({})).toBe("every token pays half");
    expect(invalidPaysWords({ invalid: open })).toContain("averaged closing price");
  });

  it("keeps retired question markets at half", () => {
    const q = invalidTerms({ ...base, rule_kind: "question", price_avg_ppm: 900_000, price_avg_ts: 5, invalid_yes_ppm: 0 });
    expect(q.terms).toBe("half");
  });
});
