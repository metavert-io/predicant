import { describe, expect, it } from "vitest";
import { CASH, CASH_MINT, collateralUnit } from "./cash";

describe("naming a market's collateral", () => {
  it("names the app's own dollar", () => {
    expect(collateralUnit(CASH_MINT)).toEqual({ isCash: true, unit: CASH });
  });

  it("never calls another token pUSDC or USDC", () => {
    const other = "So11111111111111111111111111111111111111112";
    const u = collateralUnit(other);
    expect(u.isCash).toBe(false);
    expect(u.unit).not.toMatch(/USDC/);
    expect(u.unit).toBe("So11…1112 tokens");
  });
});
