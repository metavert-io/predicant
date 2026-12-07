/**
 * Check a market before trading it.
 *
 * With `verify_market` (when the server lists it) the gateway recomputes, from
 * chain data, that the market's typed rule hashes to its event id, that the
 * market's address derives from it, that Predicant's program owns it, what its
 * collateral is and what settles it. The same check runs without any gateway:
 * `predicant verify <market> --json` reads the chain directly.
 *
 * Without it, the agent falls back to `describe_market` and checks what it can
 * see: status, retirement, warnings computed by code, the collateral. That is a
 * weaker check (it trusts the gateway's view), and the report says so.
 */
import type { Mcp } from "./mcp.ts";
import { facts, type MarketFacts } from "./market.ts";

export interface Check {
  name: string;
  ok: boolean;
  detail?: string;
}

export interface Verification {
  market: string;
  /** Every check passed. */
  passed: boolean;
  /** Checked by verify_market (recomputed from chain data), not only read from the gateway's view. */
  independent: boolean;
  method: "verify_market" | "describe_market";
  checks: Check[];
  /** The market's trust assumption in one deterministic sentence (verify_market only). */
  trust: string | null;
  /** Settlement kind as verified (verify_market only). */
  settlement_kind: string | null;
  /** The market's authoritative fields as the gateway describes it now. */
  facts: MarketFacts | null;
}

export interface VerifyOptions {
  /** The collateral the agent trades in (pUSDC on devnet). */
  collateralMint: string;
}

export async function hasVerifyTool(mcp: Mcp): Promise<boolean> {
  return (await mcp.tools()).includes("verify_market");
}

export async function verifyMarket(mcp: Mcp, address: string, useVerifyTool: boolean, opts: VerifyOptions): Promise<Verification> {
  const described = await mcp.call<{ market: any }>("describe_market", { market: address });
  const f = described?.market ? facts(described.market) : null;
  const local = f ? localChecks(f, address, opts) : [{ name: "described", ok: false, detail: "the gateway returned no market" }];

  if (useVerifyTool) {
    const v = await mcp.call<any>("verify_market", { market: address });
    const checks: Check[] = (v?.checks ?? []).map((c: any) => ({ name: String(c.name), ok: c.ok === true, detail: c.detail ? String(c.detail).slice(0, 200) : undefined }));
    checks.push({ name: "verified", ok: v?.verified === true && v?.market === address, detail: v?.verified === true ? undefined : "verify_market did not verify this market" });
    // Verification says what the market is; trading still needs it open, unretired and in our collateral.
    checks.push(...local);
    return {
      market: address,
      passed: checks.every((c) => c.ok),
      independent: true,
      method: "verify_market",
      checks,
      trust: typeof v?.settlement?.trust === "string" ? v.settlement.trust.slice(0, 300) : null,
      settlement_kind: typeof v?.settlement?.kind === "string" ? v.settlement.kind : null,
      facts: f,
    };
  }
  return { market: address, passed: local.every((c) => c.ok), independent: false, method: "describe_market", checks: local, trust: null, settlement_kind: f?.rule_kind ?? null, facts: f };
}

/** What the agent checks itself from authoritative fields. */
export function localChecks(f: MarketFacts, address: string, opts: VerifyOptions): Check[] {
  const serious = f.warnings.filter((w) => w.severity === "serious").map((w) => w.code);
  return [
    { name: "same_market", ok: f.address === address, detail: f.address === address ? undefined : `the gateway described ${f.address}` },
    { name: "trading", ok: f.status === "trading" && !f.retired, detail: f.status === "trading" && !f.retired ? undefined : `status ${f.status}${f.retired ? ", retired" : ""}` },
    { name: "no_serious_warnings", ok: serious.length === 0, detail: serious.length ? serious.join(", ") : undefined },
    { name: "our_collateral", ok: f.collateral_mint === opts.collateralMint, detail: f.collateral_mint === opts.collateralMint ? undefined : `collateral ${f.collateral_mint}` },
  ];
}
