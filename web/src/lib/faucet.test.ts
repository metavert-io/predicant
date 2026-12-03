import { describe, expect, it } from "vitest";
import { claimLabel, claimToast, solCovers, solOffer, solText } from "./faucet";
import { mockSource } from "./mock";
import type { FaucetStatus } from "./types";

const U = 1_000_000;
const base: FaucetStatus = { enabled: true, symbol: "pUSDC", mint: null, amount: 100 * U, every_secs: 3600, next_claim_at: null, now: 0 };
const sol = (available: boolean, received: boolean, note: string | null = null): FaucetStatus => ({ ...base, sol: { amount: 30_000_000, available, received, note } });

describe("the faucet's one-time SOL", () => {
  it("reads the four states", () => {
    expect(solOffer(null)).toEqual({ state: "none" });
    expect(solOffer(base)).toEqual({ state: "none" }); // an older gateway: no SOL field
    expect(solOffer(sol(true, false))).toEqual({ state: "available", lamports: 30_000_000 });
    expect(solOffer(sol(false, true))).toEqual({ state: "received", lamports: 30_000_000 });
    expect(solOffer(sol(false, false, " The SOL budget is spent for today. "))).toEqual({ state: "unavailable", note: "The SOL budget is spent for today." });
    expect(solOffer(sol(false, false, ""))).toEqual({ state: "unavailable", note: null });
  });

  it("puts the SOL on the button only while it's on offer", () => {
    expect(claimLabel(100 * U, solOffer(sol(true, false)))).toBe("Get 100 pUSDC + 0.03 SOL");
    expect(claimLabel(100 * U, solOffer(sol(false, true)))).toBe("Get 100 pUSDC");
    expect(claimLabel(100 * U, solOffer(sol(false, false, "no")))).toBe("Get 100 pUSDC");
    expect(claimLabel(100 * U, solOffer(base))).toBe("Get 100 pUSDC");
  });

  it("says what the SOL pays for, with the real costs", () => {
    expect(solText(30_000_000)).toBe("0.03");
    expect(solText(5_000)).toBe("0.000005");
    const t = solCovers(30_000_000);
    expect(t).toMatch(/^The 0\.03 SOL covers creating a market and placing orders on devnet/);
    expect(t).toContain("about 0.017 SOL of rent");
    expect(t).toContain("about 0.0063 SOL until its batch clears");
    expect(t).toContain("0.000005 SOL");
  });

  it("reports what a claim sent, and why no SOL came", () => {
    const offered = solOffer(sol(true, false));
    expect(claimToast({ signature: "s", sol_sent: 30_000_000, sol_note: null }, 100 * U, offered)).toEqual({ title: "100 pUSDC and 0.03 SOL sent", body: "Devnet only. Neither has any value." });
    expect(claimToast({ signature: "s", sol_sent: 0, sol_note: "The SOL budget is spent for today." }, 100 * U, offered)).toEqual({
      title: "100 pUSDC sent",
      body: "No SOL with it: The SOL budget is spent for today.",
    });
    expect(claimToast({ signature: "s", sol_sent: 0 }, 100 * U, offered).body).toMatch(/faucet\.solana\.com/);
    // An older gateway: no SOL fields at all.
    expect(claimToast({ signature: "s" }, 100 * U, { state: "none" })).toEqual({ title: "100 pUSDC sent", body: "Devnet only. It has no value." });
  });

  it("the demo source mimics the gateway: SOL with the first claim only", async () => {
    const m = mockSource();
    const owner = "Demo1111111111111111111111111111111111111111";
    expect((await m.faucetStatus(owner)).sol).toEqual({ amount: 30_000_000, available: true, received: false, note: null });
    const first = await m.faucet(owner);
    expect(first.sol_sent).toBe(30_000_000);
    const after = await m.faucetStatus(owner);
    expect(after.sol).toMatchObject({ available: false, received: true });
    expect(solOffer(after).state).toBe("received");
  });
});
