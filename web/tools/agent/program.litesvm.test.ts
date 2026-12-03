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
import { requireBuilt } from "./require-built";
import { fileURLToPath } from "node:url";
import { sha256 } from "@noble/hashes/sha2";
import { afterEach, describe, expect, it, vi } from "vitest";
import { CreateParams, upfrontCost } from "../../src/lib/actions";
import { ChainSource } from "../../src/lib/chain";
import { maxBuyLimit, quote } from "../../src/lib/clearing";
import { FEEDS, PRICE_UPDATE_V2_DISCRIMINATOR, PROGRAM_ID, PYTH_RECEIVER, TOKEN_PROGRAM } from "../../src/lib/constants";
import { bytesToHex, eventId, hexToBytes, statementDigest, type EventSpec } from "../../src/lib/eventspec";
import type { CheckJson } from "../../src/lib/types";
import { opening } from "../../src/lib/lmsr";
import * as pda from "../../src/lib/pda";
import { espnTemplate, signDigest, witnessAddressOf } from "../../src/lib/webproof";

const here = (p: string) => fileURLToPath(new URL(p, import.meta.url));
const PREDICANT_SO = process.env.PREDICANT_SO ?? here("../../../target/deploy/predicant.so");
const ready = requireBuilt(existsSync(PREDICANT_SO), PREDICANT_SO);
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
    // Pyth's SOL/USD at $146.37 ± 0.05, published 5 s ago: opening values the witnesses' stake with it.
    const sol = FEEDS.find((f) => f.symbol === "SOL/USD")!;
    const px = Buffer.alloc(134);
    Buffer.from(PRICE_UPDATE_V2_DISCRIMINATOR).copy(px, 0);
    px[40] = 1; // Full
    Buffer.from(hexToBytes(sol.feedIdHex)).copy(px, 41);
    px.writeBigInt64LE(14_637_000_000n, 73);
    px.writeBigUInt64LE(5_000_000n, 81);
    px.writeInt32LE(-8, 89);
    px.writeBigInt64LE(BigInt(now - 5), 93);
    px.writeBigInt64LE(BigInt(now - 6), 101);
    h.put(new PublicKey(sol.account), PYTH_RECEIVER, px);

    // A game that starts in an hour: trading closes at the start, readings count from 2.5 hours after it.
    const closeTs = now + 3600;
    const d = espnTemplate({ sport: "basketball", league: "nba", event: "401705123", team: "BOS" });
    const spec: EventSpec = {
      version: 1,
      closeTs,
      rule: { kind: "web_proof", sources: d.sources, sourcesNeeded: 1, witnesses, threshold: 3, maxAgeSecs: d.maxAgeSecs, graceSecs: d.graceSecs, mode: d.mode, observeAfter: closeTs + 9_000 },
    };
    const params: CreateParams = {
      b: 100n * USDC,
      initialPriceBps: 5000,
      feeBps: 200,
      batchSlots: 10,
      challengeSlots: 600,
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
    // Its money is capped at 20× the three least-staked witnesses' 3 SOL at $146.32 (price less confidence): $8,779.20.
    expect(view.stake_cap).toMatchObject({ multiple: 20, quorum_stake_lamports: 3 * LAMPORTS_PER_SOL, cap: 8_779_200_000 });
    expect(view.max_vault).toBe(8_779_200_000);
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

  afterEach(() => vi.unstubAllGlobals());

  it("opens a price market the way the create page does: create, volume check, opening price from Pyth, open", async () => {
    const h = new Harness();
    const me = h.payer.publicKey;
    const now = Math.floor(Date.now() / 1000);
    const feed = FEEDS[0];

    const mint = Keypair.generate().publicKey;
    h.put(mint, TOKEN_PROGRAM, mintData(me, 10_000n * USDC));
    const myUsdc = pda.ata(me, mint, TOKEN_PROGRAM);
    h.put(myUsdc, TOKEN_PROGRAM, tokenAccountData(mint, me, 5_000n * USDC));

    // Four registered witnesses whose keys this test holds; they answer through a stubbed fetch.
    const keys = [0, 1, 2, 3].map((i) => sha256(new TextEncoder().encode(`price-test-witness-${i}`)));
    const witnesses = keys.map(witnessAddressOf);
    const probe = h.chain();
    const registry: Array<{ pubkey: PublicKey; account: { data: Buffer; owner: PublicKey; lamports: number; executable: boolean } }> = [];
    for (const [i, w] of witnesses.entries()) {
      const data = await probe.program.coder.accounts.encode("witness", {
        address: Array.from(hexToBytes(w)),
        operator: Keypair.generate().publicKey,
        bump: 255,
        name: `Witness ${i}`,
        endpoint: `https://w${i}.example`,
        stake: new BN(LAMPORTS_PER_SOL),
        registeredSlot: new BN(i),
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
      registry.push({ pubkey: pda.witnessPda(w), account: { data: padded, owner: PROGRAM_ID, lamports: LAMPORTS_PER_SOL, executable: false } });
    }
    // The browser's reads: accounts from LiteSVM, the witness registry, the clock.
    const chain = new ChainSource({
      getAccountInfo: async (k: PublicKey) => {
        const a = h.svm.getAccount(addr(k));
        return a.exists ? { data: Buffer.from(a.data), owner: new PublicKey(a.programAddress), lamports: Number(a.lamports), executable: a.executable } : null;
      },
      getProgramAccounts: async () => registry,
    } as unknown as Connection);

    // Pyth's sponsored SOL/USD account: a fully verified update published 5 s ago at $146.37.
    const pythPrice = 14_637_000_000n;
    const putPyth = (publishTime: number) => {
      const d = Buffer.alloc(134);
      Buffer.from(PRICE_UPDATE_V2_DISCRIMINATOR).copy(d, 0);
      d[40] = 1; // Full
      Buffer.from(hexToBytes(feed.feedIdHex)).copy(d, 41);
      d.writeBigInt64LE(pythPrice, 73);
      d.writeBigUInt64LE(5_000_000n, 81);
      d.writeInt32LE(-8, 89);
      d.writeBigInt64LE(BigInt(publishTime), 93);
      d.writeBigInt64LE(BigInt(publishTime - 1), 101);
      h.put(new PublicKey(feed.account), PYTH_RECEIVER, d);
    };
    putPyth(now - 5);

    // Each witness reads CoinGecko: a day's volume of ~$294M and a price near Pyth's
    // (witness 3 is 6% off, so it can't be one of the price readings).
    const prices = ["146.40", "146.21", "146.9", "155.20"];
    let answered = 0;
    vi.stubGlobal("fetch", async (input: string, init: { body: string }) => {
      const i = Number(/w(\d)\.example/.exec(String(input))![1]);
      const { url, check } = JSON.parse(init.body) as { url: string; check: CheckJson };
      const volume = check.type === "json" && check.select.type === "pointer" && check.select.pointer.endsWith("usd_24h_vol");
      const statement = { url, check, fetchedAt: now - 3 + i, httpStatus: 200, contentSha256: "ab".repeat(32), extracted: volume ? "294010286.63858014" : prices[i], result: 1 };
      const signature = bytesToHex(signDigest(keys[i], statementDigest(statement)));
      answered++;
      return new Response(
        JSON.stringify({ statement: { version: 2, url, fetched_at: statement.fetchedAt, http_status: 200, content_sha256: statement.contentSha256, extracted: statement.extracted, result: 1 }, signature: `0x${signature}`, reason: "" }),
        { status: 200, headers: { "content-type": "application/json" } },
      );
    });

    const spec: EventSpec = {
      version: 1,
      closeTs: now + 3600,
      rule: { kind: "pyth_price", feedId: feed.feedIdHex, expo: -8, mint: feed.mint, test: { type: "move", bps: 500 }, maxConfBps: 100, maxDelaySecs: 120, witnesses, threshold: 3 },
    };
    const params: CreateParams = { b: 100n * USDC, initialPriceBps: 5000, feeBps: 200, batchSlots: 10, challengeSlots: 600, keeperBounty: 2n * USDC, maxVault: 0n, witnessFee: 0n, clearReward: 10_000n, clearReserve: 1n * USDC, orderFee: 10_000n };
    const before = h.tokens(myUsdc);
    const created = await chain.instructions({ type: "create", creator: me.toBase58(), spec, params, collateralMint: mint.toBase58() });
    expect(created).toHaveLength(1); // a price market is created alone
    for (const group of created) h.ok(group);
    const market = pda.marketPda(eventId(spec), me);
    const view = () => chain.decodeMarket(market, h.data(market)!, 0);
    expect(view()).toMatchObject({ opened: false, volume_checked_ts: 0, open_publish_time: 0 });
    expect(h.tokens(myUsdc)).toBe(before);

    // Opening before the checks is refused.
    const early = await chain.instructions({ type: "open", creator: me.toBase58(), market: view() });
    expect(h.logs(h.send(early[0]))).toMatch(/VolumeNotChecked|daily volume/);

    // 2. The volume check: three of the four witnesses' readings.
    for (const group of await chain.instructions({ type: "check_volume", submitter: me.toBase58(), market: view() })) h.ok(group);
    expect(answered).toBe(4);
    expect(view().volume_checked_ts).toBe(now - 3);

    // 3. The opening price: Pyth's price, with the three witnesses within 2% of it.
    for (const group of await chain.instructions({ type: "open_price", submitter: me.toBase58(), market: view() })) h.ok(group);
    expect(view()).toMatchObject({ open_price: pythPrice.toString(), open_price_display: "146.37", open_publish_time: now - 5 });

    // 4. Open: the creator funds it and trading starts.
    for (const group of await chain.instructions({ type: "open", creator: me.toBase58(), market: view() })) h.ok(group);
    expect(view().opened).toBe(true);
    expect(view().rule_text).toContain("at least 5.00% above its opening price");
    expect(before - h.tokens(myUsdc)).toBe(upfrontCost(BigInt(opening(Number(params.b), params.initialPriceBps).subsidy), params, 0));

    // A stale Pyth account is refused before anything is sent.
    const spec2: EventSpec = { ...spec, closeTs: spec.closeTs + 1 };
    for (const group of await chain.instructions({ type: "create", creator: me.toBase58(), spec: spec2, params, collateralMint: mint.toBase58() })) h.ok(group);
    const market2 = chain.decodeMarket(pda.marketPda(eventId(spec2), me), h.data(pda.marketPda(eventId(spec2), me))!, 0);
    putPyth(now - 300);
    await expect(chain.instructions({ type: "open_price", submitter: me.toBase58(), market: market2 })).rejects.toThrow(/seconds ago/);
    // Only two witnesses agree with a Pyth price of $146.37 once a second one is far off: not enough.
    putPyth(now - 5);
    prices[2] = "160";
    await expect(chain.instructions({ type: "open_price", submitter: me.toBase58(), market: market2 })).rejects.toThrow(/needs 3 witnesses/);
  });
});
