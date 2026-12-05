/**
 * Every action the app sends, built the way it is really built, must pass
 * txcheck: the app's own builders (chain.ts) and the same instructions in the
 * shape the gateway's /v1/tx/* builders return them (a compute-unit limit
 * first, then crates/predicant-gateway/src/api.rs's instructions). A tagged
 * market once failed here with "an unexpected tag_market. Nothing was signed."
 */
import BN from "bn.js";
import { ComputeBudgetProgram, Connection, Keypair, PublicKey, Transaction, TransactionInstruction } from "@solana/web3.js";
import { describe, expect, it } from "vitest";
import type { Action, CreateParams } from "./actions";
import { ChainSource } from "./chain";
import { ATA_PROGRAM, FEEDS, SYSTEM_PROGRAM, TOKEN_PROGRAM } from "./constants";
import { eventId, EventSpec } from "./eventspec";
import * as pda from "./pda";
import { marketTagsPda } from "./tags";
import { checkBuilt } from "./txcheck";
import type { MarketView } from "./types";
import { espnTemplate } from "./webproof";

// Only create reads the RPC (the collateral mint's owner); null is "not found yet".
const chain = new ChainSource({ getAccountInfo: async () => null } as unknown as Connection);
const methods = chain.program.methods as unknown as Record<string, (...a: unknown[]) => { accountsStrict(a: unknown): { instruction(): Promise<TransactionInstruction> } }>;
const me = Keypair.generate().publicKey;
const wallet = me.toBase58();
const collateral = Keypair.generate().publicKey;
const sol = FEEDS.find((f) => f.symbol === "SOL/USD")!;
const witnesses = ["0x" + "aa".repeat(20), "0x" + "bb".repeat(20), "0x" + "cc".repeat(20), "0x" + "dd".repeat(20)];

const params: CreateParams = {
  b: 100_000_000n,
  initialPriceBps: 5000,
  feeBps: 200,
  batchSlots: 10,
  challengeSlots: 600,
  keeperBounty: 1_000_000n,
  maxVault: 0n,
  witnessFee: 0n,
  clearReward: 10_000n,
  clearReserve: 1_000_000n,
  orderFee: 10_000n,
};
const priceSpec: EventSpec = {
  version: 1,
  closeTs: 1_900_000_000,
  rule: { kind: "pyth_price", feedId: sol.feedIdHex, expo: sol.expo, mint: sol.mint, test: { type: "level", cmp: "gte", level: 200_00000000n }, maxConfBps: 100, maxDelaySecs: 90, witnesses, threshold: 3 },
};
const d = espnTemplate({ sport: "basketball", league: "nba", event: "1", team: "BOS" });
const webSpec: EventSpec = {
  version: 1,
  closeTs: 1_900_000_000,
  rule: { kind: "web_proof", sources: d.sources, sourcesNeeded: 1, witnesses: witnesses.slice(0, 3), threshold: 3, maxAgeSecs: 300, graceSecs: 86_400, mode: "final_result", observeAfter: 1_900_000_000 },
};

function view(spec: EventSpec, extra: Partial<MarketView> = {}): MarketView {
  const market = pda.marketPda(eventId(spec), me);
  return {
    address: market.toBase58(),
    creator: wallet,
    collateral_mint: collateral.toBase58(),
    collateral_program: TOKEN_PROGRAM.toBase58(),
    yes_mint: pda.yesMintPda(market).toBase58(),
    no_mint: pda.noMintPda(market).toBase58(),
    rule_kind: spec.rule.kind,
    rule: spec.rule.kind === "pyth_price" ? { feed_id: sol.feedIdHex, mint: sol.mint, witnesses, threshold: 3, expo: -8, max_conf_bps: 100 } : { witnesses: witnesses.slice(0, 3) },
    observation: null,
    opened: false,
    order_fee: 10_000,
    ...extra,
  } as unknown as MarketView;
}
const priceMarket = view(priceSpec);
const webMarket = view(webSpec, { opened: true });

/** Transactions as chain.ts builds them (what the browser signs without a gateway). */
async function fromChain(a: Action): Promise<Transaction[]> {
  return (await chain.build(a)).transactions;
}

/** The same instructions as a gateway returns them: compute_limit(1_000_000) first in each transaction (api.rs unsigned()). */
function asGateway(groups: TransactionInstruction[][]): Transaction[] {
  return groups.map((ixs) =>
    new Transaction({ feePayer: me, blockhash: PublicKey.default.toBase58(), lastValidBlockHeight: 0 }).add(
      ComputeBudgetProgram.setComputeUnitLimit({ units: 1_000_000 }),
      ...ixs.filter((ix) => !ix.programId.equals(ComputeBudgetProgram.programId)),
    ),
  );
}

/** ATA program CreateIdempotent paid by the wallet (ix::create_ata_idempotent). */
const ataIx = (owner = me) =>
  new TransactionInstruction({
    programId: ATA_PROGRAM,
    keys: [me, pda.ata(owner, collateral, TOKEN_PROGRAM), owner, collateral, SYSTEM_PROGRAM, TOKEN_PROGRAM].map((pubkey, i) => ({ pubkey, isSigner: i === 0, isWritable: i < 2 })),
    data: Buffer.from([1]),
  });

const actions: Record<string, Action> = {
  buy: { type: "order", owner: wallet, market: webMarket, batchId: 3, side: "yes", action: "buy", shares: 5_000_000n, limit: 3_000_000n, slippageBps: 300 },
  sell: { type: "order", owner: wallet, market: webMarket, batchId: 3, side: "no", action: "sell", shares: 5_000_000n, limit: 1_000_000n, slippageBps: 300 },
  claim: { type: "claim", payer: wallet, market: webMarket, batchId: 2, index: 0, owner: Keypair.generate().publicKey.toBase58(), side: "yes" },
  sets: { type: "sets", owner: wallet, market: webMarket, amount: 1_000_000n, mint: true },
  settle: { type: "settle", settler: wallet, market: { ...webMarket, rule_kind: "question" } as MarketView },
  redeem: { type: "redeem", owner: wallet, market: webMarket, yes: 3n, no: 0n },
  redeem_many: { type: "redeem_many", owner: wallet, items: [{ market: webMarket, yes: 3n, no: 0n }, { market: priceMarket, yes: 0n, no: 2n }] },
  "create price, tagged, early end": { type: "create", creator: wallet, spec: priceSpec, params, collateralMint: collateral.toBase58(), tags: ["crypto", "sol"], tradingEndTs: 1_899_990_000 },
  "create price": { type: "create", creator: wallet, spec: priceSpec, params, collateralMint: collateral.toBase58() },
  "create web, tagged, early end": { type: "create", creator: wallet, spec: webSpec, params: { ...params, witnessFee: 250_000n }, collateralMint: collateral.toBase58(), tags: ["nba"], tradingEndTs: 1_899_990_000 },
  "create web": { type: "create", creator: wallet, spec: webSpec, params: { ...params, witnessFee: 250_000n }, collateralMint: collateral.toBase58() },
  open: { type: "open", creator: wallet, market: priceMarket },
};

describe("every action the app builds passes txcheck", () => {
  for (const [name, a] of Object.entries(actions)) {
    it(`${name}, as chain.ts builds it`, async () => {
      const txs = await fromChain(a);
      expect(() => checkBuilt(a, txs)).not.toThrow();
    });
    it(`${name}, as a gateway returns it`, async () => {
      const groups = await chain.instructions(a);
      // The gateway's order and redeem builders add the collateral account (idempotent) first.
      const g = a.type === "order" || a.type === "redeem" ? groups.map((ixs) => [ataIx(), ...ixs]) : groups;
      expect(() => checkBuilt(a, asGateway(g))).not.toThrow();
    });
  }

  it("create puts tag_market and set_trading_end in, each once, for the market being created", async () => {
    const a = actions["create price, tagged, early end"];
    const names = (await fromChain(a)).flatMap((t) => t.instructions.filter((ix) => !ix.programId.equals(ComputeBudgetProgram.programId)).map((ix) => ix.data.subarray(0, 8).toString("hex")));
    expect(names).toHaveLength(3);
    // The gateway may put the tags in their own transaction (tags.rs add_to_groups).
    const groups = await chain.instructions(a);
    const all = groups.flat().filter((ix) => !ix.programId.equals(ComputeBudgetProgram.programId));
    expect(() => checkBuilt(a, asGateway([all.slice(0, 2), all.slice(2)]))).not.toThrow();
    // ...but never twice, never for another market, and never with other tags.
    expect(() => checkBuilt(a, asGateway([all, [all[2]]]))).toThrow("a second tag_market");
    const market = pda.marketPda(eventId(priceSpec), me);
    const other = Keypair.generate().publicKey;
    const tagOther = await methods.tagMarket(["crypto", "sol"]).accountsStrict({ payer: me, creator: me, market: other, tags: marketTagsPda(other), systemProgram: SYSTEM_PROGRAM }).instruction();
    expect(() => checkBuilt(a, asGateway([[all[0], all[1], tagOther]]))).toThrow("a different market");
    const tagWrong = await methods.tagMarket(["scam"]).accountsStrict({ payer: me, creator: me, market, tags: marketTagsPda(market), systemProgram: SYSTEM_PROGRAM }).instruction();
    expect(() => checkBuilt(a, asGateway([[all[0], all[1], tagWrong]]))).toThrow("different tags");
    const endWrong = await methods.setTradingEnd(new BN(1_899_000_000)).accountsStrict({ creator: me, market }).instruction();
    expect(() => checkBuilt(a, asGateway([[all[0], endWrong, all[2]]]))).toThrow("a different end of trading");
    // Not asked for: refused.
    const plain = actions["create price"];
    expect(() => checkBuilt(plain, asGateway([[all[0], all[2]]]))).toThrow("an unexpected tag_market");
    expect(() => checkBuilt(plain, asGateway([[all[0], all[1]]]))).toThrow("an unexpected set_trading_end");
  });

  it("price-market opening checks and observing pass in the gateway's shape", async () => {
    const market = new PublicKey(priceMarket.address);
    const priceUpdate = new PublicKey(sol.account);
    const sighting = { fetchedAt: new BN(1), httpStatus: 200, contentSha256: Array(32).fill(1), extracted: "1", signature: Array(65).fill(2) };
    const check = await methods.checkVolume(0, [sighting]).accountsStrict({ submitter: me, market }).instruction();
    const open = await methods.recordOpenPrice(0, [sighting]).accountsStrict({ submitter: me, market, priceUpdate }).instruction();
    const observe = await Promise.all(
      [0, 1, 2].map((i) => methods.observePyth(i).accountsStrict({ observer: me, market, readings: pda.priceReadingsPda(market), priceUpdate, systemProgram: SYSTEM_PROGRAM }).instruction()),
    );
    expect(() => checkBuilt({ type: "check_volume", submitter: wallet, market: priceMarket }, asGateway([[check]]))).not.toThrow();
    expect(() => checkBuilt({ type: "open_price", submitter: wallet, market: priceMarket }, asGateway([[open]]))).not.toThrow();
    expect(() => checkBuilt({ type: "observe", observer: wallet, market: { ...priceMarket, opened: true } as MarketView }, asGateway([observe]))).not.toThrow();
  });
});
