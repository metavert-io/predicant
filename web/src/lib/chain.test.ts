import { BN } from "@anchor-lang/core";
import { Connection, Keypair, PublicKey, Transaction } from "@solana/web3.js";
import { describe, expect, it } from "vitest";
import { ChainSource, parsePriceUpdate } from "./chain";
import { FEEDS, PRICE_UPDATE_V2_DISCRIMINATOR, PROGRAM_ID, TOKEN_2022_PROGRAM, TOKEN_PROGRAM } from "./constants";
import { hexToBytes } from "./eventspec";
import { opening, priceYes } from "./lmsr";
import * as pda from "./pda";
import { isTied, stakePayouts } from "./payouts";
import type { MarketView } from "./types";

// No network: the instructions tested here need no RPC reads.
const chain = new ChainSource(new Connection("http://127.0.0.1:9"));
const creator = Keypair.generate().publicKey;
const collateral = Keypair.generate().publicKey;
const market = Keypair.generate().publicKey;
const o = opening(100_000_000, 6200);

function marketAccount() {
  const feed = FEEDS[0];
  return {
    version: 1,
    bump: 254,
    eventId: Array.from({ length: 32 }, (_, i) => i),
    creator,
    rule: { pythPrice: { feedId: Array.from(hexToBytes(feed.feedIdHex)), cmp: { gte: {} }, threshold: new BN(8_000_000_000), expo: -8, maxConfBps: 100, maxDelaySecs: 60 } },
    closeTs: new BN(1_796_000_000),
    createdTs: new BN(1_795_990_000),
    createdSlot: new BN(1000),
    opened: true,
    collateralMint: collateral,
    collateralDecimals: 6,
    collateralProgram: TOKEN_PROGRAM,
    yesMint: pda.yesMintPda(market),
    noMint: pda.noMintPda(market),
    b: new BN(100_000_000),
    qYes: new BN(o.qYes),
    qNo: new BN(o.qNo),
    subsidy: new BN(o.subsidy),
    initialPriceBps: 6200,
    pendingYes: new BN(0),
    pendingNo: new BN(0),
    feeBps: 100,
    batchSlots: 10,
    challengeSlots: 150,
    keeperBounty: new BN(2_000_000),
    maxVault: new BN("18446744073709551615"),
    escrowReserved: new BN(2_000_000),
    escrowedBuys: new BN(0),
    nextBatchId: new BN(4),
    openBatchCloseSlot: new BN(5000),
    openBatchLive: true,
    nextToClear: new BN(3),
    status: 0,
    outcome: 0,
    hasObservation: false,
    obsValue: new BN(0),
    obsPublishTime: new BN(0),
    obsSlot: new BN(0),
    obsBy: PublicKey.default,
    challengeEndSlot: new BN(0),
    settledSlot: new BN(0),
    disputeRound: 0,
    proposedOutcome: 0,
    currentBond: new BN(0),
    voteCommitEndSlot: new BN(0),
    voteRevealEndSlot: new BN(0),
    votes: [new BN(0), new BN(0), new BN(0), new BN(0)],
    totalStake: new BN(0),
    bondTotals: [new BN(0), new BN(0), new BN(0), new BN(0)],
    volume: new BN(123_000_000),
    trades: new BN(14),
    tied: false,
  };
}

describe("direct-to-chain decoding", () => {
  it("decodes a Market account into the gateway's MarketView shape", async () => {
    const data = await chain.program.coder.accounts.encode("market", marketAccount());
    const v = chain.decodeMarket(market, data, 4321, { vault: 190_000_000, openBatchOrders: 2 });
    expect(v.rule_kind).toBe("pyth_price");
    expect(v.rule.feed_symbol).toBe("SOL/USD");
    expect(v.rule.threshold_display).toBe("80.00");
    expect(v.title).toBe("SOL/USD ≥ 80.00 at 2026-11-30 00:53:20 UTC");
    expect(v.status).toBe("trading");
    expect(v.price_yes).toBeCloseTo(priceYes({ qYes: o.qYes, qNo: o.qNo, b: 100_000_000 }), 12);
    expect(v.price_yes).toBeCloseTo(0.62, 6);
    expect(v.open_batch).toEqual({ id: 3, close_slot: 5000, orders: 2 });
    expect(v.vault_balance).toBe(190_000_000);
    expect(v.collateral_program).toBe(TOKEN_PROGRAM.toBase58());
    expect(v.slot).toBe(4321);
  });

  it("decodes a Batch account with its orders", async () => {
    const owner = Keypair.generate().publicKey;
    const data = await chain.program.coder.accounts.encode("batch", {
      market,
      id: new BN(3),
      bump: 255,
      openedBy: owner,
      openSlot: new BN(4990),
      closeSlot: new BN(5000),
      status: 1,
      clearedSlot: new BN(5002),
      clearedBy: owner,
      priceYesE12: new BN("653191545455"),
      priceNoE12: new BN(0),
      claimed: 0,
      orders: [{ owner, side: 1, isBuy: true, shares: new BN(25_000_000), limit: new BN(16_658_017), state: 1, amount: new BN(16_329_789), fee: new BN(163_298) }],
    });
    const b = chain.decodeBatch(pda.batchPda(market, 3), data);
    expect(b.status).toBe("cleared");
    expect(b.price_yes).toBeCloseTo(0.653191545455, 12);
    expect(b.price_no).toBeNull();
    expect(b.orders[0]).toMatchObject({ side: "yes", action: "buy", state: "filled", amount: 16_329_789, owner: owner.toBase58() });
  });

  it("reads a Pyth PriceUpdateV2 account", () => {
    const buf = Buffer.alloc(134);
    Buffer.from(PRICE_UPDATE_V2_DISCRIMINATOR).copy(buf, 0);
    buf[40] = 1; // Full verification
    Buffer.from(hexToBytes(FEEDS[0].feedIdHex)).copy(buf, 41);
    buf.writeBigInt64LE(14_186_000_000n, 73);
    buf.writeBigUInt64LE(5_000_000n, 81);
    buf.writeInt32LE(-8, 89);
    buf.writeBigInt64LE(1_796_000_002n, 93);
    const r = parsePriceUpdate(buf)!;
    expect(r.feedId).toBe(FEEDS[0].feedIdHex);
    expect(Number(r.price) * 10 ** r.expo).toBeCloseTo(141.86, 6);
    expect(r.publishTime).toBe(1_796_000_002);
  });
});

describe("client-built transactions", () => {
  const view = { address: market.toBase58(), collateral_mint: collateral.toBase58(), collateral_program: TOKEN_PROGRAM.toBase58(), yes_mint: pda.yesMintPda(market).toBase58(), no_mint: pda.noMintPda(market).toBase58() } as MarketView;
  const owner = Keypair.generate().publicKey;

  it("place_order (buy) has the IDL's accounts, with unused optional ones set to the program id", async () => {
    const [[ix]] = await chain.instructions({ type: "order", owner: owner.toBase58(), market: view, batchId: 3, side: "yes", action: "buy", shares: 25_000_000n, limit: 16_658_017n, slippageBps: 100 });
    expect(ix.programId.equals(PROGRAM_ID)).toBe(true);
    expect(ix.keys).toHaveLength(13);
    expect(ix.keys[0]).toMatchObject({ isSigner: true, isWritable: true });
    expect(ix.keys[2].pubkey.equals(pda.batchPda(market, 3))).toBe(true);
    expect(ix.keys[6].pubkey.equals(pda.ata(owner, collateral, TOKEN_PROGRAM))).toBe(true);
    for (const i of [7, 8, 9]) expect(ix.keys[i].pubkey.equals(PROGRAM_ID)).toBe(true);
    const decoded = (chain.program.coder.instruction as unknown as { decode(d: Buffer): unknown }).decode(ix.data) as { name: string; data: { batchId: BN; shares: BN; limit: BN; isBuy: boolean; side: number } };
    expect(decoded.name).toBe("placeOrder");
    expect(decoded.data.batchId.toNumber()).toBe(3);
    expect(decoded.data.limit.toNumber()).toBe(16_658_017);
    expect(decoded.data.isBuy).toBe(true);
  });

  it("place_order (sell) passes the outcome accounts", async () => {
    const [[ix]] = await chain.instructions({ type: "order", owner: owner.toBase58(), market: view, batchId: 4, side: "no", action: "sell", shares: 1_000_000n, limit: 300_000n, slippageBps: 0 });
    expect(ix.keys[6].pubkey.equals(PROGRAM_ID)).toBe(true);
    expect(ix.keys[7].pubkey.equals(pda.noMintPda(market))).toBe(true);
    expect(ix.keys[8].pubkey.equals(pda.outcomeAta(owner, pda.noMintPda(market)))).toBe(true);
    expect(ix.keys[9].pubkey.equals(pda.escrowNoPda(market))).toBe(true);
    expect(ix.keys[11].pubkey.equals(TOKEN_2022_PROGRAM)).toBe(true);
  });

  it("commit and reveal vote encode the commitment and salt", async () => {
    const q = { ...view, rule_kind: "question" } as MarketView;
    const [[commit]] = await chain.instructions({ type: "commit", voter: owner.toBase58(), market: q, commitment: new Uint8Array(32).fill(9), stake: 5_000_000n, choice: "yes" });
    expect(commit.keys[2].pubkey.equals(pda.votePda(market, owner))).toBe(true);
    const [[reveal]] = await chain.instructions({ type: "reveal", voter: owner.toBase58(), market: q, choice: "invalid", salt: new Uint8Array(32).fill(7) });
    const d = (chain.program.coder.instruction as unknown as { decode(d: Buffer): unknown }).decode(reveal.data) as { name: string; data: { choice: number; salt: number[] } };
    expect(d.name).toBe("revealVote");
    expect(d.data.choice).toBe(3);
    expect(d.data.salt[0]).toBe(7);
  });

  it("a gateway-style base64 legacy transaction round-trips through Transaction.from", async () => {
    const [[ix]] = await chain.instructions({ type: "claim", payer: owner.toBase58(), market: view, batchId: 2, index: 0, owner: owner.toBase58(), side: "yes" });
    const tx = new Transaction({ feePayer: owner, blockhash: PublicKey.default.toBase58(), lastValidBlockHeight: 0 }).add(ix);
    const b64 = tx.serialize({ requireAllSignatures: false, verifySignatures: false }).toString("base64");
    const back = Transaction.from(Buffer.from(b64, "base64"));
    expect(back.instructions[0].data.equals(ix.data)).toBe(true);
    expect(back.feePayer?.equals(owner)).toBe(true);
  });

  it("observe_account is alone in its transaction and passes the instructions sysvar last", async () => {
    const tb = { ...view, rule_kind: "token_balance", rule: { account: collateral.toBase58(), cmp: "gte", threshold: 1 } } as MarketView;
    const groups = await chain.instructions({ type: "observe", observer: owner.toBase58(), market: tb });
    expect(groups).toHaveLength(1);
    expect(groups[0]).toHaveLength(1);
    const ix = groups[0][0];
    expect(ix.keys).toHaveLength(4);
    expect(ix.keys[2].pubkey.equals(collateral)).toBe(true);
    expect(ix.keys[3].pubkey.toBase58()).toBe("Sysvar1nstructions1111111111111111111111111");
  });

  it("claim_bond and claim_vote pass the bond or vote account as a remaining account", async () => {
    const [[, bond]] = await chain.instructions({ type: "claimBond", payer: owner.toBase58(), market: view, round: 1, owner: owner.toBase58() });
    expect(bond.keys[bond.keys.length - 1].pubkey.equals(pda.bondPda(market, 1))).toBe(true);
    expect(bond.keys[3].pubkey.equals(pda.ata(owner, collateral, TOKEN_PROGRAM))).toBe(true);
    const [[, vote]] = await chain.instructions({ type: "claimVote", payer: owner.toBase58(), market: view, owner: owner.toBase58() });
    expect(vote.keys[vote.keys.length - 1].pubkey.equals(pda.votePda(market, owner))).toBe(true);
    const d = (chain.program.coder.instruction as unknown as { decode(d: Buffer): unknown }).decode(vote.data) as { name: string; data: { voter: PublicKey } };
    expect(d.name).toBe("claimVote");
    expect(d.data.voter.equals(owner)).toBe(true);
  });
});

describe("question payouts (claim_bond / claim_vote rules)", () => {
  const base = { outcome: "yes", question: { dispute_round: 2, votes: { yes: 260, no: 90, invalid: 0 }, total_stake: 380, bond_totals: { yes: 100, no: 40, invalid: 0 } } } as unknown as MarketView;
  const stakes = {
    bonds: [
      { round: 0, outcome: "yes" as const, amount: 20, claimed: false },
      { round: 1, outcome: "no" as const, amount: 40, claimed: false },
    ],
    vote: { stake: 60, revealed: true, choice: "yes" as const, claimed: false },
  };

  it("winners share the losing side pro rata, losers get nothing", () => {
    const p = stakePayouts(base, stakes);
    expect(p.bonds.get(0)).toBe(20 + Math.floor((20 * 40) / 100));
    expect(p.bonds.get(1)).toBe(0);
    expect(p.vote).toBe(60 + Math.floor((60 * 120) / 260));
  });

  it("a tied vote returns every bond and stake", () => {
    const tied = { ...base, outcome: "invalid", question: { ...base.question!, votes: { yes: 100, no: 100, invalid: 0 } } } as MarketView;
    expect(isTied(tied)).toBe(true);
    const p = stakePayouts(tied, stakes);
    expect(p.bonds.get(0)).toBe(20);
    expect(p.bonds.get(1)).toBe(40);
    expect(p.vote).toBe(60);
  });
});
