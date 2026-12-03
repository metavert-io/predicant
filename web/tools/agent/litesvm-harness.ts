/**
 * LiteSVM harness shared by the agent tests: the compiled Predicant program
 * (target/deploy/predicant.so, from `anchor build`) and the Swig program dumped
 * from devnet:
 *
 *   solana program dump -u devnet swigypWHEksbC64pWKwah1WTeh9JXwx8H1rJHLdbQMB web/tools/agent/fixtures/swig.so
 *
 * PREDICANT_SO and SWIG_SO override the paths. LiteSVM speaks @solana/kit; the
 * app speaks web3.js 1.x, so transactions cross as wire bytes.
 */
import { address, getTransactionDecoder, lamports } from "@solana/kit";
import { ComputeBudgetProgram, Connection, Keypair, LAMPORTS_PER_SOL, PublicKey, Transaction, TransactionInstruction } from "@solana/web3.js";
import { Swig } from "@swig-wallet/classic";
import BN from "bn.js";
import { FailedTransactionMetadata, LiteSVM } from "litesvm";
import { existsSync } from "node:fs";
import { requireBuilt } from "./require-built";
import { fileURLToPath } from "node:url";
import { expect } from "vitest";
import { ChainSource } from "../../src/lib/chain";
import { FEEDS, PROGRAM_ID, TOKEN_PROGRAM } from "../../src/lib/constants";
import { eventId, type EventSpec } from "../../src/lib/eventspec";
import { SWIG_PROGRAM_ID } from "../../src/lib/mandate";
import * as pda from "../../src/lib/pda";
import type { MarketView } from "../../src/lib/types";

const here = (p: string) => fileURLToPath(new URL(p, import.meta.url));
export const PREDICANT_SO = process.env.PREDICANT_SO ?? here("../../../target/deploy/predicant.so");
export const SWIG_SO = process.env.SWIG_SO ?? here("./fixtures/swig.so");
/** Both programs are on disk; tests that need them are skipped otherwise. */
export const programsReady = requireBuilt(existsSync(PREDICANT_SO) && existsSync(SWIG_SO), `${PREDICANT_SO} or ${SWIG_SO}`);

export const USDC = 1_000_000n;

export function mintData(authority: PublicKey, supply: bigint): Uint8Array {
  const d = Buffer.alloc(82);
  d.writeUInt32LE(1, 0);
  authority.toBuffer().copy(d, 4);
  d.writeBigUInt64LE(supply, 36);
  d[44] = 6;
  d[45] = 1;
  return d;
}

export function tokenAccountData(mint: PublicKey, owner: PublicKey, amount: bigint): Uint8Array {
  const d = Buffer.alloc(165);
  mint.toBuffer().copy(d, 0);
  owner.toBuffer().copy(d, 32);
  d.writeBigUInt64LE(amount, 64);
  d[108] = 1; // initialized
  return d;
}

export const addr = (k: PublicKey) => address(k.toBase58());

export class Harness {
  svm = new LiteSVM();
  payer = Keypair.generate();
  constructor() {
    this.svm.addProgramFromFile(addr(PROGRAM_ID), PREDICANT_SO);
    this.svm.addProgramFromFile(addr(SWIG_PROGRAM_ID), SWIG_SO);
    this.airdrop(this.payer.publicKey, 100 * LAMPORTS_PER_SOL);
    const clock = this.svm.getClock();
    clock.unixTimestamp = BigInt(Math.floor(Date.now() / 1000));
    this.svm.setClock(clock);
  }
  airdrop(to: PublicKey, amount: number) {
    this.svm.airdrop(addr(to), lamports(BigInt(amount)));
  }
  slot(): bigint {
    return this.svm.getClock().slot;
  }
  warp(slots: bigint) {
    this.svm.warpToSlot(this.slot() + slots);
    this.svm.expireBlockhash();
  }
  data(k: PublicKey): Uint8Array | null {
    const a = this.svm.getAccount(addr(k));
    return a.exists ? Uint8Array.from(a.data) : null;
  }
  lamports(k: PublicKey): bigint {
    return this.svm.getBalance(addr(k)) ?? 0n;
  }
  tokens(account: PublicKey): bigint {
    const d = this.data(account);
    return d ? Buffer.from(d).readBigUInt64LE(64) : 0n;
  }
  put(k: PublicKey, owner: PublicKey, data: Uint8Array) {
    this.svm.setAccount({ address: addr(k), data, executable: false, lamports: lamports(BigInt(LAMPORTS_PER_SOL)), programAddress: addr(owner), space: BigInt(data.length) });
  }
  send(ixs: TransactionInstruction[], signers: Keypair[]): FailedTransactionMetadata | null {
    const tx = new Transaction();
    tx.recentBlockhash = this.svm.latestBlockhash();
    tx.feePayer = signers[0].publicKey;
    if (!ixs.some((ix) => ix.programId.equals(ComputeBudgetProgram.programId))) tx.add(ComputeBudgetProgram.setComputeUnitLimit({ units: 400_000 }));
    tx.add(...ixs);
    tx.sign(...signers);
    expect(tx.serialize().length).toBeLessThanOrEqual(1232);
    if (process.env.SHOW_SIZES) console.log("tx bytes", tx.serialize().length);
    const res = this.svm.sendTransaction(getTransactionDecoder().decode(tx.serialize()));
    this.svm.expireBlockhash();
    return res instanceof FailedTransactionMetadata ? res : null;
  }
  /** Send a transaction already built and signed elsewhere (as the swarm's executor builds it). */
  sendSigned(tx: Transaction): FailedTransactionMetadata | null {
    const res = this.svm.sendTransaction(getTransactionDecoder().decode(tx.serialize()));
    this.svm.expireBlockhash();
    return res instanceof FailedTransactionMetadata ? res : null;
  }
  ok(ixs: TransactionInstruction[], signers: Keypair[]) {
    const fail = this.send(ixs, signers);
    if (fail) throw new Error(`${fail.err().toString()}\n${fail.meta().logs().join("\n")}`);
  }
  swig(k: PublicKey): Swig {
    const d = this.data(k);
    if (!d) throw new Error("no swig account");
    return Swig.fromRawAccountData(k, d);
  }
  /** ChainSource needs only getAccountInfo to build a create-market transaction. */
  chain(): ChainSource {
    const conn = {
      getAccountInfo: async (k: PublicKey) => {
        const a = this.svm.getAccount(addr(k));
        return a.exists ? { data: Buffer.from(a.data), owner: new PublicKey(a.programAddress), lamports: Number(a.lamports), executable: a.executable } : null;
      },
    } as unknown as Connection;
    return new ChainSource(conn);
  }

  /**
   * Test USDC (5,000 in the payer's account) and an open SOL/USD price market
   * closing in an hour, with the minimum placement fee (0.01) and no clearing reward.
   */
  async priceMarket(): Promise<{ mint: PublicKey; market: MarketView; marketAddr: PublicKey }> {
    const chain = this.chain();
    const mint = Keypair.generate().publicKey;
    this.put(mint, TOKEN_PROGRAM, mintData(this.payer.publicKey, 10_000n * USDC));
    this.put(pda.ata(this.payer.publicKey, mint, TOKEN_PROGRAM), TOKEN_PROGRAM, tokenAccountData(mint, this.payer.publicKey, 5_000n * USDC));
    const spec: EventSpec = {
      version: 1,
      rule: {
        kind: "pyth_price",
        feedId: FEEDS[0].feedIdHex,
        expo: -8,
        mint: FEEDS[0].mint,
        test: { type: "level", cmp: "gte", level: 8_000_000_000n },
        maxConfBps: 100,
        maxDelaySecs: 120,
        witnesses: ["0x" + "11".repeat(20), "0x" + "22".repeat(20), "0x" + "33".repeat(20), "0x" + "44".repeat(20)],
        threshold: 3,
      },
      closeTs: Math.floor(Date.now() / 1000) + 3600,
    };
    const create = await chain.instructions({
      type: "create",
      creator: this.payer.publicKey.toBase58(),
      spec,
      // The minimum placement fee and no clearing reward: the mandate arithmetic is the order plus its fee.
      params: { b: 100n * USDC, initialPriceBps: 5000, feeBps: 100, batchSlots: 10, challengeSlots: 600, keeperBounty: 2n * USDC, maxVault: 0n, witnessFee: 0n, clearReward: 0n, clearReserve: 0n, orderFee: 10_000n },
      collateralMint: mint.toBase58(),
    });
    for (const group of create) this.ok(group, [this.payer]);
    const marketAddr = pda.marketPda(eventId(spec), this.payer.publicKey);
    const market = {
      address: marketAddr.toBase58(),
      creator: this.payer.publicKey.toBase58(),
      opened: false,
      collateral_mint: mint.toBase58(),
      collateral_program: TOKEN_PROGRAM.toBase58(),
      yes_mint: pda.yesMintPda(marketAddr).toBase58(),
      no_mint: pda.noMintPda(marketAddr).toBase58(),
      order_fee: 10_000,
    } as MarketView;
    // A price market opens only after its witnesses' volume check and a recorded
    // opening price. These tests are about mandates, not those checks: write what
    // check_volume and record_open_price would have recorded, then open.
    const coder = chain.program.coder.accounts;
    const raw = this.data(marketAddr)!;
    const acct = coder.decode("market", Buffer.from(raw));
    const now = new BN(Math.floor(Date.now() / 1000));
    Object.assign(acct, { volumeCheckedTs: now, openPrice: new BN(8_000_000_000), openPublishTime: now });
    const encoded = await coder.encode("market", acct);
    const data = new Uint8Array(raw.length);
    data.set(encoded);
    this.put(marketAddr, PROGRAM_ID, data);
    for (const group of await chain.instructions({ type: "open", creator: this.payer.publicKey.toBase58(), market })) this.ok(group, [this.payer]);
    return { mint, market, marketAddr };
  }
}
