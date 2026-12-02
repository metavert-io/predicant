/**
 * The whole mandate flow against the real compiled programs in LiteSVM:
 * the Predicant program (target/deploy/predicant.so, from `anchor build`) and
 * the Swig program dumped from devnet:
 *
 *   solana program dump -u devnet swigypWHEksbC64pWKwah1WTeh9JXwx8H1rJHLdbQMB web/tools/agent/fixtures/swig.so
 *
 * The owner is a P-256 key (what a passkey holds), signing the same Swig
 * messages a passkey would, without the WebAuthn wrapper. Skipped when either
 * program file is missing. Set PREDICANT_SO / SWIG_SO to use other paths.
 */
import { p256 } from "@noble/curves/p256";
import { ComputeBudgetProgram, Connection, Keypair, LAMPORTS_PER_SOL, PublicKey, SystemProgram, Transaction, TransactionInstruction } from "@solana/web3.js";
import {
  Actions,
  createSecp256r1AuthorityInfo,
  createSecp256r1SessionAuthorityInfo,
  getAddAuthorityInstructions,
  getCreateSessionInstructions,
  getCreateSwigInstruction,
  getRemoveAuthorityInstructions,
  getSigningFnForSecp256r1PrivateKey,
  Swig,
} from "@swig-wallet/classic";
import { existsSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { address, getTransactionDecoder, lamports } from "@solana/kit";
import { FailedTransactionMetadata, LiteSVM } from "litesvm";
import { describe, expect, it } from "vitest";
import { ChainSource } from "../../src/lib/chain";
import { ATA_PROGRAM, FEEDS, PROGRAM_ID, SYSTEM_PROGRAM, TOKEN_PROGRAM } from "../../src/lib/constants";
import type { EventSpec } from "../../src/lib/eventspec";
import {
  compressP256,
  configAddressFor,
  mandateActions,
  newSwigId,
  predictedWalletAddress,
  readMandates,
  SOL_ALLOWANCE,
  SWIG_ERRORS,
  swigRefusal,
  SWIG_PROGRAM_ID,
  walletAddressOf,
  wrapForAgent,
} from "../../src/lib/mandate";
import * as pda from "../../src/lib/pda";
import type { MarketView } from "../../src/lib/types";

const here = (p: string) => fileURLToPath(new URL(p, import.meta.url));
const PREDICANT_SO = process.env.PREDICANT_SO ?? here("../../../target/deploy/predicant.so");
const SWIG_SO = process.env.SWIG_SO ?? here("./fixtures/swig.so");
const ready = existsSync(PREDICANT_SO) && existsSync(SWIG_SO);

const USDC = 1_000_000n;

function mintData(authority: PublicKey, supply: bigint): Uint8Array {
  const d = Buffer.alloc(82);
  d.writeUInt32LE(1, 0);
  authority.toBuffer().copy(d, 4);
  d.writeBigUInt64LE(supply, 36);
  d[44] = 6;
  d[45] = 1;
  return d;
}

function tokenAccountData(mint: PublicKey, owner: PublicKey, amount: bigint): Uint8Array {
  const d = Buffer.alloc(165);
  mint.toBuffer().copy(d, 0);
  owner.toBuffer().copy(d, 32);
  d.writeBigUInt64LE(amount, 64);
  d[108] = 1; // initialized
  return d;
}

function tokenAmount(h: Harness, account: PublicKey): bigint {
  const d = h.data(account);
  return d ? Buffer.from(d).readBigUInt64LE(64) : 0n;
}

const addr = (k: PublicKey) => address(k.toBase58());

/** LiteSVM speaks @solana/kit; the app speaks web3.js 1.x. Transactions cross as wire bytes. */
class Harness {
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
  put(k: PublicKey, owner: PublicKey, data: Uint8Array) {
    this.svm.setAccount({ address: addr(k), data, executable: false, lamports: lamports(BigInt(LAMPORTS_PER_SOL)), programAddress: addr(owner), space: BigInt(data.length) });
  }
  send(ixs: TransactionInstruction[], signers: Keypair[]): FailedTransactionMetadata | null {
    const tx = new Transaction();
    tx.recentBlockhash = this.svm.latestBlockhash();
    tx.feePayer = signers[0].publicKey;
    if (!ixs.some((ix) => ix.programId.equals(ComputeBudgetProgram.programId))) tx.add(ComputeBudgetProgram.setComputeUnitLimit({ units: 1_400_000 }));
    tx.add(...ixs);
    tx.sign(...signers);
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
}

function ataIx(payer: PublicKey, owner: PublicKey, mint: PublicKey): TransactionInstruction {
  return new TransactionInstruction({
    programId: ATA_PROGRAM,
    keys: [
      { pubkey: payer, isSigner: true, isWritable: true },
      { pubkey: pda.ata(owner, mint, TOKEN_PROGRAM), isSigner: false, isWritable: true },
      { pubkey: owner, isSigner: false, isWritable: false },
      { pubkey: mint, isSigner: false, isWritable: false },
      { pubkey: SYSTEM_PROGRAM, isSigner: false, isWritable: false },
      { pubkey: TOKEN_PROGRAM, isSigner: false, isWritable: false },
    ],
    data: Buffer.from([1]),
  });
}

describe.skipIf(!ready)("agent mandate in LiteSVM (Predicant + Swig programs)", () => {
  it("an agent trades within its budget, is refused beyond it, after expiry and after revocation", async () => {
    const h = new Harness();
    const chain = h.chain();

    // Test USDC and a market (SOL/USD price rule, closes in an hour).
    const mint = Keypair.generate().publicKey;
    h.put(mint, TOKEN_PROGRAM, mintData(h.payer.publicKey, 10_000n * USDC));
    h.put(pda.ata(h.payer.publicKey, mint, TOKEN_PROGRAM), TOKEN_PROGRAM, tokenAccountData(mint, h.payer.publicKey, 5_000n * USDC));
    const feed = FEEDS[0];
    const spec: EventSpec = {
      version: 1,
      rule: { kind: "pyth_price", feedId: feed.feedIdHex, cmp: "gte", threshold: 8_000_000_000n, expo: -8, maxConfBps: 100, maxDelaySecs: 60 },
      closeTs: Math.floor(Date.now() / 1000) + 3600,
    };
    const create = await chain.instructions({
      type: "create",
      creator: h.payer.publicKey.toBase58(),
      spec,
      params: { b: 100n * USDC, initialPriceBps: 5000, feeBps: 100, batchSlots: 10, challengeSlots: 20, keeperBounty: 2n * USDC, maxVault: 0n },
      collateralMint: mint.toBase58(),
    });
    for (const group of create) h.ok(group, [h.payer]);
    const marketAddr = pda.marketPda((await import("../../src/lib/eventspec")).eventId(spec), h.payer.publicKey);
    const market = {
      address: marketAddr.toBase58(),
      collateral_mint: mint.toBase58(),
      collateral_program: TOKEN_PROGRAM.toBase58(),
      yes_mint: pda.yesMintPda(marketAddr).toBase58(),
      no_mint: pda.noMintPda(marketAddr).toBase58(),
    } as MarketView;

    // The owner's passkey stand-in: a P-256 key, signing what a passkey signs.
    const ownerSecret = p256.utils.randomPrivateKey();
    const ownerPub = compressP256(p256.getPublicKey(ownerSecret, false));
    const ownerSign = getSigningFnForSecp256r1PrivateKey(ownerSecret);

    // 1. Create the wallet (no passkey prompt), its USDC account and a SOL deposit, in one transaction.
    const id = newSwigId();
    const config = configAddressFor(id);
    const predicted = await predictedWalletAddress(config);
    h.ok(
      [
        await getCreateSwigInstruction({ payer: h.payer.publicKey, id, actions: Actions.set().all().get(), authorityInfo: createSecp256r1AuthorityInfo(ownerPub) }),
        SystemProgram.transfer({ fromPubkey: h.payer.publicKey, toPubkey: predicted, lamports: 60_000_000 }),
        ataIx(h.payer.publicKey, predicted, mint),
      ],
      [h.payer],
    );
    let swig = h.swig(config);
    const wallet = await walletAddressOf(swig);
    expect(wallet.toBase58()).toBe(predicted.toBase58());
    const walletUsdc = pda.ata(wallet, mint, TOKEN_PROGRAM);
    // Fund it with 100 test USDC.
    h.put(walletUsdc, TOKEN_PROGRAM, tokenAccountData(mint, wallet, 100n * USDC));

    // 2. The passkey adds the mandate role: Predicant only, 5 USDC.
    const agent = Keypair.generate();
    h.airdrop(agent.publicKey, LAMPORTS_PER_SOL);
    h.ok(
      await getAddAuthorityInstructions(swig, 0, createSecp256r1SessionAuthorityInfo(ownerPub, 1_000_000n), mandateActions({ mint, budget: 5n * USDC }), {
        payer: h.payer.publicKey,
        signingFn: ownerSign,
        currentSlot: h.slot(),
      }),
      [h.payer],
    );
    swig = h.swig(config);
    const roleId = swig.roles[swig.roles.length - 1].id;

    // 3. The passkey approves the agent's key as the session key for 1,000 slots.
    h.ok(
      await getCreateSessionInstructions(swig, roleId, agent.publicKey, 1_000n, { payer: h.payer.publicKey, signingFn: ownerSign, currentSlot: h.slot() }),
      [h.payer],
    );
    swig = h.swig(config);
    let [m] = readMandates(swig, mint);
    expect(m.agent).toBe(agent.publicKey.toBase58());
    expect(m.remaining).toBe(5n * USDC);
    expect(m.usesPredicant).toBe(true);
    expect(m.expirySlot).toBeGreaterThan(h.slot());

    const order = async (limit: bigint, batchId: number) => {
      const [[ix]] = await chain.instructions({
        type: "order",
        owner: wallet.toBase58(),
        market,
        batchId,
        side: "yes",
        action: "buy",
        shares: limit,
        limit,
        slippageBps: 100,
      });
      return wrapForAgent(h.swig(config), agent.publicKey, [ix]);
    };

    /** The transaction failed inside the Swig program (not in Predicant) and nothing moved. */
    const refusedBySwig = (fail: FailedTransactionMetadata | null, code: number) => {
      expect(fail).not.toBeNull();
      const logs = fail!.meta().logs().join("\n");
      if (process.env.SHOW_LOGS) console.log(logs);
      expect(logs).toContain(`Program ${SWIG_PROGRAM_ID.toBase58()} failed: custom program error: 0x${code.toString(16)}`);
      expect(swigRefusal(logs)).toBeTruthy();
    };

    // Over budget: 6 USDC with 5 allowed. Predicant accepts the order, then Swig refuses the spend; nothing moves.
    const before = h.lamports(wallet);
    refusedBySwig(h.send(await order(6n * USDC, 0), [agent]), SWIG_ERRORS.overBudget);
    expect(tokenAmount(h, walletUsdc)).toBe(100n * USDC);

    // Within budget: 4 USDC, opening batch 0. The wallet pays the batch's refundable rent.
    h.ok(await order(4n * USDC, 0), [agent]);
    expect(tokenAmount(h, walletUsdc)).toBe(96n * USDC);
    const rent = before - h.lamports(wallet);
    expect(rent).toBeGreaterThan(0n);
    [m] = readMandates(h.swig(config), mint);
    expect(m.remaining).toBe(1n * USDC);
    expect(m.solRemaining).toBe(SOL_ALLOWANCE - rent);

    // A second order over what is left (2 > 1), joining the open batch, is refused.
    refusedBySwig(h.send(await order(2n * USDC, 0), [agent]), SWIG_ERRORS.overBudget);

    // A plain token transfer out of the wallet is refused (only Predicant is allowed).
    const thief = Keypair.generate().publicKey;
    const transfer = new TransactionInstruction({
      programId: TOKEN_PROGRAM,
      keys: [
        { pubkey: walletUsdc, isSigner: false, isWritable: true },
        { pubkey: pda.ata(thief, mint, TOKEN_PROGRAM), isSigner: false, isWritable: true },
        { pubkey: wallet, isSigner: true, isWritable: false },
      ],
      data: Buffer.concat([Buffer.from([3]), Buffer.from(new BigUint64Array([1n]).buffer)]),
    });
    h.ok([ataIx(h.payer.publicKey, thief, mint)], [h.payer]);
    refusedBySwig(h.send(await wrapForAgent(h.swig(config), agent.publicKey, [transfer]), [agent]), SWIG_ERRORS.programNotAllowed);
    expect(tokenAmount(h, walletUsdc)).toBe(96n * USDC);

    // After the session expires the agent is refused, even within budget (batch 0 has closed; 1 opens next).
    h.warp(1_100n);
    refusedBySwig(h.send(await order(1n * USDC, 1), [agent]), SWIG_ERRORS.expired);

    // The passkey renews the session: the same order now goes through, and the budget is used up.
    h.ok(
      await getCreateSessionInstructions(h.swig(config), roleId, agent.publicKey, 1_000n, { payer: h.payer.publicKey, signingFn: ownerSign, currentSlot: h.slot() }),
      [h.payer],
    );
    h.ok(await order(1n * USDC, 1), [agent]);
    expect(readMandates(h.swig(config), mint)[0].remaining).toBe(0n);

    // Revoke with the passkey: the role is gone.
    h.ok(
      await getRemoveAuthorityInstructions(h.swig(config), 0, roleId, { payer: h.payer.publicKey, signingFn: ownerSign, currentSlot: h.slot() }),
      [h.payer],
    );
    expect(readMandates(h.swig(config), mint)).toHaveLength(0);
    await expect(order(1n * USDC, 1)).rejects.toThrow(/no mandate/);
  });
});
