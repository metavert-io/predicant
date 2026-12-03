import { describe, expect, it } from "vitest";
import { fmtDollars, stakeCapText, stakeCapView } from "./render";

// The same cases as crates/predicant-sdk/src/render.rs (formats_dollars_and_sol).
describe("the stake cap's words", () => {
  it("formats dollars like the SDK", () => {
    expect(fmtDollars(5_097_450_000, 6)).toBe("$5,097.45");
    expect(fmtDollars(299_859_999, 6)).toBe("$299.85");
    expect(fmtDollars(1_000_000_000_000, 6)).toBe("$1,000,000.00");
    expect(fmtDollars(5, 0)).toBe("$5.00");
  });

  it("says what the market can hold and that it isn't insurance", () => {
    expect(stakeCapText(5_097_450_000, 1_700_000_000, 3, 6)).toBe(
      "This market can hold at most $5,097.45: 20× its witnesses' stake (the 3 least-staked who can settle it put up 1.7 SOL, valued when it opened). The stake makes a false result costly for them; it isn't insurance and doesn't repay traders.",
    );
  });

  it("is only for web markets opened with a cap", () => {
    expect(stakeCapView("pyth_price", {}, 5, 5, 6)).toBeNull();
    expect(stakeCapView("web_proof", { threshold: 3 }, 0, 0, 6)).toBeNull();
    expect(stakeCapView("web_proof", { threshold: 1 }, 299_850_000, 100_000_000, 6)?.cap).toBe(299_850_000);
  });
});
