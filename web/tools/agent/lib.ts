/**
 * The agent side of a mandate: build a Predicant order for the owner's Swig
 * wallet, wrap it so the Swig program signs it under the agent's role, sign
 * with the agent's own key and send. Used by cli.ts; kept free of I/O so it
 * can be tested without a network.
 */
import { ComputeBudgetProgram, Connection, Keypair, PublicKey, Transaction, TransactionInstruction } from "@solana/web3.js";
import { fetchSwig, Swig } from "@swig-wallet/classic";
import { ChainSource } from "../../src/lib/chain";
import { LocalQuote, minShares, sharesForBudget } from "../../src/lib/clearing";
import { PROGRAM_ID } from "../../src/lib/constants";
import { MandateView, predicantOnly, readMandates, roleForAgent, walletAddressOf, wrapForAgent } from "../../src/lib/mandate";
import { lmsrState, pendingOrders } from "../../src/lib/orderplan";
import type { MarketView } from "../../src/lib/types";

/** place_order's Anchor discriminator (sha256("global:place_order")[..8]). */
export const PLACE_ORDER_DISCRIMINATOR = Uint8Array.from([51, 194, 155, 175, 109, 130, 96, 106]);

/** Compute for Swig's check plus a place_order that may open a batch. */
export const COMPUTE_UNITS = 600_000;

export interface Mandate {
  swig: Swig;
  wallet: PublicKey;
  roleId: number;
  view: MandateView;
}

/** The agent's mandate on a Swig wallet, read from chain. Throws in plain words when there is none. */
export async function loadMandate(connection: Connection, configAddress: PublicKey, agent: PublicKey, mint: PublicKey): Promise<Mandate> {
  const swig = await fetchSwig(connection, configAddress).catch(() => {
    throw new Error(`No Swig wallet at ${configAddress.toBase58()} on this cluster.`);
  });
  const role = roleForAgent(swig, agent);
  if (!role) throw new Error(`The key ${agent.toBase58()} has no mandate on this wallet. Ask the owner to add it on the Agents page.`);
  const view = readMandates(swig, mint).find((m) => m.roleId === role.id);
  if (!view) throw new Error("The mandate could not be read.");
  return { swig, wallet: await walletAddressOf(swig), roleId: role.id, view };
}

/**
 * Check a mandate allows spending `amount` at `slot` before sending anything.
 * Swig enforces the same on-chain; this only gives a clearer message sooner.
 */
export function checkMandate(view: MandateView, amount: bigint, slot: bigint): string | null {
  if (!view.agent) return "The owner has not approved this agent's key yet.";
  if (view.expirySlot > 0n && view.expirySlot <= slot) return "The agent's time window has ended. The owner can extend it on the Agents page.";
  if (!view.usesPredicant) return "This mandate does not allow Predicant markets.";
  if (view.remaining < amount) return `That needs ${fmt(amount)} but only ${fmt(view.remaining)} of the budget is left.`;
  return null;
}

export function fmt(base: bigint, decimals = 6): string {
  const s = (Number(base) / 10 ** decimals).toFixed(2);
  return `${s} USDC`;
}

/** A budget order quoted locally, with the same clearing code the program runs (placement fee included in the budget). */
export function planBuy(m: MarketView, detail: { batches: Parameters<typeof pendingOrders>[1] }, slot: number, side: "yes" | "no", budget: bigint, slippageBps: number): { batchId: number; quote: LocalQuote } {
  const pend = pendingOrders(m, detail.batches, slot);
  // The budget covers the placement fee too (paid whether the order fills or not).
  const orderFee = BigInt(m.order_fee ?? 0);
  if (budget <= orderFee) throw new Error("The budget doesn't cover the market's placement fee.");
  const quote = sharesForBudget(lmsrState(m), pend.orders, m.fee_bps, side, budget - orderFee, slippageBps);
  if (!quote) throw new Error("No fill is possible at that size in the open batch.");
  if (quote.shares < minShares(m.collateral_decimals ?? 6)) throw new Error("That budget buys less than one share, the smallest order the program accepts.");
  return { batchId: pend.batchId, quote };
}

/** Build a buy for owner = the Swig wallet straight from chain (no gateway). */
export async function buildOrderLocally(chain: ChainSource, wallet: PublicKey, market: string, side: "yes" | "no", budget: bigint, slippageBps: number) {
  const detail = await chain.getMarket(market);
  const slot = await chain.slot();
  const { batchId, quote } = planBuy(detail.market, detail, slot, side, budget, slippageBps);
  const [ixs] = await chain.instructions({
    type: "order",
    owner: wallet.toBase58(),
    market: detail.market,
    batchId,
    side,
    action: "buy",
    shares: quote.shares,
    limit: quote.suggestedLimit,
    slippageBps,
  });
  return { ixs, batchId, quote, market: detail.market };
}

/** What the agent asked the gateway for; ordersFromUnsigned refuses anything else. */
export interface OrderExpectation {
  market: string;
  side: "yes" | "no";
  isBuy: boolean;
  /** For a buy: the most the order's limit may be (the budget, less the placement fee when it's known). */
  maxLimit?: bigint;
  /** Exactly this many share units, when the agent asked for a number of shares. */
  shares?: bigint;
}

/**
 * The Predicant instructions of an unsigned transaction from the gateway's
 * /v1/tx/order or the MCP build_order tool (built with owner = the Swig wallet).
 * Refuses a transaction whose orders belong to anyone else. With `expect`, it
 * also refuses anything but exactly one order on that market and side, within
 * the limit: a gateway is optional and anyone can run one, so the agent signs
 * only what it asked for.
 */
export function ordersFromUnsigned(base64: string, wallet: PublicKey, expect?: OrderExpectation): TransactionInstruction[] {
  const tx = Transaction.from(Buffer.from(base64.trim(), "base64"));
  const ixs = predicantOnly(tx.instructions);
  if (ixs.length === 0) throw new Error("That transaction has no Predicant instruction.");
  for (const ix of ixs) {
    if (!Buffer.from(ix.data.subarray(0, 8)).equals(Buffer.from(PLACE_ORDER_DISCRIMINATOR))) throw new Error("Only orders can be wrapped for an agent.");
    if (!ix.keys[0].pubkey.equals(wallet)) throw new Error(`That order is for ${ix.keys[0].pubkey.toBase58()}, not the agent's wallet ${wallet.toBase58()}. Build it with owner = the wallet address.`);
  }
  if (expect) {
    if (ixs.length !== 1) throw new Error(`The gateway returned ${ixs.length} orders for one request; nothing was signed.`);
    const o = orderFields(ixs[0]);
    if (o.market !== expect.market) throw new Error(`The gateway's order is for market ${o.market}, not ${expect.market}; nothing was signed.`);
    if (o.side !== expect.side) throw new Error(`The gateway's order is for ${o.side.toUpperCase()}, not ${expect.side.toUpperCase()}; nothing was signed.`);
    if (o.isBuy !== expect.isBuy) throw new Error(`The gateway's order is a ${o.isBuy ? "buy" : "sell"}; nothing was signed.`);
    if (expect.maxLimit !== undefined && o.limit > expect.maxLimit) throw new Error(`The gateway's order could spend ${o.limit}, more than the ${expect.maxLimit} asked for; nothing was signed.`);
    if (expect.shares !== undefined && o.shares !== expect.shares) throw new Error(`The gateway's order is for ${o.shares} share units, not ${expect.shares}; nothing was signed.`);
  }
  return ixs;
}

/** A place_order's fields: data = disc ‖ batch_id u64 ‖ side u8 ‖ is_buy u8 ‖ shares u64 ‖ limit u64; accounts[1] = market. */
export function orderFields(ix: TransactionInstruction): { market: string; side: "yes" | "no" | "other"; isBuy: boolean; shares: bigint; limit: bigint } {
  const d = Buffer.from(ix.data);
  return {
    market: ix.keys[1].pubkey.toBase58(),
    side: d[16] === 1 ? "yes" : d[16] === 2 ? "no" : "other",
    isBuy: d[17] === 1,
    shares: d.readBigUInt64LE(18),
    limit: d.readBigUInt64LE(26),
  };
}

/** The limit (most the order can spend) of a place_order instruction: data = disc ‖ batch_id u64 ‖ side u8 ‖ is_buy u8 ‖ shares u64 ‖ limit u64. */
export function orderLimit(ix: TransactionInstruction): { isBuy: boolean; limit: bigint } {
  const d = Buffer.from(ix.data);
  return { isBuy: d[17] === 1, limit: d.readBigUInt64LE(26) };
}

/** The transaction the agent signs: compute budget, then Swig's sign instruction(s) around the order. */
export async function agentTransaction(mandate: Mandate, agent: PublicKey, inner: TransactionInstruction[]): Promise<Transaction> {
  const wrapped = await wrapForAgent(mandate.swig, agent, inner);
  return new Transaction({ feePayer: agent }).add(ComputeBudgetProgram.setComputeUnitLimit({ units: COMPUTE_UNITS }), ...wrapped);
}

/** A Solana CLI keypair file's bytes (a JSON array of 64 numbers). */
export function keypairFromJson(text: string): Keypair {
  const arr = JSON.parse(text) as number[];
  if (!Array.isArray(arr) || arr.length !== 64) throw new Error("A keypair file is a JSON array of 64 numbers (Solana CLI format).");
  return Keypair.fromSecretKey(Uint8Array.from(arr));
}

export function keypairToJson(k: Keypair): string {
  return JSON.stringify(Array.from(k.secretKey));
}

/** --flag value and --flag=value; bare words are positional. */
export function parseArgs(argv: string[]): { _: string[]; flags: Record<string, string | true> } {
  const out: { _: string[]; flags: Record<string, string | true> } = { _: [], flags: {} };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (!a.startsWith("--")) {
      out._.push(a);
      continue;
    }
    const eq = a.indexOf("=");
    if (eq > 0) out.flags[a.slice(2, eq)] = a.slice(eq + 1);
    else if (i + 1 < argv.length && !argv[i + 1].startsWith("--")) out.flags[a.slice(2)] = argv[++i];
    else out.flags[a.slice(2)] = true;
  }
  return out;
}

export { PROGRAM_ID };
