/**
 * One pass of the agent: find, verify, price, quote, build, check, sign, submit,
 * report. Every network effect goes through `deps`, so the test can run the
 * whole pass against recorded responses.
 */
import type { Mcp } from "./mcp.ts";
import { describeRule, facts, untrusted, type MarketFacts } from "./market.ts";
import { checkOrder } from "./order.ts";
import { edgeAfterFees, estimate, preferredSide, allInPrice, type LiveFeed, type Quote } from "./strategy.ts";
import { hasVerifyTool, verifyMarket, type Verification } from "./verify.ts";
import type { Candidate, Pick } from "./llm.ts";

export const PUSDC_DEVNET = "RD11Y2hL8rJNQVz4FcY7vcvJu2WPQQ4Q7hiJixJHKcv";

export interface Options {
  /** Send real (devnet) orders. Off: build and check them, sign nothing. */
  live: boolean;
  /** Who the orders are for: the agent's own address, or an agent budget's funds address. */
  owner?: string;
  /** Most to spend on one market, placement fee included (base units, 6 decimals). */
  maxStake: number;
  /** Most to spend in this pass. */
  maxTotal: number;
  maxMarkets: number;
  /** Least edge after fees (probability points). */
  minEdge: number;
  /** Skip markets that stop trading sooner than this. */
  minSecondsLeft: number;
  /** How many markets to verify per pass (each costs a few calls). */
  maxVerify: number;
  collateralMint: string;
  /** Trade markets checked only by describe_market (when the server has no verify_market). */
  allowUnverified: boolean;
  /** Only this market. */
  market?: string;
}

export interface Deps {
  mcp: Mcp;
  now: () => number;
  /** Sign and send one checked order; returns the signature. Needed with live. */
  send?: (transaction: string) => Promise<string>;
  /** Optional LLM step: narrow the candidates. */
  choose?: (cands: Candidate[]) => Promise<Pick[]>;
  log?: (line: string) => void;
}

export interface Row {
  market: string;
  rule: string;
  verification: { method: string; passed: boolean; failed: string[]; trust: string | null } | null;
  price_yes: number | null;
  estimate: number | null;
  basis: string | null;
  side: "yes" | "no" | null;
  stake: number | null;
  all_in_price: number | null;
  edge_after_fees: number | null;
  action: "skipped" | "would_buy" | "bought" | "failed";
  reason: string;
  order?: { shares: string; limit: string; batch_id: number };
  signature?: string;
  llm_reason?: string;
}

export interface Report {
  mode: "dry_run" | "live";
  verify_method: "verify_market" | "describe_market";
  owner: string | null;
  rows: Row[];
  spent_at_most: number;
}

const row = (f: MarketFacts, extra: Partial<Row>): Row => ({
  market: f.address,
  rule: describeRule(f),
  verification: null,
  price_yes: f.price_yes,
  estimate: null,
  basis: null,
  side: null,
  stake: null,
  all_in_price: null,
  edge_after_fees: null,
  action: "skipped",
  reason: "",
  ...extra,
});

export async function runOnce(opts: Options, deps: Deps): Promise<Report> {
  const { mcp } = deps;
  const log = deps.log ?? (() => {});
  const now = deps.now();
  const useVerify = await hasVerifyTool(mcp);
  log(useVerify ? "verify_market is available: markets are checked against chain data." : "verify_market isn't on this server yet: falling back to describe_market (weaker; live trading needs --allow-unverified).");
  const rows: Row[] = [];

  // 1. Find. Titles come back too; they are never read for decisions.
  const listed = await mcp.call<{ markets: any[] }>("find_markets", { status: "open", kind: "pyth_price", limit: 100 });
  const views = (listed.markets ?? []).filter((m) => !opts.market || m.address === opts.market);
  const titles = new Map(views.map((m) => [String(m.address), untrusted(m)]));
  const feeds = (await mcp.call<{ feeds: LiveFeed[] }>("live_prices")).feeds ?? [];

  // A first look from the listing's authoritative fields: which markets are worth verifying.
  const promising: { f: MarketFacts; gap: number }[] = [];
  for (const f of views.map(facts)) {
    const est = f.rule_kind === "pyth_price" ? estimate(f, feeds, now) : null;
    if (f.rule_kind !== "pyth_price") rows.push(row(f, { reason: "this strategy only prices Pyth price markets" }));
    else if (f.status !== "trading") rows.push(row(f, { reason: `not trading (${f.status})` }));
    else if (f.trading_end_ts - now < opts.minSecondsLeft) rows.push(row(f, { reason: "trading ends too soon" }));
    else if (!est) rows.push(row(f, { reason: "no fresh Pyth price for this feed" }));
    else if (!preferredSide(est.p, f.price_yes, opts.minEdge)) rows.push(row(f, { reason: `priced within ${Math.round(opts.minEdge * 100)} points of the estimate` }));
    else promising.push({ f, gap: Math.abs(est.p - f.price_yes) });
  }
  promising.sort((a, b) => b.gap - a.gap);
  for (const { f } of promising.slice(opts.maxVerify)) rows.push(row(f, { reason: "over this pass's verification limit" }));
  const toVerify = promising.slice(0, opts.maxVerify).map((x) => x.f);

  // 2. Verify, 3. estimate, 4. quote.
  const cands: (Candidate & { quote: Quote; stake: number; row: Row })[] = [];
  for (const listedFacts of toVerify) {
    let v: Verification;
    try {
      v = await verifyMarket(mcp, listedFacts.address, useVerify, { collateralMint: opts.collateralMint });
    } catch (e) {
      rows.push(row(listedFacts, { reason: `couldn't verify: ${(e as Error).message}` }));
      continue;
    }
    const f = v.facts ?? listedFacts;
    const r = row(f, { verification: { method: v.method, passed: v.passed, failed: v.checks.filter((c) => !c.ok).map((c) => `${c.name}${c.detail ? `: ${c.detail}` : ""}`), trust: v.trust } });
    rows.push(r);
    if (!v.passed) {
      r.reason = "did not verify";
      continue;
    }
    if (v.settlement_kind && v.settlement_kind !== "pyth_price") {
      r.reason = `settles by ${v.settlement_kind}, not a Pyth price`;
      continue;
    }
    const est = estimate(f, feeds, now);
    if (!est) {
      r.reason = "no fresh Pyth price for this feed";
      continue;
    }
    r.estimate = est.p;
    r.basis = est.basis;
    const side = preferredSide(est.p, f.price_yes, opts.minEdge);
    if (!side) {
      r.reason = `priced within ${Math.round(opts.minEdge * 100)} points of the estimate`;
      continue;
    }
    const stake = opts.maxStake;
    const q = (await mcp.call<{ quote: Quote; order_fee: number }>("quote", { market: f.address, side, action: "buy", budget: stake })) ?? null;
    if (!q?.quote) {
      r.reason = "no quote";
      continue;
    }
    const edge = edgeAfterFees(est.p, side, q.quote, q.order_fee);
    Object.assign(r, { side, stake, all_in_price: allInPrice(q.quote, q.order_fee), edge_after_fees: edge });
    if (edge < opts.minEdge) {
      r.reason = "the edge is gone after fees and price impact";
      continue;
    }
    cands.push({ facts: f, untrusted: titles.get(f.address) ?? { title: "", tags: [] }, rule: r.rule, side, estimate: est.p, edge, trust: v.trust, quote: q.quote, stake, row: r });
  }

  // 5. Choose: the best edges, within the pass's limits. The LLM (optional) can only narrow this list.
  cands.sort((a, b) => b.edge - a.edge);
  let chosen = cands.slice(0, opts.maxMarkets);
  if (deps.choose && chosen.length) {
    const picks = await deps.choose(chosen);
    const byMarket = new Map(picks.map((p) => [p.market, p.reason]));
    for (const c of chosen) {
      if (byMarket.has(c.facts.address)) c.row.llm_reason = byMarket.get(c.facts.address);
      else c.row.reason = "not chosen by the LLM step";
    }
    chosen = chosen.filter((c) => byMarket.has(c.facts.address));
  }
  for (const c of cands) if (!chosen.includes(c) && !c.row.reason) c.row.reason = "a better market used this pass's slots";

  // 6. Build, check, sign, submit.
  let spent = 0;
  for (const c of chosen) {
    const r = c.row;
    if (spent + c.stake > opts.maxTotal) {
      r.reason = "over this pass's spending limit";
      continue;
    }
    if (!opts.owner) {
      r.action = "would_buy";
      r.reason = "dry run; pass --owner (or a keypair) to also build and check the order";
      spent += c.stake;
      continue;
    }
    try {
      const built = await mcp.call<{ transactions: string[]; batch_id: number; order_fee: number; limit: number }>("build_order", {
        owner: opts.owner,
        market: c.facts.address,
        side: c.side,
        action: "buy",
        budget: c.stake,
        slippage_bps: 300,
      });
      if (built.transactions?.length !== 1) throw new Error(`expected one transaction, got ${built.transactions?.length}`);
      const checked = checkOrder(built.transactions[0], { owner: opts.owner, market: c.facts.address, side: c.side, maxLimit: c.stake - c.facts.order_fee });
      r.order = { shares: checked.shares.toString(), limit: checked.limit.toString(), batch_id: built.batch_id };
      spent += c.stake;
      if (!opts.live) {
        r.action = "would_buy";
        r.reason = "dry run: order built and checked, not signed";
        continue;
      }
      if (!useVerify && !opts.allowUnverified) {
        r.action = "skipped";
        r.reason = "not independently verified (no verify_market); pass --allow-unverified to trade anyway";
        spent -= c.stake;
        continue;
      }
      if (!deps.send) throw new Error("no signer configured");
      r.signature = await deps.send(built.transactions[0]);
      r.action = "bought";
      r.reason = "sent; it fills when the batch clears (seconds) and a keeper delivers the shares";
    } catch (e) {
      r.action = "failed";
      r.reason = (e as Error).message;
    }
  }

  return { mode: opts.live ? "live" : "dry_run", verify_method: useVerify ? "verify_market" : "describe_market", owner: opts.owner ?? null, rows, spent_at_most: spent };
}

const pct = (x: number | null) => (x === null ? "-" : `${(x * 100).toFixed(1)}%`);

/** The report as plain text. */
export function formatReport(rep: Report): string {
  const lines = [`Predicant agent (${rep.mode === "live" ? "LIVE on devnet" : "dry run"}; markets checked with ${rep.verify_method})`];
  if (rep.owner) lines.push(`Orders for ${rep.owner}`);
  const order: Row["action"][] = ["bought", "would_buy", "failed", "skipped"];
  const rows = [...rep.rows].sort((a, b) => order.indexOf(a.action) - order.indexOf(b.action));
  for (const r of rows) {
    if (r.action === "skipped" && !r.verification) continue; // filtered before verification: summarised below
    lines.push("");
    lines.push(`${r.action.toUpperCase().replace("_", " ")}  ${r.market}`);
    lines.push(`  rule: ${r.rule}`);
    if (r.verification) lines.push(`  check: ${r.verification.passed ? "passed" : `failed (${r.verification.failed.join("; ")})`} via ${r.verification.method}`);
    if (r.verification?.trust) lines.push(`  trust: ${r.verification.trust}`);
    if (r.estimate !== null) lines.push(`  market ${pct(r.price_yes)} YES, agent ${pct(r.estimate)} (${r.basis})`);
    if (r.side) lines.push(`  ${r.side.toUpperCase()} at ${pct(r.all_in_price)} all-in, edge ${pct(r.edge_after_fees)}, stake ${((r.stake ?? 0) / 1e6).toFixed(2)} pUSDC`);
    if (r.order) lines.push(`  order: ${r.order.shares} share units, limit ${r.order.limit}, batch ${r.order.batch_id}`);
    if (r.llm_reason) lines.push(`  LLM: ${r.llm_reason}`);
    if (r.signature) lines.push(`  transaction: ${r.signature}`);
    lines.push(`  ${r.reason}`);
  }
  const early = rep.rows.filter((r) => r.action === "skipped" && !r.verification);
  if (early.length) {
    const why = new Map<string, number>();
    for (const r of early) why.set(r.reason, (why.get(r.reason) ?? 0) + 1);
    lines.push("", `Not considered: ${[...why].map(([k, n]) => `${n} (${k})`).join(", ")}`);
  }
  lines.push("", `Spends at most ${(rep.spent_at_most / 1e6).toFixed(2)} pUSDC this pass.`);
  return lines.join("\n");
}
