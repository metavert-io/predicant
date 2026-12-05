// GET /v1/faucet/log: the devnet faucet's claims and refusals (crates/predicant-gateway/src/faucet_log.rs;
// docs/API.md "The faucet's log"). `FaucetLogRaw` is the gateway's shape (checked against its snapshot in
// contract.test.ts); `normalizeFaucetLog` reads any answer, an older gateway's or a broken one, into it.
import { isObj, num, numOr, Runway, str } from "./health";

export type RefusalReason = "hourly_limit" | "wallet_limit" | "cluster" | "faucet_empty";
export const REASONS: RefusalReason[] = ["faucet_empty", "hourly_limit", "wallet_limit", "cluster"];

export interface FaucetTotals {
  claims: number;
  /** Distinct wallets. */
  wallets: number;
  /** pUSDC in base units (6 decimals). */
  pusdc: number;
  sol_lamports: number;
  claims_with_sol: number;
  refused: Record<RefusalReason, number>;
  refused_total: number;
  ours: { claims: number; wallets: number; pusdc: number; sol_lamports: number };
  /** Our wallets' share of the pUSDC; null when none was handed out. */
  ours_share: number | null;
}

export interface FaucetClaim {
  ts: number;
  wallet: string;
  pusdc: number;
  sol_lamports: number;
  signatures: string[];
  ours: boolean;
}

export interface FaucetLogRaw {
  now: number;
  enabled: boolean;
  /** The log was read back from the database (else it covers the time since the gateway started). */
  stored: boolean;
  covers_from: number;
  keep_days: number;
  wallet: { address: string; sol: number | null; lamports: number | null; low_sol: number; runway: Runway | null } | null;
  issues: Array<{ level: "critical" | "warning"; kind: string; text: string }>;
  totals: { "24h": FaucetTotals; "7d": FaucetTotals };
  claims: FaucetClaim[];
  more: boolean;
  refusals: Array<{ ts: number; reason: RefusalReason; count: number }>;
}

export type FaucetLog = FaucetLogRaw;
export type OursFilter = "" | "true" | "false";

type Obj = Record<string, unknown>;
const obj = (v: unknown): Obj => (isObj(v) ? v : {});
const arr = (v: unknown): unknown[] => (Array.isArray(v) ? v : []);
const reason = (v: unknown): RefusalReason | null => (REASONS.includes(v as RefusalReason) ? (v as RefusalReason) : null);

function totals(v: unknown): FaucetTotals {
  const t = obj(v);
  const r = obj(t.refused);
  const o = obj(t.ours);
  return {
    claims: num(t.claims),
    wallets: num(t.wallets),
    pusdc: num(t.pusdc),
    sol_lamports: num(t.sol_lamports),
    claims_with_sol: num(t.claims_with_sol),
    refused: { hourly_limit: num(r.hourly_limit), wallet_limit: num(r.wallet_limit), cluster: num(r.cluster), faucet_empty: num(r.faucet_empty) },
    refused_total: num(t.refused_total),
    ours: { claims: num(o.claims), wallets: num(o.wallets), pusdc: num(o.pusdc), sol_lamports: num(o.sol_lamports) },
    ours_share: numOr(t.ours_share),
  };
}

export function normalizeFaucetLog(raw: unknown): FaucetLog {
  const v = obj(raw);
  const now = num(v.now, Math.floor(Date.now() / 1000));
  const w = isObj(v.wallet) ? v.wallet : null;
  const rw = w && isObj(w.runway) ? w.runway : null;
  const t = obj(v.totals);
  return {
    now,
    enabled: v.enabled !== false,
    stored: v.stored === true,
    covers_from: num(v.covers_from, now - 30 * 86_400),
    keep_days: num(v.keep_days, 30),
    wallet: w
      ? {
          address: str(w.address),
          sol: numOr(w.sol),
          lamports: numOr(w.lamports),
          low_sol: num(w.low_sol, 0.5),
          runway: rw ? { burn_sol_per_day: numOr(rw.burn_sol_per_day), days_left: numOr(rw.days_left), measured_hours: num(rw.measured_hours), topped_up_sol: num(rw.topped_up_sol) } : null,
        }
      : null,
    issues: arr(v.issues)
      .filter(isObj)
      .map((i) => ({ level: i.level === "critical" ? ("critical" as const) : ("warning" as const), kind: str(i.kind), text: str(i.text) }))
      .filter((i) => i.text),
    totals: { "24h": totals(t["24h"]), "7d": totals(t["7d"]) },
    claims: arr(v.claims)
      .filter(isObj)
      .map((c) => ({
        ts: num(c.ts),
        wallet: str(c.wallet),
        pusdc: num(c.pusdc),
        sol_lamports: num(c.sol_lamports),
        signatures: arr(c.signatures).filter((s): s is string => typeof s === "string" && s.length > 0),
        ours: c.ours === true,
      }))
      .filter((c) => c.wallet),
    more: v.more === true,
    refusals: arr(v.refusals)
      .filter(isObj)
      .flatMap((r) => {
        const why = reason(r.reason);
        return why ? [{ ts: num(r.ts), reason: why, count: num(r.count, 1) }] : [];
      }),
  };
}

export const REASON_WORDS: Record<RefusalReason, string> = {
  faucet_empty: "The faucet wallet couldn't pay",
  hourly_limit: "Hourly allowance used up",
  wallet_limit: "Wallet claimed within the hour",
  cluster: "Not on devnet",
};
