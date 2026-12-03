import { BN } from "@anchor-lang/core";
import { Connection, Keypair, PublicKey, Transaction } from "@solana/web3.js";
import { describe, expect, it, vi } from "vitest";
import { ChainSource, checkTo, parsePriceUpdate, predicantEventData } from "./chain";
import { FEEDS, PRICE_UPDATE_V2_DISCRIMINATOR, PROGRAM_ID, TOKEN_2022_PROGRAM, TOKEN_PROGRAM } from "./constants";
import { hexToBytes } from "./eventspec";
import { opening, priceYes } from "./lmsr";
import * as pda from "./pda";
import type { EvidenceView, MarketView } from "./types";
import { espnMlbSideSource, espnTemplate, mlbTemplate, recoverAddress } from "./webproof";
import { statementDigest } from "./eventspec";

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
    rule: {
      pythPrice: {
        feedId: Array.from(hexToBytes(feed.feedIdHex)),
        expo: -8,
        mint: new PublicKey(feed.mint),
        test: { level: { cmp: { gte: {} }, level: new BN(8_000_000_000) } },
        maxConfBps: 100,
        maxDelaySecs: 60,
        witnesses: [0x11, 0x22, 0x33, 0x44].map((b) => Array(20).fill(b)),
        threshold: 3,
      },
    },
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
    witnessFee: new BN(0),
    witnessBudget: new BN(0),
    clearReward: new BN(10_000),
    clearBudget: new BN(990_000),
    orderFee: new BN(10_000),
    obsFirstFetched: new BN(0),
    volumeCheckedTs: new BN(1_795_989_900),
    openPrice: new BN(7_912_345_678),
    openPublishTime: new BN(1_795_989_960),
  };
}

describe("direct-to-chain decoding", () => {
  it("decodes a Market account into the gateway's MarketView shape", async () => {
    const data = await chain.program.coder.accounts.encode("market", marketAccount());
    const v = chain.decodeMarket(market, data, 4321, { vault: 190_000_000, openBatchOrders: 2 });
    expect(v.rule_kind).toBe("pyth_price");
    expect(v.rule.feed_symbol).toBe("SOL/USD");
    expect(v.rule.test).toEqual({ type: "level", cmp: "gte", level: "8000000000", level_display: "80.00" });
    expect(v.rule.mint).toBe(FEEDS[0].mint);
    expect(v.rule.witnesses).toEqual(["0x" + "11".repeat(20), "0x" + "22".repeat(20), "0x" + "33".repeat(20), "0x" + "44".repeat(20)]);
    expect(v.rule.threshold).toBe(3);
    expect(v).toMatchObject({ volume_checked_ts: 1_795_989_900, open_price: "7912345678", open_price_display: "79.12345678", open_publish_time: 1_795_989_960 });
    expect(v.title).toBe("SOL/USD ≥ 80.00 at 2026-11-30 00:53:20 UTC");
    expect(v.status).toBe("trading");
    expect(v.price_yes).toBeCloseTo(priceYes({ qYes: o.qYes, qNo: o.qNo, b: 100_000_000 }), 12);
    expect(v.price_yes).toBeCloseTo(0.62, 6);
    expect(v.open_batch).toEqual({ id: 3, close_slot: 5000, orders: 2 });
    expect(v.vault_balance).toBe(190_000_000);
    expect(v.collateral_program).toBe(TOKEN_PROGRAM.toBase58());
    expect(v.slot).toBe(4321);
    expect(v).toMatchObject({ order_fee: 10_000, clear_reward: 10_000, clear_budget: 990_000, witness_fee: 0 });
  });

  it("listMarkets skips (and warns once about) a market account that doesn't decode, instead of failing", async () => {
    const good = await chain.program.coder.accounts.encode("market", marketAccount());
    const broken = Buffer.concat([good.subarray(0, 8), Buffer.alloc(16)]);
    const brokenKey = Keypair.generate().publicKey;
    const acct = (data: Buffer) => ({ data, owner: PROGRAM_ID, lamports: 1, executable: false });
    const fake = {
      getProgramAccounts: async () => ({
        context: { slot: 77 },
        value: [
          { pubkey: brokenKey, account: acct(broken) },
          { pubkey: market, account: acct(good) },
        ],
      }),
      getMultipleAccountsInfo: async (keys: PublicKey[]) => keys.map(() => null),
    } as unknown as Connection;
    const src = new ChainSource(fake);
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    try {
      const first = await src.listMarkets({});
      expect(first.markets.map((m) => m.address)).toEqual([market.toBase58()]);
      await src.listMarkets({});
      expect(warn).toHaveBeenCalledTimes(1);
      expect(String(warn.mock.calls[0][0])).toContain(brokenKey.toBase58());
    } finally {
      warn.mockRestore();
    }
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
      orderFees: new BN(10_000),
      lastOrderTs: new BN(1_795_999_000),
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

  it("place_order (sell) on a market with a placement fee also passes the owner's collateral account (the fee comes from it)", async () => {
    const [[ix]] = await chain.instructions({ type: "order", owner: owner.toBase58(), market: { ...view, order_fee: 10_000 }, batchId: 4, side: "yes", action: "sell", shares: 1_000_000n, limit: 300_000n, slippageBps: 0 });
    expect(ix.keys[6].pubkey.equals(pda.ata(owner, collateral, TOKEN_PROGRAM))).toBe(true);
    expect(ix.keys[7].pubkey.equals(pda.yesMintPda(market))).toBe(true);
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

  const web = { ...view, rule_kind: "web_proof", rule: {}, observation: { value: 1, publish_time: 1, by: owner.toBase58(), challenge_end_slot: 9 } } as unknown as MarketView;
  const evidence = (over: Partial<EvidenceView>) => ({ posted_by: claimant.toBase58(), challenged: false, challenger: null, ...over }) as EvidenceView;
  const claimant = Keypair.generate().publicKey;

  it("settle on a web-proof market passes the evidence record and pays the bounty to the claimant", async () => {
    const settler = Keypair.generate().publicKey;
    const [[, ix]] = await chain.instructions({ type: "settle", settler: settler.toBase58(), market: { ...web, evidence: evidence({}) } });
    expect(ix.keys).toHaveLength(8);
    expect(ix.keys[4].pubkey.equals(pda.ata(claimant, collateral, TOKEN_PROGRAM))).toBe(true);
    expect(ix.keys[6].pubkey.equals(pda.webProofPda(market))).toBe(true);
    // No price readings on a web-proof market: Anchor's "none" placeholder is the program id.
    expect(ix.keys[7].pubkey.toBase58()).toBe("9eStGuv98oXBk3oLQv3SAJ5JacNh5ET5NVLAWtWUBhjy");
  });

  it("a challenged claim (INVALID) pays the bounty to the challenger", async () => {
    const settler = Keypair.generate().publicKey;
    const challenger = Keypair.generate().publicKey;
    const [[, ix]] = await chain.instructions({ type: "settle", settler: settler.toBase58(), market: { ...web, evidence: evidence({ challenged: true, challenger: challenger.toBase58() }) } });
    expect(ix.keys[4].pubkey.equals(pda.ata(challenger, collateral, TOKEN_PROGRAM))).toBe(true);
  });

  it("too few sources showed the claim (INVALID): the bounty goes to whoever settles", async () => {
    const settler = Keypair.generate().publicKey;
    const [[, ix]] = await chain.instructions({ type: "settle", settler: settler.toBase58(), market: { ...web, evidence: evidence({ complete: false }) } });
    expect(ix.keys[4].pubkey.equals(pda.ata(settler, collateral, TOKEN_PROGRAM))).toBe(true);
    expect(ix.keys[6].pubkey.equals(pda.webProofPda(market))).toBe(true);
  });

  it("settle with no evidence (or a retired question) leaves the optional record out", async () => {
    const settler = Keypair.generate().publicKey;
    const [[, ix]] = await chain.instructions({ type: "settle", settler: settler.toBase58(), market: { ...view, rule_kind: "question", observation: null } as MarketView });
    expect(ix.keys[6].pubkey.equals(PROGRAM_ID)).toBe(true);
    expect(ix.keys[4].pubkey.equals(pda.ata(settler, collateral, TOKEN_PROGRAM))).toBe(true);
  });

  it("create_market for a web-proof rule lists each witness's account, writable, after the named accounts", async () => {
    const offline = new ChainSource({ getAccountInfo: async () => null } as unknown as Connection);
    const witnesses = ["0x" + "aa".repeat(20), "0x" + "bb".repeat(20), "0x" + "cc".repeat(20)];
    const d = espnTemplate({ sport: "basketball", league: "nba", event: "1", team: "BOS" });
    const groups = await offline.instructions({
      type: "create",
      creator: owner.toBase58(),
      collateralMint: collateral.toBase58(),
      spec: { version: 1, closeTs: 1_900_000_000, rule: { kind: "web_proof", sources: d.sources, sourcesNeeded: 1, witnesses, threshold: 3, maxAgeSecs: 300, graceSecs: 86_400, mode: "final_result", observeAfter: 1_900_009_000 } },
      params: {
        b: 100_000_000n,
        initialPriceBps: 5000,
        feeBps: 200,
        batchSlots: 10,
        challengeSlots: 300,
        keeperBounty: 1_000_000n,
        maxVault: 0n,
        witnessFee: 250_000n,
        clearReward: 10_000n,
        clearReserve: 1_000_000n,
        orderFee: 10_000n,
      },
    });
    const create = groups.flat().find((ix) => ix.keys.length === 8 + 3)!;
    expect(create).toBeDefined();
    witnesses.forEach((w, i) => {
      expect(create.keys[8 + i].pubkey.equals(pda.witnessPda(w))).toBe(true);
      expect(create.keys[8 + i].isWritable).toBe(true);
    });
    const decoded = (offline.program.coder.instruction as unknown as { decode(d: Buffer): unknown }).decode(create.data) as {
      data: { spec: { rule: { webProof: { observeAfter: BN } } }; params: { witnessFee: BN; clearReward: BN; clearReserve: BN; orderFee: BN } };
    };
    expect(decoded.data.spec.rule.webProof.observeAfter.toNumber()).toBe(1_900_009_000);
    expect(decoded.data.params.witnessFee.toNumber()).toBe(250_000);
    expect(decoded.data.params.orderFee.toNumber()).toBe(10_000);
    expect(decoded.data.params.clearReserve.toNumber()).toBe(1_000_000);
  });
});

describe("web-proof accounts", () => {
  it("decodes a WebProof market's rule into the gateway's view, with the symbolic listing", async () => {
    const d = espnTemplate({ sport: "basketball", league: "nba", event: "7", team: "BOS" });
    const acct = marketAccount();
    const check = d.sources[0].check.type === "json" ? d.sources[0].check : null;
    acct.rule = {
      webProof: {
        sources: [
          {
            url: d.sources[0].url,
            check: {
              json: {
                guard: { select: { pointer: { pointer: (check!.guard!.select as { pointer: string }).pointer } }, value: "true" },
                select: { find: { array: "/header/competitions/0/competitors", key: "/team/abbreviation", keyValue: '"BOS"', field: "/winner" } },
                test: { equals: { value: "true" } },
              },
            },
          },
        ],
        sourcesNeeded: 1,
        witnesses: [Array(20).fill(0xaa), Array(20).fill(0xbb), Array(20).fill(0xcc)],
        threshold: 2,
        maxAgeSecs: 300,
        graceSecs: 172_800,
        mode: { finalResult: {} },
        observeAfter: new BN(1_795_999_000),
      },
    } as never;
    const data = await chain.program.coder.accounts.encode("market", acct);
    const v = chain.decodeMarket(market, data, 1);
    expect(v.rule_kind).toBe("web_proof");
    expect(v.rule.check).toEqual(d.sources[0].check);
    expect(v.rule.sources).toEqual([{ url: d.sources[0].url, host: "site.api.espn.com", check: d.sources[0].check, check_text: v.rule.check_text }]);
    expect(v.rule.sources_needed).toBe(1);
    expect(v.rule.witnesses).toEqual(["0x" + "aa".repeat(20), "0x" + "bb".repeat(20), "0x" + "cc".repeat(20)]);
    expect(v.rule.challenge_threshold).toBe(2);
    expect(v.rule.fault_tolerance).toBe(1);
    expect(v.rule.observe_after).toBe(1_795_999_000);
    expect(v.title).toBe("Will BOS win ESPN NBA game 7?");
    expect(v.rule_symbolic).toContain("witnesses   n = 3, tolerates f = 1 faulty (n >= 3f + 1):");
  });

  it("decodes a two-source rule: every source, how many must agree, and the create instruction carries both", async () => {
    // Short sources: the coder encodes accounts into a 1000-byte buffer.
    const mlb = { url: "https://statsapi.mlb.com/g/1", check: { type: "json", guard: { select: { type: "pointer", pointer: "/s" }, equals: '"Final"' }, select: { type: "pointer", pointer: "/w" }, test: { type: "equals", value: "true" } } } as const;
    const espn = { url: "https://site.api.espn.com/g/1", check: { type: "json", guard: { select: { type: "pointer", pointer: "/c" }, equals: "true" }, select: { type: "pointer", pointer: "/h" }, test: { type: "equals", value: "true" } } } as const;
    const acct = marketAccount();
    acct.rule = {
      webProof: {
        sources: [mlb, espn].map((x) => ({ url: x.url, check: checkTo(x.check) })),
        sourcesNeeded: 2,
        witnesses: [Array(20).fill(0xaa), Array(20).fill(0xbb), Array(20).fill(0xcc), Array(20).fill(0xdd)],
        threshold: 3,
        maxAgeSecs: 300,
        graceSecs: 172_800,
        mode: { finalResult: {} },
        observeAfter: new BN(0),
      },
    } as never;
    const v = chain.decodeMarket(market, await chain.program.coder.accounts.encode("market", acct), 1);
    expect(v.rule.sources).toHaveLength(2);
    expect((v.rule.sources as Array<{ host: string; check: unknown }>).map((x) => x.host)).toEqual(["statsapi.mlb.com", "site.api.espn.com"]);
    expect((v.rule.sources as Array<{ check: unknown }>)[1].check).toEqual(espn.check);
    expect(v.rule.sources_needed).toBe(2);
    expect(v.title).toMatch(/^statsapi\.mlb\.com — .* \(and 1 more source\)$/);
    expect(v.rule_text).toContain("each of these 2 sources");
    expect(v.rule_symbolic).toContain("source 2    GET https://site.api.espn.com/g/1");
    // The real template pair (MLB's Stats API and ESPN by side) validates as a two-source rule.
    const pair = [mlbTemplate({ gamePk: "778412", side: "home" }).sources[0], espnMlbSideSource({ event: "401816943", side: "home" })];
    expect(pair.map((x) => x.url)).toEqual(["https://statsapi.mlb.com/api/v1/schedule?sportId=1&gamePk=778412", "https://site.api.espn.com/apis/site/v2/sports/baseball/mlb/summary?event=401816943"]);
    const offline = new ChainSource({ getAccountInfo: async () => null } as unknown as Connection);
    const witnesses = ["aa", "bb", "cc", "dd"].map((x) => "0x" + x.repeat(20));
    const groups = await offline.instructions({
      type: "create",
      creator: creator.toBase58(),
      collateralMint: collateral.toBase58(),
      spec: { version: 1, closeTs: 1_900_000_000, rule: { kind: "web_proof", sources: pair, sourcesNeeded: 2, witnesses, threshold: 3, maxAgeSecs: 300, graceSecs: 172_800, mode: "final_result", observeAfter: 1_900_010_000 } },
      params: { b: 100_000_000n, initialPriceBps: 5000, feeBps: 200, batchSlots: 10, challengeSlots: 300, keeperBounty: 1_000_000n, maxVault: 0n, witnessFee: 0n, clearReward: 0n, clearReserve: 0n, orderFee: 0n },
    });
    const create = groups.flat().find((ix) => ix.keys.length === 8 + 4)!;
    const decoded = (offline.program.coder.instruction as unknown as { decode(d: Buffer): unknown }).decode(create.data) as {
      data: { spec: { rule: { webProof: { sources: Array<{ url: string }>; sourcesNeeded: number } } } };
    };
    expect(decoded.data.spec.rule.webProof.sources.map((x) => x.url)).toEqual(pair.map((x) => x.url));
    expect(decoded.data.spec.rule.webProof.sourcesNeeded).toBe(2);
    expect(v.rule_symbolic).toContain(", on >= 2 of the 2 sources (each with its own readings)");
  });

  it("decodes an evidence record; its signatures verify in the browser", async () => {
    const w = (await import("./rust-vectors.json")).default.witness[0];
    const d = espnTemplate({ sport: "basketball", league: "nba", event: "401704567", team: "BOS" });
    const data = await chain.program.coder.accounts.encode("webProofRecord", {
      market,
      bump: 255,
      claim: 1,
      challenged: false,
      challenger: PublicKey.default,
      challengedTs: new BN(0),
      challengeSource: 0,
      challengeSightings: [],
      evidence: [
        {
          source: 0,
          sightings: [
            {
              address: Array.from(hexToBytes(w.address)),
              sighting: { fetchedAt: new BN(w.fetched_at), httpStatus: w.http_status, contentSha256: Array.from(hexToBytes(w.content_sha256)), extracted: w.extracted, signature: Array.from(hexToBytes(w.signature)) },
            },
          ],
        },
      ],
      complete: true,
      postedBy: creator,
      postedSlot: new BN(5),
      postedTs: new BN(1_799_000_200),
    });
    const e = chain.decodeEvidence(data);
    expect(e.claim).toBe("holds");
    expect(e.claim_outcome).toBe("yes");
    expect(e.settles).toBe("yes");
    expect(e.challenged).toBe(false);
    expect(e.sightings[0].witness).toBe("0x" + w.address);
    expect(e.evidence).toEqual([{ source: 0, sightings: e.sightings }]);
    expect(e.complete).toBe(true);
    expect(e.challenge_source).toBeNull();
    const s = e.sightings[0];
    const digest = statementDigest({ url: d.sources[0].url, check: d.sources[0].check, fetchedAt: s.fetched_at, httpStatus: s.http_status, contentSha256: s.content_sha256, extracted: s.extracted, result: 1 });
    expect(recoverAddress(digest, hexToBytes(s.signature!))).toBe(s.witness);
  });

  it("decodes Witness and WebSource accounts", async () => {
    const operator = Keypair.generate().publicKey;
    const wd = await chain.program.coder.accounts.encode("witness", {
      address: Array(20).fill(0x42),
      operator,
      bump: 250,
      name: "Northwind",
      endpoint: "https://w.example",
      stake: new BN(500_000_000),
      registeredSlot: new BN(10),
      unbondAtSlot: new BN(0),
      slashed: false,
      attestations: new BN(7),
      lastAttestedSlot: new BN(99),
      obligationsUntil: new BN(1_900_000_000),
      maxObligationSecs: 14 * 86_400,
    });
    const w = chain.decodeWitness(pda.witnessPda("0x" + "42".repeat(20)), wd);
    expect(w).toMatchObject({ address: "0x" + "42".repeat(20), name: "Northwind", stake: 500_000_000, attestations: 7, active: true, operator: operator.toBase58(), max_obligation_secs: 14 * 86_400 });
    const sd = await chain.program.coder.accounts.encode("webSource", {
      host: "statsapi.mlb.com",
      bump: 251,
      proofs: new BN(4),
      sightings: [0, 9, 2, 0, 1].map((x) => new BN(x)),
      disagreements: new BN(1),
      retractions: new BN(0),
      firstSeenSlot: new BN(1),
      lastSeenSlot: new BN(9),
    });
    const src = chain.decodeSource(pda.sourcePda("statsapi.mlb.com"), sd);
    expect(src).toMatchObject({ host: "statsapi.mlb.com", proofs: 4, sightings: { holds: 9, does_not_hold: 2, malformed: 0, fetch_failed: 1 }, disagreements: 1 });
  });
});

describe("events read from transaction logs", () => {
  const me = PROGRAM_ID.toBase58();
  const other = Keypair.generate().publicKey.toBase58();
  const token = TOKEN_PROGRAM.toBase58();

  it("keeps only data Predicant logged while it was the program running", () => {
    const logs = [
      `Program ${other} invoke [1]`,
      "Program data: Zm9yZ2Vk",
      "Program log: invoke",
      `Program ${other} success`,
      `Program ${me} invoke [1]`,
      "Program data: cmVhbA==",
      `Program ${token} invoke [2]`,
      "Program data: dG9rZW4=",
      `Program ${token} success`,
      "Program data: YWZ0ZXI=",
      `Program ${me} success`,
      "Program data: bGF0ZQ==",
    ];
    expect(predicantEventData(logs)).toEqual(["cmVhbA==", "YWZ0ZXI="]);
  });

  it("ignores data from a program that calls Predicant, before and after the call", () => {
    const logs = [
      `Program ${other} invoke [1]`,
      "Program data: YmVmb3Jl",
      `Program ${me} invoke [2]`,
      "Program data: aW5uZXI=",
      `Program ${me} failed: custom program error: 0x1`,
      "Program data: YWZ0ZXI=",
      `Program ${other} success`,
    ];
    expect(predicantEventData(logs)).toEqual(["aW5uZXI="]);
  });
});

describe("redeeming several settled markets at once", () => {
  const owner = Keypair.generate().publicKey;
  const view = (k: PublicKey) => ({ address: k.toBase58(), collateral_mint: collateral.toBase58(), collateral_program: TOKEN_PROGRAM.toBase58(), yes_mint: pda.yesMintPda(k).toBase58(), no_mint: pda.noMintPda(k).toBase58() }) as MarketView;
  const items = [0, 1, 2, 3].map((i) => ({ market: view(Keypair.generate().publicKey), yes: BigInt((i + 1) * 1_000_000), no: i === 2 ? 5_000_000n : 0n }));

  it("puts three redemptions in a transaction, each with the cash account first, and every transaction fits", async () => {
    const groups = await chain.instructions({ type: "redeem_many", owner: owner.toBase58(), items });
    expect(groups.map((g) => g.length)).toEqual([4, 2]);
    for (const g of groups) {
      expect(g[0].programId.equals(PROGRAM_ID)).toBe(false);
      const tx = new Transaction({ feePayer: owner, blockhash: "11111111111111111111111111111111", lastValidBlockHeight: 1 });
      tx.add(...g);
      // One signature plus the message must fit Solana's 1,232-byte packet.
      expect(1 + 64 + tx.serializeMessage().length).toBeLessThanOrEqual(1232);
    }
    // Each redemption names its own market and its own amounts.
    const decoded = groups.flatMap((g) => g.slice(1)).map((ix) => (chain.program.coder.instruction as unknown as { decode(d: Buffer): { data: { yes: BN; no: BN } } }).decode(ix.data).data);
    expect(decoded.map((d) => d.yes.toNumber())).toEqual([1_000_000, 2_000_000, 3_000_000, 4_000_000]);
    expect(decoded[2].no.toNumber()).toBe(5_000_000);
    expect(groups[0][1].keys[1].pubkey.toBase58()).toBe(items[0].market.address);
  });
});
