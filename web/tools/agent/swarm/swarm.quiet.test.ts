/**
 * Quiet markets: the scouts' market choice, the swarm's backstop for markets
 * that go an hour without a trade, and the treasury gate on new agents. The
 * day-long run uses the real Swarm (clock, personas, strategy, quiet rules) in
 * dry-run mode against a fake gateway that records every order it is asked
 * to build as a trade; only the chain is left out.
 */
import { Keypair, PublicKey } from "@solana/web3.js";
import { describe, expect, it, vi } from "vitest";
import type { MarketView } from "../../../src/lib/types";
import { FairValues } from "./fairvalue";
import type { ChainIO } from "./io";
import { treasuryKey } from "./keys";
import type { McpClient } from "./mcp";
import type { OrderRequest } from "./orders";
import { nextGap } from "./pacing";
import { PERSONAS } from "./personas";
import { activityFrom, QUIET_LIMIT_SECS, quietSecs, quietWeight, RESCUE_AFTER_SECS, starving, TradeRow } from "./quiet";
import { rngFrom } from "./rng";
import { entryDecision, MarketSnap, opinion, SCOUT_BAND_UNKNOWN } from "./strategy";
import { RESCUE_EVERY_MS, Swarm, TREASURY_RESERVE } from "./swarm";
import { POLICY, setupCost } from "./wallets";

// The chain is left out: an order is whatever the gateway builds (the fake records it as a trade).
vi.mock("./orders", () => ({
  placeOrder: async (_io: unknown, mcp: McpClient, k: { wallet: PublicKey }, _mint: unknown, req: OrderRequest) => {
    const built = await mcp.call<{ shares: number; max_spend: number; price: number }>("build_order", { owner: k.wallet.toBase58(), market: req.market, side: req.side, budget: Number(req.budget ?? 0n), shares: Number(req.shares ?? 0n) });
    return { signature: null, simulated: false, shares: BigInt(built.shares), maxSpend: BigInt(built.max_spend), pricePerShare: built.price, batchId: 0 };
  },
}));

const SEED = "quiet-test-seed-not-a-secret-0123456789";
const MINT = new PublicKey("RD11Y2tTsRaHSFDNbqBHJtrnvWNpe5JdzsNdJ6E7Ujo");
const OTHER_MINT = Keypair.generate().publicKey.toBase58();
const FEED = "ef0d8b6fda2ceba41da15d4095d1da392a0d2f8ed0c6c7bc0f4cfac8c280b56d";
const T0 = Date.parse("2026-12-03T00:00:00Z");

function market(address: string, extra: Partial<MarketView> = {}): MarketView {
  return {
    address,
    title: `market ${address}`,
    rule_kind: "web_proof",
    rule: { kind: "web_proof", sources: [{ url: "https://example.com/result", check: { type: "text_contains" } }], mode: "final_result", observe_after: 0 },
    close_ts: T0 / 1000 + 5 * 86_400,
    trading_end: T0 / 1000 + 5 * 86_400 - 60,
    created_ts: T0 / 1000 - 3 * 3600,
    status: "trading",
    opened: true,
    retired: false,
    collateral_mint: MINT.toBase58(),
    price_yes: 0.5,
    order_fee: 10_000,
    ...extra,
  } as unknown as MarketView;
}

const priceMarket = (address: string, level: number, priceYes: number) =>
  market(address, { rule_kind: "pyth_price", rule: { kind: "pyth_price", feed_id: FEED, feed_symbol: "SOL/USD", expo: -8, test: { type: "level", cmp: "gte", level: String(level * 1e8) } }, price_yes: priceYes } as Partial<MarketView>);

/** A gateway's view of the world: markets, a SOL price, and a trade book filled by build_order. */
function fakeGateway(markets: MarketView[], clock: { t: number }) {
  const book: (TradeRow & { id: string; trader: string })[] = [];
  const mcp: McpClient = {
    async call<T>(tool: string, a: Record<string, unknown> = {}): Promise<T> {
      switch (tool) {
        case "find_markets":
          return { markets: markets.filter((m) => m.created_ts <= clock.t / 1000).map((m) => ({ ...m })) } as T;
        case "live_prices":
          return { feeds: [{ symbol: "SOL/USD", feed_id: FEED, price_raw: 100e8, expo: -8 }] } as T;
        case "positions":
          return { usdc: 0, positions: [] } as T;
        case "recent_trades": {
          const limit = Number(a.limit ?? 25);
          let end = book.length;
          if (a.before) end = book.findIndex((x) => x.id === a.before);
          const page = book.slice(Math.max(0, end - limit), end).reverse();
          return { trades: page, next: end - limit > 0 ? page.at(-1)!.id : null } as T;
        }
        case "build_order": {
          const m = markets.find((x) => x.address === a.market)!;
          const price = a.side === "yes" ? m.price_yes : 1 - m.price_yes;
          const budget = Number(a.budget) || Math.ceil(Number(a.shares) * price) + 10_000;
          book.push({ id: String(book.length), market: String(a.market), ts: clock.t / 1000, status: "placed", trader: String(a.owner) });
          return { shares: Math.floor((budget - 10_000) / price), max_spend: budget, price } as T;
        }
        default:
          throw new Error(`unexpected tool ${tool}`);
      }
    },
  };
  return { mcp, book };
}

function fakeIO(lamportsOf: (k: PublicKey) => bigint, sent: string[] = []): ChainIO {
  return {
    chain: {} as ChainIO["chain"],
    genesisHash: async () => "devnet",
    slot: async () => 1_000_000n,
    slotSeconds: async () => 0.4,
    swig: async () => null,
    lamports: async (k) => lamportsOf(k),
    tokens: async () => 0n,
    many: async (keys) => keys.map(() => null),
    submit: async (tx) => {
      sent.push(tx.instructions.map((ix) => ix.programId.toBase58()).join(","));
      return { signature: "sent", simulated: false };
    },
    airdrop: async () => "airdrop",
  };
}

// ------------------------------------------------------------------ the rules

describe("quiet markets: the rules", () => {
  const now = T0 / 1000;
  const rows: TradeRow[] = [
    { market: "BUSY", ts: now - 60, status: "filled" },
    { market: "BUSY", ts: now - 600, status: "filled" },
    { market: "BUSY", ts: now - 1200, status: "placed" },
    { market: "SOME", ts: now - 1800, status: "filled" },
    { market: "REFUNDED", ts: now - 300, status: "refunded" },
    { market: "OLD", ts: now - 5 * 3600, status: "filled" },
  ];

  it("reads the last trade and recent counts from recent_trades; refunded orders are not trades", () => {
    const a = activityFrom(rows, now, false);
    expect(a.since).toBe(now - 5 * 3600);
    expect(a.recent.get("BUSY")).toBe(3);
    expect(a.recent.get("OLD")).toBeUndefined();
    expect(quietSecs(market("BUSY"), a, now)).toBe(60);
    expect(quietSecs(market("OLD"), a, now)).toBe(5 * 3600);
    // Never seen: quiet at least since the rows begin...
    expect(quietSecs(market("REFUNDED", { created_ts: 0 } as Partial<MarketView>), a, now)).toBe(5 * 3600);
    // ...or since it was created, when later.
    expect(quietSecs(market("NEW", { created_ts: now - 600 } as Partial<MarketView>), a, now)).toBe(600);
    // The whole book: a market that never traded has been quiet since it was created.
    expect(quietSecs(market("NEVER", { created_ts: now - 7200 } as Partial<MarketView>), activityFrom(rows, now, true), now)).toBe(7200);
  });

  it("prefers the markets with the fewest recent trades, and lists the ones quiet for an hour, quietest first", () => {
    const a = activityFrom(rows, now, false);
    const ms = ["BUSY", "SOME", "OLD"].map((x) => market(x));
    const [busy, some, old] = ms.map((m) => quietWeight(m, a, now));
    expect(old).toBeGreaterThan(some);
    expect(some).toBeGreaterThan(busy * 10);
    expect(starving(ms, a, now).map((m) => m.address)).toEqual(["OLD"]);
    expect(starving(ms, a, now, 25 * 60).map((m) => m.address)).toEqual(["OLD", "SOME"]);
    expect(RESCUE_AFTER_SECS).toBeLessThan(QUIET_LIMIT_SECS);
    expect(QUIET_LIMIT_SECS).toBeLessThanOrEqual(2 * 3600);
  });

  const scout = { ...PERSONAS.find((p) => p.archetype === "scout")!, noise: 0 };
  const snap = (priceYes: number, category: MarketSnap["category"] = "price"): MarketSnap => ({ address: "Q1", title: "q", category, priceYes, orderFee: 0.01 });
  const decide = (fair: number | null, m: MarketSnap) => {
    const v = { persona: scout, fair: fair === null ? null : { p: fair, category: m.category, basis: "test" }, move: null, cash: 100, bankroll: 120, exposure: 0 };
    return entryDecision(v, m, opinion(v, m, SEED, rngFrom("o")), rngFrom("s"));
  };

  it("a scout buys the side its estimate says is priced at or below fair, small", () => {
    const up = decide(0.62, snap(0.5));
    expect(up).toMatchObject({ kind: "buy", side: "yes" });
    const down = decide(0.3, snap(0.5));
    expect(down).toMatchObject({ kind: "buy", side: "no" });
    for (const d of [up, down]) if (d.kind === "buy") expect(d.budget).toBeLessThan(5);
    // Without an estimate: half the stake, and only away from the extremes.
    const blind = decide(null, snap(0.5, "unknown"));
    expect(blind.kind).toBe("buy");
    if (blind.kind === "buy" && up.kind === "buy") expect(blind.budget).toBeLessThan(up.budget);
    expect(decide(null, snap(SCOUT_BAND_UNKNOWN[1] + 0.02, "unknown")).kind).toBe("pass");
    // A market priced 99% that its estimate agrees with is left alone.
    expect(decide(0.995, snap(0.99)).kind).toBe("pass");
  });
});

// ------------------------------------------------------------------ a simulated day

describe("quiet markets: a simulated day of the whole swarm", () => {
  it("no tradable market goes longer than the limit without a trade, refused markets are never traded, and scouts favour quiet ones", async () => {
    const clock = { t: T0 };
    const markets = [
      // Price markets everyone can price: busy.
      priceMarket("P1", 100, 0.5),
      priceMarket("P2", 80, 0.62),
      // Web markets with no model: only momentum and casual agents and the scouts trade them.
      market("W1"),
      market("W2", { price_yes: 0.3 } as Partial<MarketView>),
      market("W3", { price_yes: 0.8 } as Partial<MarketView>),
      market("W4", { created_ts: T0 / 1000 + 6 * 3600 } as Partial<MarketView>),
      // Markets the swarm refuses: past their last order time, retired, other collateral, not opened, no longer trading.
      market("CLOSED", { trading_end: T0 / 1000 + 8 * 3600 } as Partial<MarketView>),
      market("RETIRED", { retired: true } as Partial<MarketView>),
      market("OTHER", { collateral_mint: OTHER_MINT } as Partial<MarketView>),
      market("UNOPENED", { opened: false } as Partial<MarketView>),
      market("OBSERVED", { status: "observed" } as Partial<MarketView>),
    ];
    const { mcp, book } = fakeGateway(markets, clock);
    const logs: string[] = [];
    const swarm = await Swarm.create({
      seed: SEED,
      personas: PERSONAS,
      io: fakeIO(() => 10n ** 10n),
      mcp,
      gatewayUrl: "http://gateway.invalid",
      mint: MINT,
      dryRun: true,
      fair: new FairValues(async () => {
        throw new Error("offline");
      }, () => clock.t),
      now: () => clock.t,
      rng: rngFrom("quiet-day"),
      log: (l) => logs.push(l),
    });
    const r = rngFrom("quiet-day-clock");
    const end = T0 + 86_400_000;
    let lastRescue = T0 - RESCUE_EVERY_MS;
    while (clock.t < end) {
      clock.t += nextGap(r) * 1000;
      await swarm.tick();
      if (clock.t - lastRescue >= RESCUE_EVERY_MS) {
        lastRescue = clock.t;
        await swarm.rescueQuiet();
      }
    }

    const refused = new Set(["RETIRED", "OTHER", "UNOPENED", "OBSERVED"]);
    for (const t of book) expect(refused.has(t.market)).toBe(false);
    // The closed market traded only while it took orders (up to 30 s before its last order time).
    const closedEnd = markets.find((m) => m.address === "CLOSED")!.trading_end!;
    for (const t of book.filter((x) => x.market === "CLOSED")) expect(t.ts!).toBeLessThan(closedEnd - 30);

    // Longest gap without a trade, while each market took orders.
    const gaps: Record<string, number> = {};
    for (const m of markets.filter((x) => !refused.has(x.address))) {
      const from = Math.max(T0 / 1000, m.created_ts);
      const to = m.address === "CLOSED" ? closedEnd - 30 : end / 1000;
      const ts = [from, ...book.filter((x) => x.market === m.address).map((x) => x.ts!), to].sort((x, y) => x - y);
      gaps[m.address] = Math.max(...ts.slice(1).map((x, i) => x - ts[i]));
    }
    for (const [m, g] of Object.entries(gaps)) expect(g, `${m}: ${Math.round(g / 60)} min without a trade`).toBeLessThanOrEqual(QUIET_LIMIT_SECS);

    // Scouts send a bigger share of their trades to the quiet web markets than everyone else does.
    const swarmWallets = new Map(swarm.agents.map((a) => [a.keys.wallet.toBase58(), a.persona.archetype]));
    const share = (scouts: boolean) => {
      const mine = book.filter((x) => (swarmWallets.get(x.trader) === "scout") === scouts);
      return mine.filter((x) => x.market.startsWith("W")).length / mine.length;
    };
    expect(share(true)).toBeGreaterThan(share(false) + 0.2);
    // A lively day overall, about a third of the old pace's 480 ticks an hour.
    expect(book.length).toBeGreaterThan(600);
    expect(book.length).toBeLessThan(24 * 160);
    expect(logs.some((l) => /quiet market: .* had no trade for \d+ min; scout-\w+ stepped in/.test(l))).toBe(true);
  }, 120_000);
});

// ------------------------------------------------------------------ handing SOL back

describe("agents funded under the old policy hand their surplus back", () => {
  it("only agents holding clearly more than their target send anything, and each return is logged", async () => {
    const clock = { t: T0 };
    const { mcp } = fakeGateway([], clock);
    const logs: string[] = [];
    const sent: string[] = [];
    // The first twelve agent keys hold 0.05 SOL (the old target); the rest hold the new target.
    const io = fakeIO(() => 0n, sent);
    const swarm = await Swarm.create({ seed: SEED, personas: PERSONAS, io, mcp, gatewayUrl: "http://gateway.invalid", mint: MINT, now: () => clock.t, log: (l) => logs.push(l) });
    const old = new Set(swarm.agents.slice(0, 12).map((a) => a.keys.agent.publicKey.toBase58()));
    const bal = (k: PublicKey) => (old.has(k.toBase58()) ? 50_000_000n : POLICY.agentSolTarget);
    io.lamports = async (k) => bal(k);
    io.many = async (keys) => keys.map((k) => ({ lamports: bal(k), data: new Uint8Array() }));
    const back = await swarm.returnSurplus();
    expect(sent).toHaveLength(12);
    expect(back).toBe(12n * (50_000_000n - POLICY.agentSolTarget - 5_000n));
    const lines = logs.filter((l) => /hand back 0\.0420 SOL from its key to the treasury \(keeps 0\.0080\)/.test(l));
    expect(lines).toHaveLength(12);
    expect(lines[0].startsWith(`${PERSONAS[0].name}: `)).toBe(true);
    expect(logs.at(-1)).toMatch(/treasury: agents handed back 0\.5039 SOL in all/);
  });
});

// ------------------------------------------------------------------ the treasury gate

describe("new agents wait for the treasury", () => {
  it("sets up a new agent only when the treasury covers it plus a reserve, logs plainly while waiting, and staggers setups", async () => {
    let treasury = setupCost() + TREASURY_RESERVE - 1n;
    const sent: string[] = [];
    const logs: string[] = [];
    const clock = { t: T0 };
    const { mcp } = fakeGateway([], clock);
    const swarm = await Swarm.create({ seed: SEED, personas: PERSONAS, io: fakeIO((k) => (k.equals(treasuryKey(SEED).publicKey) ? treasury : 0n), sent), mcp, gatewayUrl: "http://gateway.invalid", mint: MINT, now: () => clock.t, log: (l) => logs.push(l) });
    const scout = PERSONAS.findIndex((p) => p.archetype === "scout");
    await swarm.maintain(scout, true);
    expect(sent).toHaveLength(0);
    const waiting = logs.find((l) => l.startsWith("setup is waiting for SOL"))!;
    expect(waiting).toContain(swarm.treasury.publicKey.toBase58());
    expect(waiting).toContain(PERSONAS[scout].name);
    expect(waiting).toMatch(/needs 0\.0\d{3} SOL/);
    // Logged at most every half hour.
    await swarm.maintain(scout + 1, true);
    expect(logs.filter((l) => l.startsWith("setup is waiting")).length).toBe(1);

    // Enough SOL: the agent's key is funded and its wallet created (the fake chain shows no wallet, so the mandate step stops there).
    treasury = setupCost() + TREASURY_RESERVE;
    await swarm.maintain(scout, true).catch(() => {});
    expect(sent.length).toBeGreaterThanOrEqual(2);
    // Another new agent right after waits its turn (one new agent every two minutes)...
    const before = sent.length;
    await swarm.maintain(scout + 1, true).catch(() => {});
    expect(sent.length).toBe(before);
    // ...and goes ahead once two minutes have passed.
    clock.t += 2 * 60_000;
    await swarm.maintain(scout + 1, true).catch(() => {});
    expect(sent.length).toBeGreaterThan(before);
  });
});
