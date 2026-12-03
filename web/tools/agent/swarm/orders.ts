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

export async function placeOrder(io: ChainIO, mcp: McpClient, k: AgentKeys, mint: PublicKey, req: OrderRequest, dryRun = false): Promise<OrderResult> {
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
  if (problem) throw new Error(problem);
  const tx = await agentTransaction({ swig, wallet: k.wallet, roleId: role.id, view }, k.agent.publicKey, inner);
  return result(await io.submit(tx, [k.agent], dryRun));
}
