/**
 * An agent's order, by the path any outside AI agent takes: the gateway's MCP
 * `build_order` builds an unsigned order with owner = the Swig wallet, the
 * agent tool's `ordersFromUnsigned` keeps the Predicant instruction,
 * `agentTransaction` wraps it in Swig's sign instruction under the agent's
 * mandate, and the agent key signs and pays the fee.
 */
import { PublicKey } from "@solana/web3.js";
import { readMandates, roleForAgent } from "../../../src/lib/mandate";
import { agentTransaction, checkMandate, ordersFromUnsigned } from "../lib";
import type { ChainIO, SendResult } from "./io";
import type { AgentKeys } from "./keys";
import type { McpClient } from "./mcp";

export interface OrderRequest {
  market: string;
  side: "yes" | "no";
  /** Spend at most this much in all (base units, placement fee included)... */
  budget?: bigint;
  /** ...or buy exactly this many share units (exits). */
  shares?: bigint;
  slippageBps?: number;
  /**
   * The pUSDC (base units) the wallet holds, when the caller has just read it.
   * The mandate may allow more than the wallet holds: an order past the wallet's
   * balance fails in simulation (the token program's insufficient funds), so it
   * is fitted or refused here instead.
   */
  walletHeld?: bigint;
}

export interface BuiltOrder {
  transaction: string;
  limit: number;
  order_fee: number;
  max_spend?: number;
  batch_id: number;
  quote: { shares: number; amount: number; fee: number; avg_price: number; price_yes_after: number };
}

export interface OrderResult extends SendResult {
  shares: bigint;
  maxSpend: bigint;
  /** What one share cost, fees included (0..1). */
  pricePerShare: number;
  batchId: number;
}

/**
 * Shares to ask for instead when an order of `shares` would spend `maxSpend` but
 * only `remaining` of the budget is left: scaled to fit with a little room, in
 * whole shares; 0 when not even one fits.
 */
export function sharesThatFit(shares: bigint, maxSpend: bigint, orderFee: bigint, remaining: bigint): bigint {
  const one = 1_000_000n;
  if (remaining <= orderFee || maxSpend <= orderFee) return 0n;
  const scaled = (shares * (remaining - orderFee) * 97n) / ((maxSpend - orderFee) * 100n);
  const whole = (scaled / one) * one;
  return whole >= one ? whole : 0n;
}

export async function placeOrder(io: ChainIO, mcp: McpClient, k: AgentKeys, mint: PublicKey, req: OrderRequest, dryRun = false, refit = true): Promise<OrderResult> {
  const args: Record<string, unknown> = { owner: k.wallet.toBase58(), market: req.market, side: req.side, action: "buy", slippage_bps: req.slippageBps ?? 300 };
  if (req.shares !== undefined) args.shares = Number(req.shares);
  else if (req.budget !== undefined) args.budget = Number(req.budget);
  else throw new Error("an order needs a budget or shares");
  const built = await mcp.call<BuiltOrder>("build_order", args);
  const inner = ordersFromUnsigned(built.transaction, k.wallet, {
    market: req.market,
    side: req.side,
    isBuy: true,
    maxLimit: req.budget,
    shares: req.shares,
  });
  // The mandate counts the order's limit and its placement fee.
  const maxSpend = BigInt(built.max_spend ?? built.limit + built.order_fee);
  const q = built.quote;
  const result = (sent: SendResult): OrderResult => ({
    ...sent,
    shares: BigInt(q.shares),
    maxSpend,
    pricePerShare: q.shares > 0 ? (q.amount + q.fee + built.order_fee) / q.shares : 0,
    batchId: built.batch_id,
  });
  const swig = await io.swig(k.config);
  const role = swig ? roleForAgent(swig, k.agent.publicKey) : null;
  const view = swig && role ? readMandates(swig, mint).find((m) => m.roleId === role.id) : undefined;
  // A dry run before setup: the gateway built the order; there is nothing to wrap or simulate yet.
  if (dryRun && (!swig || !role || !view)) return result({ signature: null, simulated: false });
  if (!swig) throw new Error("the agent's wallet does not exist");
  if (!role || !view) throw new Error("the agent has no mandate on its wallet");
  const problem = checkMandate(view, maxSpend, await io.slot());
  // What can be spent: the mandate's budget left, and what the wallet holds.
  const held = req.walletHeld;
  const available = held !== undefined && held < view.remaining ? held : view.remaining;
  // An order by shares can cost more than the agent estimated (other orders in the
  // batch move its price, plus slippage and fees). Ask once for what fits instead of
  // failing the same way every turn.
  if (refit && req.shares !== undefined && maxSpend > available) {
    const fit = sharesThatFit(req.shares, maxSpend, BigInt(built.order_fee ?? 0), available);
    if (fit > 0n && fit < req.shares) return placeOrder(io, mcp, k, mint, { ...req, shares: fit }, dryRun, false);
  }
  if (problem) throw new Error(problem);
  if (held !== undefined && maxSpend > held) {
    const fmt = (x: bigint) => (Number(x) / 1e6).toFixed(2);
    throw new Error(`That order needs ${fmt(maxSpend)} pUSDC but the wallet holds only ${fmt(held)} pUSDC.`);
  }
  const tx = await agentTransaction({ swig, wallet: k.wallet, roleId: role.id, view }, k.agent.publicKey, inner);
  return result(await io.submit(tx, [k.agent], dryRun));
}
