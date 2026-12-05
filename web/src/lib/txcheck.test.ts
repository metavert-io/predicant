/**
 * A gateway can return any transaction it likes; the app must sign only one
 * that does what the person asked. Each case below tampers with an honest
 * gateway answer in one way and expects checkBuilt to refuse it.
 */
import { BorshInstructionCoder, Idl } from "@anchor-lang/core";
import BN from "bn.js";
import { ComputeBudgetProgram, Keypair, PublicKey, SystemProgram, Transaction, TransactionInstruction } from "@solana/web3.js";
import { describe, expect, it } from "vitest";
import idlJson from "../idl/predicant.json";
import type { Action, CreateParams } from "./actions";
import { ATA_PROGRAM, PROGRAM_ID, TOKEN_PROGRAM } from "./constants";
import { encodeEventSpec, eventId, EventSpec } from "./eventspec";
import { marketPda } from "./pda";
import { checkBuilt, UnexpectedTransaction } from "./txcheck";
import type { MarketView } from "./types";

const idl = { ...(idlJson as object), address: PROGRAM_ID.toBase58() } as unknown as Idl;
const coder = new BorshInstructionCoder(idl);
const accounts = (name: string) => (idl.instructions.find((i) => i.name === name)!.accounts as { name: string }[]).map((a) => a.name);
const discriminator = (name: string) => Buffer.from(idl.instructions.find((i) => i.name === name)!.discriminator);

const key = () => Keypair.generate().publicKey;
const owner = key();
const marketKey = key();
const market = { address: marketKey.toBase58() } as MarketView;

function predicantIx(name: string, data: Buffer, set: Record<string, PublicKey>): TransactionInstruction {
  const keys = accounts(name).map((n) => ({ pubkey: set[n] ?? key(), isSigner: n === "owner" || n === "creator", isWritable: true }));
  return new TransactionInstruction({ programId: PROGRAM_ID, keys, data });
}

function placeOrder(o: { side?: number; isBuy?: boolean; shares?: bigint; limit?: bigint; owner?: PublicKey; market?: PublicKey } = {}) {
  const data = coder.encode("place_order", {
    batch_id: new BN(7),
    side: o.side ?? 1,
    is_buy: o.isBuy ?? true,
    shares: new BN((o.shares ?? 5_000_000n).toString()),
    limit: new BN((o.limit ?? 3_000_000n).toString()),
  });
  return predicantIx("place_order", data, { owner: o.owner ?? owner, market: o.market ?? marketKey });
}

const ata = (payer = owner) =>
  new TransactionInstruction({ programId: ATA_PROGRAM, keys: [payer, key(), owner, key(), SystemProgram.programId, TOKEN_PROGRAM].map((pubkey) => ({ pubkey, isSigner: false, isWritable: true })), data: Buffer.from([1]) });

function tx(ixs: TransactionInstruction[], payer = owner) {
  const t = new Transaction();
  t.feePayer = payer;
  t.recentBlockhash = key().toBase58();
  t.add(ComputeBudgetProgram.setComputeUnitLimit({ units: 1_000_000 }), ...ixs);
  return t;
}

const order: Action = { type: "order", owner: owner.toBase58(), market, batchId: 7, side: "yes", action: "buy", shares: 5_000_000n, limit: 3_000_000n, slippageBps: 300 };

const refused = (a: Action, t: Transaction, reason: string) => {
  expect(() => checkBuilt(a, [t])).toThrow(UnexpectedTransaction);
  expect(() => checkBuilt(a, [t])).toThrow(reason);
};

describe("transactions built by a gateway", () => {
  it("an honest order passes", () => {
    expect(() => checkBuilt(order, [tx([ata(), placeOrder()])])).not.toThrow();
  });

  it("an order on the other side is refused", () => refused(order, tx([placeOrder({ side: 2 })]), "the other side"));
  it("a sell in place of a buy is refused", () => refused(order, tx([placeOrder({ isBuy: false })]), "a sell"));
  it("a higher price limit is refused", () => refused(order, tx([placeOrder({ limit: 3_000_001n })]), "a different price limit"));
  it("more shares are refused", () => refused(order, tx([placeOrder({ shares: 6_000_000n })]), "a different number of shares"));
  it("another market is refused", () => refused(order, tx([placeOrder({ market: key() })]), "a different market"));
  it("an order for another owner is refused", () => refused(order, tx([placeOrder({ owner: key() })]), "an order for someone else"));
  it("a second order is refused", () => refused(order, tx([placeOrder(), placeOrder()]), "more instructions than asked for"));
  it("someone else as fee payer is refused", () => refused(order, tx([placeOrder()], key()), "someone else as the fee payer"));
  it("a hidden SOL transfer is refused", () =>
    refused(order, tx([placeOrder(), SystemProgram.transfer({ fromPubkey: owner, toPubkey: key(), lamports: 1_000_000_000 })]), "a call to another program"));
  it("a top-level token instruction is refused", () =>
    refused(order, tx([placeOrder(), new TransactionInstruction({ programId: TOKEN_PROGRAM, keys: [], data: Buffer.from([3]) })]), "a call to another program"));
  it("a large priority fee is refused", () =>
    refused(order, tx([ComputeBudgetProgram.setComputeUnitPrice({ microLamports: 5_000_000 }), placeOrder()]), "a priority fee above the maximum"));
  it("token accounts paid for by the signer for someone else's benefit are capped", () =>
    refused(order, tx([ata(), ata(), ata(), ata(), placeOrder()]), "too many new token accounts"));
  it("a token account paid for by another key is refused", () => refused(order, tx([ata(key()), placeOrder()]), "paid for by someone else"));
  it("a different Predicant instruction is refused", () =>
    refused(order, tx([predicantIx("add_stake", Buffer.concat([discriminator("add_stake"), Buffer.alloc(28)]), {})]), "an unexpected add_stake"));
  it("a transaction with nothing from Predicant is refused", () => refused(order, tx([]), "no Predicant instruction"));
});

describe("market creation through a gateway", () => {
  const collateral = key();
  const spec: EventSpec = { version: 1, rule: { kind: "token_supply", mint: key().toBase58(), cmp: "gte", threshold: 1_000n }, closeTs: 1_900_000_000 } as EventSpec;
  const params: CreateParams = {
    b: 100_000_000n, initialPriceBps: 5000, feeBps: 100, batchSlots: 20, challengeSlots: 600, keeperBounty: 1_000n,
    maxVault: 10_000_000_000n, witnessFee: 0n, clearReward: 0n, clearReserve: 0n, orderFee: 10_000n,
  };
  const create: Action = { type: "create", creator: owner.toBase58(), spec, params, collateralMint: collateral.toBase58() };

  function paramBytes(p: CreateParams) {
    const b = Buffer.alloc(8 + 2 + 2 + 2 + 4 + 8 * 6);
    let o = 0;
    o = b.writeBigUInt64LE(p.b, o);
    o = b.writeUInt16LE(p.initialPriceBps, o);
    o = b.writeUInt16LE(p.feeBps, o);
    o = b.writeUInt16LE(p.batchSlots, o);
    o = b.writeUInt32LE(p.challengeSlots, o);
    for (const v of [p.keeperBounty, p.maxVault, p.witnessFee, p.clearReward, p.clearReserve, p.orderFee]) o = b.writeBigUInt64LE(v, o);
    return b;
  }
  const createIx = (s: EventSpec, p: CreateParams, id = eventId(s)) =>
    predicantIx("create_market", Buffer.concat([discriminator("create_market"), Buffer.from(id), Buffer.from(encodeEventSpec(s)), paramBytes(p)]), {
      creator: owner,
      collateral_mint: collateral,
      // The market's address follows from the honest rule and the creator.
      market: marketPda(eventId(spec), owner),
    });

  it("an honest create passes", () => {
    expect(() => checkBuilt(create, [tx([createIx(spec, params)])])).not.toThrow();
  });
  it("a different rule is refused", () => refused(create, tx([createIx({ ...spec, closeTs: spec.closeTs + 1 }, params)]), "a different rule or close time"));
  it("a larger subsidy is refused", () => refused(create, tx([createIx(spec, { ...params, b: params.b * 10n })]), "different market settings"));
  it("a larger vault cap is refused", () => refused(create, tx([createIx(spec, { ...params, maxVault: params.maxVault + 1n })]), "different market settings"));
});

describe("redeeming several markets", () => {
  const owner = Keypair.generate().publicKey;
  const mk = () => ({ address: Keypair.generate().publicKey.toBase58() }) as MarketView;
  const a = (m1: MarketView, m2: MarketView): Action => ({ type: "redeem_many", owner: owner.toBase58(), items: [{ market: m1, yes: 10n, no: 0n }, { market: m2, yes: 0n, no: 7n }] });
  const redeemIx = (market: string, yes: number, no: number) => {
    const ix = idl.instructions!.find((i) => i.name === "redeem")!;
    const keys = ix.accounts.map((acc, i) => ({ pubkey: i === 0 ? owner : acc.name === "market" ? new PublicKey(market) : Keypair.generate().publicKey, isSigner: i === 0, isWritable: true }));
    return new TransactionInstruction({ programId: PROGRAM_ID, keys, data: coder.encode("redeem", { yes: new BN(yes), no: new BN(no) }) });
  };
  const tx = (...ixs: TransactionInstruction[]) => {
    const t = new Transaction({ feePayer: owner, blockhash: "11111111111111111111111111111111", lastValidBlockHeight: 1 });
    t.add(...ixs);
    return t;
  };

  it("accepts one redemption per market asked for, within what's held", () => {
    const [m1, m2] = [mk(), mk()];
    expect(() => checkBuilt(a(m1, m2), [tx(redeemIx(m1.address, 10, 0), redeemIx(m2.address, 0, 7))])).not.toThrow();
  });

  it("refuses a market not asked for, more tokens than held, or extra redemptions", () => {
    const [m1, m2] = [mk(), mk()];
    expect(() => checkBuilt(a(m1, m2), [tx(redeemIx(mk().address, 10, 0))])).toThrow("a different market");
    expect(() => checkBuilt(a(m1, m2), [tx(redeemIx(m2.address, 0, 8))])).toThrow("more tokens than you hold");
    expect(() => checkBuilt(a(m1, m2), [tx(redeemIx(m1.address, 10, 0), redeemIx(m2.address, 0, 7), redeemIx(m1.address, 1, 0))])).toThrow("more instructions than asked for");
  });
});
