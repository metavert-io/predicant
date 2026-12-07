/**
 * What the agent may decide from, and what it may not.
 *
 * A market view from the gateway mixes fields computed from the on-chain rule
 * (authoritative) with text a market's creator wrote or a model generated
 * (untrusted). `facts()` keeps only the first kind. The strategy, the checks and
 * the report all read `MarketFacts`; titles and descriptions never reach them.
 */

export type Severity = "info" | "caution" | "serious";

export interface PriceTest {
  type: "level" | "move" | "range" | string;
  cmp?: string;
  level?: string;
  bps?: number;
  low?: string;
  high?: string;
}

export interface MarketFacts {
  address: string;
  rule_kind: string;
  rule: { kind: string; feed_symbol?: string; feed_id?: string; expo?: number; test?: PriceTest; [k: string]: unknown };
  status: string;
  retired: boolean;
  close_ts: number;
  trading_end_ts: number;
  price_yes: number;
  open_price: number | null;
  collateral_mint: string;
  order_fee: number;
  fee_bps: number;
  warnings: { code: string; severity: Severity }[];
}

/** The authoritative fields of a gateway market view (MarketView in docs/API.md). */
export function facts(m: any): MarketFacts {
  return {
    address: String(m.address),
    rule_kind: String(m.rule_kind),
    // The typed rule as data. For web markets it holds a URL and a check, which are
    // creator-chosen strings: compared and displayed, never followed.
    rule: m.rule,
    status: String(m.status),
    retired: m.retired === true,
    close_ts: Number(m.close_ts),
    trading_end_ts: Number(m.trading_end_ts ?? m.close_ts),
    price_yes: Number(m.price_yes),
    open_price: m.open_price == null ? null : Number(m.open_price),
    collateral_mint: String(m.collateral_mint),
    order_fee: Number(m.order_fee ?? 0),
    fee_bps: Number(m.fee_bps ?? 0),
    // Warnings are computed by code from the rule and the witness registry; their
    // codes and levels count, their sentences are for people.
    warnings: (m.warnings ?? []).map((w: any) => ({ code: String(w.code), severity: w.severity as Severity })),
  };
}

/** Third-party text about a market, for display or a fenced LLM prompt only. */
export interface Untrusted {
  title: string;
  tags: string[];
}

export function untrusted(m: any): Untrusted {
  return { title: String(m.title ?? "").slice(0, 200), tags: Array.isArray(m.tags) ? m.tags.map(String).slice(0, 3) : [] };
}

/** An integer price in a Pyth exponent as a number ("4700000000000", -8 -> 47000). */
export function fromExpo(raw: string | number, expo: number): number {
  return Number(raw) * 10 ** expo;
}

const CMP: Record<string, string> = { gte: ">=", gt: ">", lte: "<=", lt: "<", eq: "=", ne: "!=" };

/** The rule in words, written here from the typed fields (never the market's own text). */
export function describeRule(f: MarketFacts): string {
  const when = new Date(f.close_ts * 1000).toISOString().replace(".000Z", "Z");
  if (f.rule_kind !== "pyth_price" || !f.rule.test) return `${f.rule_kind} market closing ${when}`;
  const t = f.rule.test;
  const expo = Number(f.rule.expo ?? 0);
  const feed = f.rule.feed_symbol ?? f.rule.feed_id ?? "feed";
  const p = (raw: string | number | undefined) => (raw === undefined ? "?" : fromExpo(raw, expo).toFixed(2));
  if (t.type === "level") return `${feed} ${CMP[t.cmp ?? ""] ?? t.cmp} ${p(t.level)} at ${when}`;
  if (t.type === "range") return `${p(t.low)} <= ${feed} < ${p(t.high)} at ${when}`;
  if (t.type === "move") return `${feed} ${Number(t.bps) >= 0 ? "up" : "down"} at least ${Math.abs(Number(t.bps)) / 100}% from its opening price ${f.open_price === null ? "" : p(f.open_price)} at ${when}`;
  return `${feed} ${t.type} test at ${when}`;
}
