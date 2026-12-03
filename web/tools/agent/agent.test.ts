import { ComputeBudgetProgram, Connection, Keypair, PublicKey, Transaction, TransactionInstruction } from "@solana/web3.js";
import { describe, expect, it } from "vitest";
import { ChainSource } from "../../src/lib/chain";
import { ATA_PROGRAM, PROGRAM_ID, SYSTEM_PROGRAM, TOKEN_PROGRAM } from "../../src/lib/constants";
import type { MandateView } from "../../src/lib/mandate";
import * as pda from "../../src/lib/pda";
import type { MarketView } from "../../src/lib/types";
import { checkMandate, keypairFromJson, keypairToJson, orderLimit, ordersFromUnsigned, parseArgs, planBuy, PLACE_ORDER_DISCRIMINATOR } from "./lib";

// No network: instruction building only.
const chain = new ChainSource(new Connection("http://127.0.0.1:9"));
const wallet = Keypair.generate().publicKey;
const marketKey = Keypair.generate().publicKey;
const mint = Keypair.generate().publicKey;
const market = {
  address: marketKey.toBase58(),
  collateral_mint: mint.toBase58(),
  collateral_program: TOKEN_PROGRAM.toBase58(),
  yes_mint: pda.yesMintPda(marketKey).toBase58(),
  no_mint: pda.noMintPda(marketKey).toBase58(),
} as MarketView;

async function order(owner: PublicKey, limit = 4_000_000n, m: MarketView = market, side: "yes" | "no" = "no", shares = 6_000_000n) {
  const [[ix]] = await chain.instructions({ type: "order", owner: owner.toBase58(), market: m, batchId: 7, side, action: "buy", shares, limit, slippageBps: 100 });
  return ix;
}

/** What the gateway's /v1/tx/order returns for owner = the wallet: compute budget, idempotent ATA, place_order. */
function gatewayLike(ixs: TransactionInstruction[], feePayer: PublicKey): string {
  const ata = new TransactionInstruction({
    programId: ATA_PROGRAM,
    keys: [
      { pubkey: feePayer, isSigner: true, isWritable: true },
      { pubkey: pda.ata(feePayer, mint, TOKEN_PROGRAM), isSigner: false, isWritable: true },
      { pubkey: feePayer, isSigner: false, isWritable: false },
      { pubkey: mint, isSigner: false, isWritable: false },
      { pubkey: SYSTEM_PROGRAM, isSigner: false, isWritable: false },
      { pubkey: TOKEN_PROGRAM, isSigner: false, isWritable: false },
    ],
    data: Buffer.from([1]),
  });
  const tx = new Transaction({ feePayer, blockhash: PublicKey.default.toBase58(), lastValidBlockHeight: 0 }).add(ComputeBudgetProgram.setComputeUnitLimit({ units: 1_000_000 }), ata, ...ixs);
  return tx.serialize({ requireAllSignatures: false, verifySignatures: false }).toString("base64");
}

describe("orders from the gateway or MCP build_order", () => {
  it("keeps only the place_order, with the wallet as owner and signer", async () => {
    const ix = await order(wallet);
    const got = ordersFromUnsigned(gatewayLike([ix], wallet), wallet);
    expect(got).toHaveLength(1);
    expect(got[0].programId.equals(PROGRAM_ID)).toBe(true);
    expect(Buffer.from(got[0].data)).toEqual(Buffer.from(ix.data));
    expect(got[0].keys[0].pubkey.equals(wallet)).toBe(true);
    expect(got[0].keys[0].isSigner).toBe(true);
    expect(got[0].keys.map((k) => k.pubkey.toBase58())).toEqual(ix.keys.map((k) => k.pubkey.toBase58()));
  });

  it("refuses an order built for someone else", async () => {
    const other = Keypair.generate().publicKey;
    const ix = await order(other);
    expect(() => ordersFromUnsigned(gatewayLike([ix], other), wallet)).toThrow(/not the agent's wallet/);
  });

  it("refuses Predicant instructions that are not orders", async () => {
    const ix = await order(wallet);
    const notOrder = new TransactionInstruction({ programId: PROGRAM_ID, keys: ix.keys, data: Buffer.alloc(34) });
    expect(() => ordersFromUnsigned(gatewayLike([notOrder], wallet), wallet)).toThrow(/Only orders/);
  });

  const asked = { market: market.address, side: "no" as const, isBuy: true, maxLimit: 4_000_000n };

  it("accepts the one order it asked for", async () => {
    expect(ordersFromUnsigned(gatewayLike([await order(wallet)], wallet), wallet, asked)).toHaveLength(1);
  });

  it("refuses an order on another market", async () => {
    const otherKey = Keypair.generate().publicKey;
    const other = { ...market, address: otherKey.toBase58(), yes_mint: pda.yesMintPda(otherKey).toBase58(), no_mint: pda.noMintPda(otherKey).toBase58() };
    const ix = await order(wallet, 4_000_000n, other);
    expect(() => ordersFromUnsigned(gatewayLike([ix], wallet), wallet, asked)).toThrow(/not .*nothing was signed/);
  });

  it("refuses an order on the other side", async () => {
    const ix = await order(wallet, 4_000_000n, market, "yes");
    expect(() => ordersFromUnsigned(gatewayLike([ix], wallet), wallet, asked)).toThrow(/is for YES, not NO/);
  });

  it("refuses an order that could spend more than the budget", async () => {
    const ix = await order(wallet, 4_000_001n);
    expect(() => ordersFromUnsigned(gatewayLike([ix], wallet), wallet, asked)).toThrow(/more than the 4000000 asked for/);
  });

  it("refuses two orders for one request", async () => {
    const ix = await order(wallet);
    expect(() => ordersFromUnsigned(gatewayLike([ix, ix], wallet), wallet, asked)).toThrow(/2 orders for one request/);
  });

  it("refuses a different number of shares when shares were asked for", async () => {
    const ix = await order(wallet);
    expect(() => ordersFromUnsigned(gatewayLike([ix], wallet), wallet, { ...asked, shares: 5_000_000n })).toThrow(/not 5000000/);
  });

  it("reads the most an order can spend", async () => {
    const ix = await order(wallet, 4_250_000n);
    expect(Buffer.from(ix.data.subarray(0, 8))).toEqual(Buffer.from(PLACE_ORDER_DISCRIMINATOR));
    expect(orderLimit(ix)).toEqual({ isBuy: true, limit: 4_250_000n });
  });
});

describe("quoting a budget order locally", () => {
  const m = { ...market, b: 100_000_000, price_yes: 0.5, fee_bps: 100, next_batch_id: 3, open_batch: null } as unknown as MarketView;
  it("opens the next batch and caps the order at the budget", () => {
    const { batchId, quote } = planBuy(m, { batches: [] }, 1000, "yes", 5_000_000n, 100);
    expect(batchId).toBe(3);
    expect(quote.suggestedLimit).toBe(5_000_000n);
    expect(quote.amount + quote.fee).toBeLessThanOrEqual(5_000_000n);
    expect(quote.shares).toBeGreaterThan(9_000_000n); // about 10 shares at 50¢, less the fee and headroom
  });
  it("joins a batch that is still collecting", () => {
    const open = { ...m, open_batch: { id: 2, close_slot: 2000, orders: 0 } } as MarketView;
    const batch = { address: "", market: m.address, id: 2, status: "open", open_slot: 990, close_slot: 2000, cleared_slot: null, price_yes: null, price_no: null, orders: [] };
    expect(planBuy(open, { batches: [batch] as never }, 1000, "no", 5_000_000n, 100).batchId).toBe(2);
  });
});

describe("mandate checks before sending", () => {
  const view: MandateView = { roleId: 1, agent: wallet.toBase58(), remaining: 5_000_000n, solRemaining: 1n, expirySlot: 1000n, maxDuration: 2000n, usesPredicant: true };
  it("passes within budget and time", () => expect(checkMandate(view, 5_000_000n, 999n)).toBeNull());
  it("stops over budget", () => expect(checkMandate(view, 5_000_001n, 10n)).toMatch(/only 5.00 USDC/));
  it("stops after the window", () => expect(checkMandate(view, 1n, 1000n)).toMatch(/time window/));
  it("stops before the owner approved the key", () => expect(checkMandate({ ...view, agent: null }, 1n, 10n)).toMatch(/not approved/));
});

describe("command line", () => {
  it("parses flags", () => {
    expect(parseArgs(["trade", "--swig", "S", "--side=yes", "--budget", "5", "--dry-run", "--json"])).toEqual({
      _: ["trade"],
      flags: { swig: "S", side: "yes", budget: "5", "dry-run": true, json: true },
    });
  });
  it("round-trips a Solana CLI keypair file", () => {
    const k = Keypair.generate();
    expect(keypairFromJson(keypairToJson(k)).publicKey.toBase58()).toBe(k.publicKey.toBase58());
    expect(() => keypairFromJson("[1,2,3]")).toThrow(/64 numbers/);
  });
});
