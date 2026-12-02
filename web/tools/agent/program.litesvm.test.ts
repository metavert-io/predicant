/**
 * The web app's own transactions against the compiled Predicant program in
 * LiteSVM (target/deploy/predicant.so, from `anchor build`): a web-proof
 * market created and funded the way the create page builds it (observe_after,
 * witness pay, clearing reserve, placement fee, listed witnesses' accounts),
 * then orders as the order ticket builds them (placement fee on buys and
 * sells, the buy-limit cap, the pre-close halt). Skipped when the program file
 * is missing (PREDICANT_SO overrides the path).
 */
import { address, getTransactionDecoder, lamports } from "@solana/kit";
import { ComputeBudgetProgram, Connection, Keypair, LAMPORTS_PER_SOL, PublicKey, Transaction, TransactionInstruction } from "@solana/web3.js";
import BN from "bn.js";
import { FailedTransactionMetadata, LiteSVM } from "litesvm";
import { existsSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { CreateParams, upfrontCost } from "../../src/lib/actions";
import { ChainSource } from "../../src/lib/chain";
import { maxBuyLimit, quote } from "../../src/lib/clearing";
import { PROGRAM_ID, TOKEN_PROGRAM } from "../../src/lib/constants";
import { eventId, type EventSpec } from "../../src/lib/eventspec";
import { opening } from "../../src/lib/lmsr";
import * as pda from "../../src/lib/pda";
import { espnTemplate } from "../../src/lib/webproof";

const here = (p: string) => fileURLToPath(new URL(p, import.meta.url));
const PREDICANT_SO = process.env.PREDICANT_SO ?? here("../../../target/deploy/predicant.so");
const ready = existsSync(PREDICANT_SO);
const USDC = 1_000_000n;
const addr = (k: PublicKey) => address(k.toBase58());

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
  d[108] = 1;
  return d;
}

class Harness {
  svm = new LiteSVM();
  payer = Keypair.generate();
  constructor() {
    this.svm.addProgramFromFile(addr(PROGRAM_ID), PREDICANT_SO);
    this.svm.airdrop(addr(this.payer.publicKey), lamports(BigInt(100 * LAMPORTS_PER_SOL)));
    this.setTime(Math.floor(Date.now() / 1000));
  }
  setTime(ts: number) {
    const clock = this.svm.getClock();
    clock.unixTimestamp = BigInt(ts);
    this.svm.setClock(clock);
  }
  data(k: PublicKey): Buffer | null {
    const a = this.svm.getAccount(addr(k));
    return a.exists ? Buffer.from(a.data) : null;
  }
  tokens(k: PublicKey): bigint {
    return this.data(k)?.readBigUInt64LE(64) ?? 0n;
  }
  put(k: PublicKey, owner: PublicKey, data: Uint8Array) {
    this.svm.setAccount({ address: addr(k), data, executable: false, lamports: lamports(BigInt(LAMPORTS_PER_SOL)), programAddress: addr(owner), space: BigInt(data.length) });
  }
  send(ixs: TransactionInstruction[]): FailedTransactionMetadata | null {
    const tx = new Transaction();
    tx.recentBlockhash = this.svm.latestBlockhash();
    tx.feePayer = this.payer.publicKey;
    if (!ixs.some((ix) => ix.programId.equals(ComputeBudgetProgram.programId))) tx.add(ComputeBudgetProgram.setComputeUnitLimit({ units: 400_000 }));
    tx.add(...ixs);
    tx.sign(this.payer);
    expect(tx.serialize().length).toBeLessThanOrEqual(1232);
    const res = this.svm.sendTransaction(getTransactionDecoder().decode(tx.serialize()));
    this.svm.expireBlockhash();
    return res instanceof FailedTransactionMetadata ? res : null;
  }
  ok(ixs: TransactionInstruction[]) {
    const fail = this.send(ixs);
    if (fail) throw new Error(`${fail.err().toString()}\n${fail.meta().logs().join("\n")}`);
  }
  logs(fail: FailedTransactionMetadata | null): string {
    expect(fail).not.toBeNull();
    return fail!.meta().logs().join("\n");
  }
  chain(): ChainSource {
    const conn = {
      getAccountInfo: async (k: PublicKey) => {
        const d = this.data(k);
        const a = this.svm.getAccount(addr(k));
        return d && a.exists ? { data: d, owner: new PublicKey(a.programAddress), lamports: Number(a.lamports), executable: a.executable } : null;
      },
    } as unknown as Connection;
    return new ChainSource(conn);
  }
}

describe.skipIf(!ready)("the app's transactions against the program (LiteSVM)", () => {
  it("creates a 3-of-4 web-proof market with witness pay and fees, then trades with the placement fee, the limit cap and the pre-close halt", async () => {
    const h = new Harness();
    const chain = h.chain();
    const me = h.payer.publicKey;
    const now = Math.floor(Date.now() / 1000);

    const mint = Keypair.generate().publicKey;
    h.put(mint, TOKEN_PROGRAM, mintData(me, 10_000n * USDC));
    const myUsdc = pda.ata(me, mint, TOKEN_PROGRAM);
    h.put(myUsdc, TOKEN_PROGRAM, tokenAccountData(mint, me, 5_000n * USDC));

    // Four registered witnesses (written straight into their accounts).
    const witnesses = ["a1", "b2", "c3", "d4"].map((x) => "0x" + x.repeat(20));
    const operator = Keypair.generate().publicKey;
    for (const w of witnesses) {
      const data = await chain.program.coder.accounts.encode("witness", {
        address: Array.from(Buffer.from(w.slice(2), "hex")),
        operator,
        bump: 255,
        name: "Test witness",
        endpoint: "https://w.example",
        stake: new BN(LAMPORTS_PER_SOL),
        registeredSlot: new BN(0),
        unbondAtSlot: new BN(0),
        slashed: false,
        attestations: new BN(0),
        lastAttestedSlot: new BN(0),
        obligationsUntil: new BN(0),
        maxObligationSecs: 0,
      });
      const padded = Buffer.alloc(400);
      data.copy(padded);
      h.put(pda.witnessPda(w), PROGRAM_ID, padded);
    }

    // A game that starts in an hour: trading closes at the start, readings count from 2.5 hours after it.
    const closeTs = now + 3600;
    const d = espnTemplate({ sport: "basketball", league: "nba", event: "401705123", team: "BOS" });
    const spec: EventSpec = {
      version: 1,
      closeTs,
      rule: { kind: "web_proof", url: d.url, check: d.check, witnesses, threshold: 3, maxAgeSecs: d.maxAgeSecs, graceSecs: d.graceSecs, mode: d.mode, observeAfter: closeTs + 9_000 },
    };
    const params: CreateParams = {
      b: 100n * USDC,
      initialPriceBps: 5000,
      feeBps: 200,
      batchSlots: 10,
      challengeSlots: 300,
      keeperBounty: 2n * USDC,
      maxVault: 0n,
      witnessFee: 250_000n,
      clearReward: 10_000n,
      clearReserve: 1n * USDC,
      orderFee: 10_000n,
    };
    const before = h.tokens(myUsdc);
    for (const group of await chain.instructions({ type: "create", creator: me.toBase58(), spec, params, collateralMint: mint.toBase58() })) h.ok(group);
    const market = pda.marketPda(eventId(spec), me);
    const subsidy = BigInt(opening(Number(params.b), params.initialPriceBps).subsidy);
    // The creator pays exactly what the create page says: subsidy + bounty + witness budget + clearing reserve.
    expect(before - h.tokens(myUsdc)).toBe(upfrontCost(subsidy, params, witnesses.length));

    const view = chain.decodeMarket(market, h.data(market)!, 0);
    expect(view).toMatchObject({ witness_fee: 250_000, witness_budget: 1_000_000, clear_reward: 10_000, clear_budget: 1_000_000, order_fee: 10_000 });
    expect(view.rule).toMatchObject({ threshold: 3, fault_tolerance: 1, challenge_threshold: 2, observe_after: closeTs + 9_000 });
    // Each listed witness now carries the market's obligation.
    const w0 = chain.decodeWitness(pda.witnessPda(witnesses[0]), h.data(pda.witnessPda(witnesses[0]))!);
    expect(w0.obligations_until).toBeGreaterThan(closeTs + d.graceSecs);

    // A buy, as the order ticket quotes it: the wallet pays the limit plus the placement fee.
    const q = quote({ qYes: 0, qNo: 0, b: Number(params.b) }, [], params.feeBps, "yes", "buy", 10n * USDC, 200)!;
    let had = h.tokens(myUsdc);
    h.ok(await chain.instructions({ type: "order", owner: me.toBase58(), market: view, batchId: 0, side: "yes", action: "buy", shares: q.shares, limit: q.suggestedLimit, slippageBps: 200 }).then((g) => g[0]));
    expect(had - h.tokens(myUsdc)).toBe(q.suggestedLimit + params.orderFee);

    // A buy limit above shares + shares/50 + 1 is refused (BadLimit).
    const over = await chain.instructions({ type: "order", owner: me.toBase58(), market: view, batchId: 0, side: "yes", action: "buy", shares: 2n * USDC, limit: maxBuyLimit(2n * USDC) + 1n, slippageBps: 0 });
    expect(h.logs(h.send(over[0]))).toMatch(/BadLimit|buy limit/);

    // Make YES + NO pairs, then sell YES: the sell pays the placement fee from the owner's collateral account.
    h.ok(await chain.instructions({ type: "sets", owner: me.toBase58(), market: view, amount: 5n * USDC, mint: true }).then((g) => g[0]));
    had = h.tokens(myUsdc);
    h.ok(await chain.instructions({ type: "order", owner: me.toBase58(), market: view, batchId: 0, side: "yes", action: "sell", shares: 2n * USDC, limit: 0n, slippageBps: 0 }).then((g) => g[0]));
    expect(had - h.tokens(myUsdc)).toBe(params.orderFee);
    // Built without that account (as the v1 SDK/gateway builder does), the program refuses it.
    const bare = await chain.instructions({ type: "order", owner: me.toBase58(), market: { ...view, order_fee: 0 }, batchId: 0, side: "yes", action: "sell", shares: 1n * USDC, limit: 0n, slippageBps: 0 });
    expect(h.logs(h.send(bare[0]))).toMatch(/WrongOwner/);

    // Orders stop 15 seconds before close.
    h.setTime(closeTs - 10);
    const late = await chain.instructions({ type: "order", owner: me.toBase58(), market: view, batchId: 0, side: "no", action: "buy", shares: 1n * USDC, limit: 1n * USDC, slippageBps: 0 });
    expect(h.logs(h.send(late[0]))).toMatch(/TradingClosed|closed/i);
  });
});
