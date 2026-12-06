import { describe, expect, it } from "vitest";
import { mockSource } from "./mock";
import { hiddenReason, hideUnlisted } from "./listing";

describe("retired market kinds", () => {
  it("leaves token-balance markets out of every list but still opens them by address", async () => {
    const raw = mockSource();
    const all = (await raw.listMarkets({})).markets;
    const balance = all.find((m) => m.rule_kind === "token_balance");
    expect(balance, "the demo data has a token-balance market to hide").toBeTruthy();

    const src = hideUnlisted(raw);
    const shown = (await src.listMarkets({})).markets;
    expect(shown.some((m) => m.rule_kind === "token_balance")).toBe(false);
    expect(shown.length).toBe(all.filter((m) => hiddenReason(m) === null).length);
    expect(all.filter((m) => hiddenReason(m) === "retired").length).toBeGreaterThan(0);
    expect((await src.getMarket(balance!.address)).market.address).toBe(balance!.address);
  });
});
