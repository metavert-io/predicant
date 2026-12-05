/**
 * The swarm: thirty-four procedural agents (no language models) trading Predicant
 * devnet markets through the gateway's MCP tools and Swig mandates, paced by
 * one global clock. A devnet test apparatus: it gives the site live activity
 * and exercises the agent toolchain continuously. Never production.
 */
import { Keypair, LAMPORTS_PER_SOL, PublicKey } from "@solana/web3.js";
import { Swig } from "@swig-wallet/classic";
import { mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";
import { TOKEN_PROGRAM } from "../../../src/lib/constants";
import { ata } from "../../../src/lib/pda";
import type { MarketView } from "../../../src/lib/types";
import { categorize, DEFAULT_VOL, FairValue, FairValues, FEED_VOL, feedFor, LiveFeed, priceFair, priceInputsOf, USER_AGENT } from "./fairvalue";
import type { ChainIO } from "./io";
import { AgentKeys, agentKeys, treasuryKey } from "./keys";
import type { McpClient } from "./mcp";
import { placeOrder } from "./orders";
import { nextGap, pickAgent, Schedule } from "./pacing";
import type { Persona } from "./personas";
import { Activity, activityFrom, LOOKBACK_SECS, noteTrade, quietSecs, quietWeight, starving, TradeRow } from "./quiet";
import { count, done, event, failed, ops, tickFailed, tickOk } from "./health";
import { classify, STUCK_AFTER } from "./ops";
import { Rng, rngFrom, weightedIndex } from "./rng";
import { affinity, AgentView, Decision, entryDecision, exitDecision, Holding, MarketSnap, opinion, Side } from "./strategy";
import { ensureMandate, ensurePusdc, ensureSol, ensureWallet, mandateOf, ownerTidy, POLICY, returnExcessSol, setupCost, walletUsdc, WalletCtx } from "./wallets";

export interface TradeRecord {
  at: string;
  agent: string;
  market: string;
  title: string;
  kind: "buy" | "exit";
  side: Side;
  /** Most the order could spend (pUSDC), placement fee included. */
  spend: number;
  shares: number;
  reason: string;
  signature: string | null;
  error?: string;
}

interface Pending {
  market: string;
  side: Side;
  shares: number;
  spend: number;
  at: number;
}

interface AgentState {
  persona: Persona;
  keys: AgentKeys;
  schedule: Schedule;
  trades: TradeRecord[];
  entries: Record<string, { side: Side; price: number; shares: number }>;
  pending: Pending[];
  nextFaucetAt: number | null;
  maintainedAt: number;
  tidiedAt: number;
}

export interface SwarmOptions {
  seed: string;
  personas: Persona[];
  io: ChainIO;
  mcp: McpClient;
  gatewayUrl: string;
  mint: PublicKey;
  fair?: FairValues;
  dryRun?: boolean;
  log?: (line: string) => void;
  now?: () => number;
  rng?: Rng;
  stateFile?: string;
}

/** Price moves are measured over this lookback. */
const MOVE_LOOKBACK_MS = 20 * 60_000;
/** Each agent's wallet chores (SOL, mandate, faucet) at most this often. */
const MAINTAIN_EVERY_MS = 10 * 60_000;
/** Pending orders count toward holdings this long (the keeper claims fills within a minute or two). */
const PENDING_MS = 3 * 60_000;
/** No new order in a market an agent touched this recently. */
const SAME_MARKET_COOLDOWN_MS = 90_000;
/** Agents tried per tick before the tick is let go (when the first ones pass). */
const TRIES_PER_TICK = 3;
/** How often the swarm looks for markets that have gone quiet too long, and how many it helps per look. */
export const RESCUE_EVERY_MS = 5 * 60_000;
const RESCUES_PER_PASS = 4;
/** A quiet market no scout could trade sensibly is looked at again after this. */
const LEFT_ALONE_MS = 30 * 60_000;
/** Pages of 200 `recent_trades` rows read at most per look. */
const MAX_TRADE_PAGES = 5;
/** Agents hand surplus SOL back to the treasury at start and this often. */
const RETURN_EVERY_MS = 6 * 3_600_000;
/** SOL the treasury keeps for topping up the agents already running before it sets up a new one. */
export const TREASURY_RESERVE = 50_000_000n;
/** At most one new agent is set up this often by the trading loop (staggered, not all at once). */
const NEW_AGENT_EVERY_MS = 2 * 60_000;
/** "Waiting for SOL" is logged at most this often. */
const WAITING_LOG_MS = 30 * 60_000;

const shortTitle = (t: string) => (t.length > 60 ? `${t.slice(0, 57)}...` : t);

export class Swarm {
  readonly agents: AgentState[];
  readonly treasury: Keypair;
  readonly fair: FairValues;
  private readonly now: () => number;
  private readonly rng: Rng;
  private readonly log: (line: string) => void;
  private marketCache: { at: number; markets: MarketView[] } | null = null;
  private feedCache: { at: number; feeds: LiveFeed[] } | null = null;
  private history = new Map<string, { t: number; p: number }[]>();
  private activityCache: { at: number; a: Activity } | null = null;
  /** The swarm's own latest order per market (ms), counted before the gateway indexes it. */
  private ownTrades = new Map<string, number>();
  private leftAlone = new Map<string, number>();
  /** Why the last agent asked to trade one particular market passed. */
  private lastPass: string | null = null;
  private lastNewAgentAt = 0;
  private waitingLoggedAt = 0;
  /** Agents whose setup is waiting for the treasury. */
  private waiting = new Set<string>();
  private stopped = false;
  ticks = 0;

  private constructor(
    private opts: SwarmOptions,
    agents: AgentState[],
  ) {
    this.agents = agents;
    this.treasury = treasuryKey(opts.seed);
    this.now = opts.now ?? Date.now;
    this.rng = opts.rng ?? rngFrom(`${opts.seed}|clock|${Date.now()}`);
    this.log = opts.log ?? ((l) => console.log(`${new Date(this.now()).toISOString()} ${l}`));
    this.fair = opts.fair ?? new FairValues(undefined, this.now);
  }

  /** Unix seconds by the swarm's clock (for the health report's ops). */
  private secs(): number {
    return Math.floor(this.now() / 1000);
  }

  /** A failure outside an order (wallet upkeep, tidying, a tick): counted by cause for the health page. */
  private noteFailure(action: string, e: unknown, market: string | null = null): string {
    const msg = e instanceof Error ? e.message : String(e);
    failed(action, classify(msg), market, msg, this.secs());
    return msg;
  }

  static async create(opts: SwarmOptions): Promise<Swarm> {
    const agents: AgentState[] = [];
    for (let i = 0; i < opts.personas.length; i++) {
      agents.push({
        persona: opts.personas[i],
        keys: await agentKeys(opts.seed, i),
        schedule: new Schedule(opts.personas[i], opts.seed),
        trades: [],
        entries: {},
        pending: [],
        nextFaucetAt: null,
        maintainedAt: 0,
        tidiedAt: 0,
      });
    }
    const s = new Swarm(opts, agents);
    s.loadState();
    return s;
  }

  private walletCtx(): WalletCtx {
    return { io: this.opts.io, treasury: this.treasury, mint: this.opts.mint, dryRun: !!this.opts.dryRun, log: this.log };
  }

  // ---------------------------------------------------------------- what everyone sees

  async markets(): Promise<MarketView[]> {
    const t = this.now();
    if (this.marketCache && t - this.marketCache.at < 15_000) return this.marketCache.markets;
    const r = await this.opts.mcp.call<{ markets: MarketView[] }>("find_markets", { status: "trading", limit: 200 });
    this.marketCache = { at: t, markets: r.markets };
    for (const m of r.markets) {
      const h = this.history.get(m.address) ?? [];
      h.push({ t, p: m.price_yes });
      while (h.length && h[0].t < t - 2 * MOVE_LOOKBACK_MS) h.shift();
      this.history.set(m.address, h);
    }
    return r.markets;
  }

  async feeds(): Promise<LiveFeed[]> {
    const t = this.now();
    if (this.feedCache && t - this.feedCache.at < 30_000) return this.feedCache.feeds;
    const r = await this.opts.mcp.call<{ feeds: LiveFeed[] }>("live_prices", {});
    this.feedCache = { at: t, feeds: r.feeds };
    return r.feeds;
  }

  /** Change in the YES price over about the last 20 minutes, or null with less than 5 minutes of history. */
  move(market: string): number | null {
    const h = this.history.get(market);
    if (!h || h.length < 2) return null;
    const t = this.now();
    const target = t - MOVE_LOOKBACK_MS;
    let base = h[0];
    for (const x of h) if (Math.abs(x.t - target) < Math.abs(base.t - target)) base = x;
    if (t - base.t < 5 * 60_000) return null;
    return h[h.length - 1].p - base.p;
  }

  /**
   * How recently each market traded, from the gateway's `recent_trades` (read
   * back about three hours, at most once a minute), plus the swarm's own
   * orders the gateway may not have indexed yet.
   */
  async activity(): Promise<Activity> {
    const t = this.now();
    if (this.activityCache && t - this.activityCache.at < 60_000) return this.activityCache.a;
    const nowS = t / 1000;
    const rows: TradeRow[] = [];
    let before: string | null = null;
    let complete = false;
    for (let page = 0; page < MAX_TRADE_PAGES; page++) {
      const r: { trades: TradeRow[]; next?: string | null } = await this.opts.mcp.call("recent_trades", before ? { limit: 200, before } : { limit: 200 });
      rows.push(...r.trades);
      if (!r.next) {
        complete = true;
        break;
      }
      before = r.next;
      const oldest = r.trades.at(-1)?.ts;
      if (typeof oldest === "number" && oldest < nowS - LOOKBACK_SECS) break;
    }
    const a = activityFrom(rows, nowS, complete);
    for (const [m, at] of this.ownTrades) {
      if (t - at > LOOKBACK_SECS * 1000) this.ownTrades.delete(m);
      else if ((a.last.get(m) ?? 0) < at / 1000) noteTrade(a, m, at / 1000, nowS);
    }
    this.activityCache = { at: t, a };
    return a;
  }

  /** Markets the swarm trades: open for orders, not retired, in its own collateral, and not about to close. */
  tradable(m: MarketView): boolean {
    const nowS = this.now() / 1000;
    const end = m.trading_end ?? m.close_ts - 60;
    const ours = !m.collateral_mint || m.collateral_mint === this.opts.mint.toBase58();
    return m.status === "trading" && m.opened !== false && !m.retired && ours && nowS < end - 30;
  }

  // ---------------------------------------------------------------- the clock

  /** One tick of the global clock: pick an agent (by activity and session) and let it act; up to three agents if the first ones pass. */
  async tick(): Promise<TradeRecord | null> {
    this.ticks++;
    const tried = new Set<number>();
    for (let n = 0; n < TRIES_PER_TICK; n++) {
      const i = pickAgent(this.rng, this.opts.personas, this.agents.map((a) => a.schedule), this.now(), tried);
      if (i < 0) return null;
      tried.add(i);
      const rec = await this.act(i).catch((e) => {
        this.log(`${this.agents[i].persona.name}: ${e instanceof Error ? e.message : String(e)}`);
        return null;
      });
      if (rec) return rec;
    }
    return null;
  }

  async run(signal?: AbortSignal): Promise<void> {
    const opts = this.opts;
    const why = (e: unknown) => (e instanceof Error ? e.message : String(e));
    this.log(`swarm: ${this.agents.length} agents, ${opts.dryRun ? "dry run (nothing is sent)" : "live"}, gateway ${opts.gatewayUrl}`);
    // First hand back SOL that agents funded under an older, larger policy no longer need,
    // then set up the scouts (the swarm's quiet-market backstop) before anyone else.
    await this.returnSurplus().catch((e) => this.log(`returning SOL: ${why(e)}`));
    await this.setupScouts().catch((e) => this.log(`scouts: ${why(e)}`));
    let lastTreasury = 0;
    let tidyIndex = 0;
    let lastTidy = 0;
    let lastSave = 0;
    let lastRescue = this.now();
    let lastReturn = this.now();
    while (!this.stopped && !signal?.aborted) {
      const gap = nextGap(this.rng) * 1000;
      await sleep(gap, signal);
      if (signal?.aborted) break;
      await this.tick().then(
        () => tickOk(),
        (e) => {
          tickFailed(why(e));
          this.noteFailure("tick", e);
          this.log(`tick: ${why(e)}`);
        },
      );
      const t = this.now();
      if (t - lastTreasury > 10 * 60_000) {
        lastTreasury = t;
        await this.treasuryCheck().catch((e) => this.log(`treasury: ${why(e)}`));
      }
      // Markets that have gone an hour without a trade get a scout.
      if (t - lastRescue >= RESCUE_EVERY_MS) {
        lastRescue = t;
        await this.rescueQuiet().catch((e) => this.log(`quiet markets: ${why(e)}`));
      }
      if (t - lastReturn >= RETURN_EVERY_MS) {
        lastReturn = t;
        await this.returnSurplus().catch((e) => this.log(`returning SOL: ${why(e)}`));
      }
      // The owners' housekeeping, one agent a minute.
      if (t - lastTidy > 60_000) {
        lastTidy = t;
        await this.tidy(tidyIndex++ % this.agents.length).catch((e) => this.log(`tidy: ${this.noteFailure("tidy", e)}`));
      }
      if (t - lastSave > 60_000) {
        lastSave = t;
        this.saveState();
      }
    }
    this.saveState();
  }

  /**
   * Markets that have gone an hour without a trade: send a scout to each (up to
   * four a look, the quietest first). Scouts in a session go first. A scout
   * still trades only within its mandate and its own rules (the side its
   * estimate says is priced at or below fair, a small stake), so a market none
   * of them can trade sensibly is left alone and looked at again later.
   */
  async rescueQuiet(): Promise<TradeRecord[]> {
    const scouts = this.agents.map((a, i) => (a.persona.archetype === "scout" ? i : -1)).filter((i) => i >= 0);
    if (!scouts.length) return [];
    const [markets, seen] = await Promise.all([this.markets(), this.activity()]);
    const t = this.now();
    const nowS = t / 1000;
    const due = starving(markets.filter((m) => this.tradable(m) && (this.leftAlone.get(m.address) ?? 0) <= t), seen, nowS);
    const done: TradeRecord[] = [];
    for (const m of due.slice(0, RESCUES_PER_PASS)) {
      const quiet = Math.round(quietSecs(m, seen, nowS) / 60);
      const awake = scouts.filter((i) => this.agents[i].schedule.awake(t));
      const order = [...shuffle(awake, this.rng), ...shuffle(scouts.filter((i) => !awake.includes(i)), this.rng)];
      const reasons: string[] = [];
      let rec: TradeRecord | null = null;
      for (const i of order) {
        this.lastPass = null;
        rec = await this.act(i, m).catch((e) => {
          this.log(`${this.agents[i].persona.name}: ${e instanceof Error ? e.message : String(e)}`);
          return null;
        });
        if (rec) break;
        reasons.push(`${this.agents[i].persona.name}: ${this.lastPass ?? "could not trade"}`);
      }
      count("rescue", rec ? "helped" : "left_alone", this.secs());
      if (rec) {
        this.log(`quiet market: "${shortTitle(m.title)}" had no trade for ${quiet} min; ${rec.agent} stepped in`);
        done.push(rec);
      } else {
        this.leftAlone.set(m.address, t + LEFT_ALONE_MS);
        this.log(`quiet market: "${shortTitle(m.title)}" has had no trade for ${quiet} min and no scout could trade it sensibly (${reasons.slice(0, 2).join("; ")}); looking again in ${LEFT_ALONE_MS / 60_000} min`);
      }
    }
    return done;
  }

  /** Every agent hands back SOL above its targets (see returnExcessSol). Reads all balances in one batch first. */
  async returnSurplus(): Promise<bigint> {
    const io = this.opts.io;
    const policy = POLICY;
    const accts = await io.many(this.agents.flatMap((a) => [a.keys.agent.publicKey, a.keys.wallet]));
    const ctx = this.walletCtx();
    let back = 0n;
    for (let i = 0; i < this.agents.length; i++) {
      const key = accts[2 * i]?.lamports ?? 0n;
      const wallet = accts[2 * i + 1]?.lamports ?? 0n;
      if (key <= policy.agentSolTarget + policy.agentReturnAbove && wallet <= policy.walletSolTarget + policy.walletReturnAbove) continue;
      const a = this.agents[i];
      back += await returnExcessSol(ctx, a.keys, a.persona.name).catch((e) => {
        this.log(`${a.persona.name}: could not hand SOL back: ${e instanceof Error ? e.message : String(e)}`);
        return 0n;
      });
    }
    if (back > 0n) this.log(`treasury: agents handed back ${(Number(back) / LAMPORTS_PER_SOL).toFixed(4)} SOL in all`);
    return back;
  }

  /** Set up the scouts first, as far as the treasury allows. */
  async setupScouts(): Promise<void> {
    for (let i = 0; i < this.agents.length; i++) {
      const a = this.agents[i];
      if (a.persona.archetype !== "scout") continue;
      await this.maintain(i, true, true).catch((e) => this.log(`${a.persona.name}: wallet upkeep: ${e instanceof Error ? e.message : String(e)}`));
    }
  }

  /**
   * Whether the treasury can set up a new agent now: it must cover the setup and
   * keep a reserve for topping up the agents already running. Logs plainly
   * (at most every half hour) when setup is waiting for SOL.
   */
  private async canSetUp(name: string): Promise<boolean> {
    if (this.opts.dryRun) return true;
    const has = await this.opts.io.lamports(this.treasury.publicKey);
    const need = setupCost() + TREASURY_RESERVE;
    if (has >= need) return true;
    const t = this.now();
    this.waiting.add(name);
    if (t - this.waitingLoggedAt >= WAITING_LOG_MS) {
      this.waitingLoggedAt = t;
      const s = (l: bigint) => (Number(l) / LAMPORTS_PER_SOL).toFixed(4);
      event("treasury_low", "warn", `Agent setup is waiting for SOL: the treasury holds ${s(has)} SOL and a new agent needs ${s(setupCost() + TREASURY_RESERVE)} SOL with the reserve.`, null, {
        treasury: this.treasury.publicKey.toBase58(),
        waiting: [...this.waiting].slice(0, 40),
      });
      this.log(
        `setup is waiting for SOL: the treasury ${this.treasury.publicKey.toBase58()} holds ${s(has)} SOL; a new agent needs ${s(setupCost())} SOL, and the treasury keeps ${s(TREASURY_RESERVE)} SOL for the agents already running. ` +
          `Not set up yet: ${[...this.waiting].join(", ")}. Send devnet SOL to that address (e.g. from https://faucet.solana.com) and they start on their own.`,
      );
    }
    return false;
  }

  stop() {
    this.stopped = true;
  }

  // ---------------------------------------------------------------- one agent's turn

  /**
   * Wallet chores for one agent: SOL, mandate, pUSDC (at most every 10 minutes
   * unless forced). `run` sets up an agent the first time it is picked, so
   * `setup` is optional; a new agent is set up only when the treasury can
   * afford it, and the loop sets up at most one new agent every two minutes
   * (unless `unstaggered`).
   */
  async maintain(i: number, force = false, unstaggered = false): Promise<void> {
    const a = this.agents[i];
    const t = this.now();
    if (!force && t - a.maintainedAt < MAINTAIN_EVERY_MS) return;
    a.maintainedAt = t;
    const ctx = this.walletCtx();
    const name = a.persona.name;
    if (!(await this.opts.io.swig(a.keys.config))) {
      if (!unstaggered && t - this.lastNewAgentAt < NEW_AGENT_EVERY_MS) {
        // Someone else was just set up: try again on this agent's next turn.
        a.maintainedAt = 0;
        return;
      }
      if (!(await this.canSetUp(name))) return;
      this.lastNewAgentAt = t;
      this.waiting.delete(name);
    }
    await ensureSol(ctx, a.keys, name, false);
    await ensureWallet(ctx, a.keys, name);
    await ensureSol(ctx, a.keys, name);
    // The agent key pays the owner's transactions once it has SOL (the treasury otherwise).
    const payer = (await this.opts.io.lamports(a.keys.agent.publicKey)) >= POLICY.agentSolFloor ? a.keys.agent : this.treasury;
    await ensureMandate(ctx, a.keys, name, payer);
    a.nextFaucetAt = await ensurePusdc(ctx, a.keys, name, this.opts.gatewayUrl, USER_AGENT, a.nextFaucetAt);
  }

  private async fairFor(p: Persona, m: MarketView, feeds: LiveFeed[]): Promise<FairValue | null> {
    const fv = await this.fair.of(m, feeds);
    // Crypto degens price with more volatility than the shared model.
    if (fv && p.volMult && fv.category === "price") {
      const f = feedFor(m, feeds);
      const pi = priceInputsOf(m);
      const p2 = f && pi ? priceFair(pi, f.price_raw, this.now() / 1000, (FEED_VOL[f.symbol] ?? DEFAULT_VOL) * p.volMult) : null;
      if (p2 !== null) return { ...fv, p: p2, basis: `${fv.basis}, vol x${p.volMult}` };
    }
    return fv;
  }

  /** One agent's turn: wallet chores, then maybe an exit or a new position. With `only`, a new position in that market or nothing. */
  async act(i: number, only?: MarketView): Promise<TradeRecord | null> {
    const a = this.agents[i];
    const p = a.persona;
    // Wallet chores failing (the faucet down, the treasury empty) must not stop trading.
    await this.maintain(i).catch((e) => this.log(`${p.name}: wallet upkeep: ${this.noteFailure("upkeep", e)}`));
    const t = this.now();
    a.pending = a.pending.filter((x) => t - x.at < PENDING_MS);
    const [markets, feeds, pos] = await Promise.all([
      this.markets(),
      this.feeds().catch(() => [] as LiveFeed[]),
      this.opts.mcp.call<{ usdc: number; positions: { market: string; yes: number; no: number; price_yes: number }[] }>("positions", { owner: a.keys.wallet.toBase58() }),
    ]);
    const live = markets.filter((m) => this.tradable(m));
    if (!live.length) return this.passed("no market takes orders");
    const held = await walletUsdc(this.opts.io, a.keys, this.opts.mint);
    const usdc = Number(held) / 1e6;
    const swig = await this.opts.io.swig(a.keys.config);
    const mandate = swig ? mandateOf(swig, a.keys.agent.publicKey, this.opts.mint) : null;
    // A dry run without a wallet yet still decides and asks the gateway to build the order, as if it held 100 pUSDC.
    const assumed = this.opts.dryRun && !mandate?.agent;
    if (!mandate?.agent && !assumed) return this.passed(swig ? "no approved mandate yet" : "not set up yet");
    const pendingSpend = a.pending.reduce((s, x) => s + x.spend, 0);
    const cash = assumed ? 100 : Math.max(0, Math.min(usdc, Number(mandate!.remaining) / 1e6) - pendingSpend);
    const byMarket = new Map(pos.positions.map((x) => [x.market, x]));
    const holdingOf = (m: MarketView): Holding => {
      const x = byMarket.get(m.address);
      let yes = (x?.yes ?? 0) / 1e6;
      let no = (x?.no ?? 0) / 1e6;
      for (const q of a.pending) if (q.market === m.address) q.side === "yes" ? (yes += q.shares) : (no += q.shares);
      const e = a.entries[m.address];
      return { yes, no, entry: e ? { side: e.side, price: e.price } : undefined };
    };
    const valueOf = (h: Holding, m: MarketView) => h.yes * m.price_yes + h.no * (1 - m.price_yes);
    const bankroll = cash + live.reduce((s, m) => s + valueOf(holdingOf(m), m), 0);
    const recent = (m: MarketView) => a.pending.some((x) => x.market === m.address && t - x.at < SAME_MARKET_COOLDOWN_MS);
    const view = (m: MarketView, fair: FairValue | null): AgentView => ({ persona: p, fair, move: this.move(m.address), cash, bankroll, exposure: valueOf(holdingOf(m), m) });
    const snap = (m: MarketView): MarketSnap => ({ address: m.address, title: m.title, category: categorize(m), priceYes: m.price_yes, orderFee: (m.order_fee ?? 10_000) / 1e6 });

    // Sent to one quiet market: only that market, and only a new position by the agent's own rules.
    if (only) {
      const m = live.find((x) => x.address === only.address);
      if (!m) return this.passed("the market no longer takes orders");
      if (recent(m)) return this.passed("an order of its own there is still clearing");
      const fair = await this.fairFor(p, m, feeds);
      const v = view(m, fair);
      const d = entryDecision(v, snap(m), opinion(v, snap(m), this.opts.seed, this.rng), this.rng);
      return d.kind === "buy" ? this.execute(a, m, d, held) : this.passed(d.reason);
    }

    // 1. Positions first: take profit or cut a loss.
    for (const m of live) {
      const h = holdingOf(m);
      if (Math.abs(h.yes - h.no) < 1 || recent(m)) continue;
      const fair = await this.fairFor(p, m, feeds);
      const v = view(m, fair);
      const q = opinion(v, snap(m), this.opts.seed, this.rng);
      const d = exitDecision(v, snap(m), h, q);
      if (d) return this.execute(a, m, d, held);
    }

    // 2. Maybe something new: markets weighted by how much this agent likes their kind. Scouts
    // also weigh how quiet each market is: the fewer recent trades, the likelier they go there.
    const candidates = live.filter((m) => !recent(m) && affinity(p, categorize(m)) > 0);
    const seen = p.archetype === "scout" ? await this.activity().catch(() => null) : null;
    const weight = (m: MarketView) => affinity(p, categorize(m)) * (seen ? quietWeight(m, seen, t / 1000) : 1);
    for (let tries = 0; tries < 3 && candidates.length; tries++) {
      const k = weightedIndex(this.rng, candidates.map(weight));
      const m = candidates.splice(k, 1)[0];
      const fair = await this.fairFor(p, m, feeds);
      const v = view(m, fair);
      const d = entryDecision(v, snap(m), opinion(v, snap(m), this.opts.seed, this.rng), this.rng);
      if (d.kind === "buy") return this.execute(a, m, d, held);
    }
    return null;
  }

  private passed(reason: string): null {
    this.lastPass = reason;
    return null;
  }

  /** `held`: the pUSDC the agent's wallet holds, as read this turn (none in a dry run before setup). */
  private async execute(a: AgentState, m: MarketView, d: Decision, held?: bigint): Promise<TradeRecord | null> {
    if (d.kind === "pass") return null;
    const base = { at: new Date(this.now()).toISOString(), agent: a.persona.name, market: m.address, title: m.title, kind: d.kind, side: d.side, reason: d.reason };
    // A dry run before setup assumes 100 pUSDC (see act); the wallet's real balance says nothing then.
    const walletHeld = this.opts.dryRun ? undefined : held;
    const req =
      d.kind === "buy"
        ? { market: m.address, side: d.side, budget: BigInt(Math.round(d.budget * 1e6)), walletHeld }
        : { market: m.address, side: d.side, shares: BigInt(Math.round(d.shares * 1e6)), walletHeld };
    let rec: TradeRecord;
    try {
      const r = await placeOrder(this.opts.io, this.opts.mcp, a.keys, this.opts.mint, req, this.opts.dryRun);
      const shares = Number(r.shares) / 1e6;
      const spend = Number(r.maxSpend) / 1e6;
      rec = { ...base, spend, shares, signature: r.signature };
      if (!this.opts.dryRun) {
        a.pending.push({ market: m.address, side: d.side, shares, spend, at: this.now() });
        this.ownTrades.set(m.address, this.now());
        if (this.activityCache) noteTrade(this.activityCache.a, m.address, this.now() / 1000, this.now() / 1000);
        if (d.kind === "exit") delete a.entries[m.address];
        else {
          const e = a.entries[m.address];
          a.entries[m.address] =
            e && e.side === d.side ? { side: d.side, shares: e.shares + shares, price: (e.price * e.shares + r.pricePerShare * shares) / (e.shares + shares) } : { side: d.side, shares, price: r.pricePerShare };
        }
      }
      if (!this.opts.dryRun) {
        done("order", this.secs());
        if (ops.agents.traded(a.persona.name, this.secs()).recovered) {
          event("agent_recovered", "info", `${a.persona.name} placed an order again after being stuck.`, m.address, { agent: a.persona.name });
        }
      }
      const how = r.signature ?? (r.simulated ? "(dry run: simulated, not sent)" : "(dry run: built by the gateway; no wallet yet, so not simulated)");
      this.log(`${a.persona.name}: ${d.kind === "buy" ? "buy" : "close with"} ${d.side.toUpperCase()} ${shares.toFixed(2)} shares for at most ${spend.toFixed(2)} pUSDC in "${shortTitle(m.title)}" (${d.reason}) ${how}`);
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      rec = { ...base, spend: 0, shares: 0, signature: null, error: msg };
      const size = d.kind === "buy" ? `buy ${d.side.toUpperCase()} for at most ${d.budget.toFixed(2)} pUSDC` : `close with ${d.shares.toFixed(2)} ${d.side.toUpperCase()} shares`;
      this.log(`${a.persona.name}: order failed in "${shortTitle(m.title)}" (${size}): ${msg}`);
      // For the health page: the cause, and the agent's streak of the same failure.
      const cause = classify(msg);
      const at = this.secs();
      failed("order", cause, m.address, msg, at);
      const ch = ops.agents.failed(a.persona.name, cause, msg, m.address, at);
      event("send_failed", "warn", `${a.persona.name}: order failed (${cause}): ${msg}`, m.address, { agent: a.persona.name, cause, streak: ch.streak });
      if (ch.becameStuck) {
        event("agent_stuck", "error", `${a.persona.name} has failed the same way ${STUCK_AFTER} times in a row (${cause}): ${msg}`, m.address, { agent: a.persona.name, cause, streak: ch.streak });
      }
      // A mandate or money problem: look at the wallet again on this agent's next turn.
      if (/budget|window|mandate|insufficient|0x1|wallet holds only/i.test(msg)) a.maintainedAt = 0;
    }
    a.trades.unshift(rec);
    a.trades.length = Math.min(a.trades.length, 20);
    return rec.error ? null : rec;
  }

  /** The owner's housekeeping for one agent: merge YES + NO pairs, redeem settled markets. */
  async tidy(i: number): Promise<string[]> {
    const a = this.agents[i];
    const done: string[] = [];
    const pos = await this.opts.mcp.call<{ positions: { market: string; yes: number; no: number; status: string; redeemable: number }[] }>("positions", { owner: a.keys.wallet.toBase58() });
    for (const x of pos.positions) {
      const mergeable = x.status === "trading" && Math.min(x.yes, x.no) >= 1_000_000;
      const redeemable = x.status === "settled" && (x.yes > 0 || x.no > 0);
      if (!mergeable && !redeemable) continue;
      const d = await this.opts.mcp.call<{ market: MarketView }>("describe_market", { market: x.market });
      const what = await ownerTidy(this.walletCtx(), a.keys, a.persona.name, d.market, BigInt(x.yes), BigInt(x.no));
      if (what) done.push(what);
    }
    a.tidiedAt = this.now();
    return done;
  }

  /** Log the treasury's address and balance; ask devnet's faucet for SOL when it runs low. */
  async treasuryCheck(): Promise<void> {
    const io = this.opts.io;
    const k = this.treasury.publicKey;
    const lamports = await io.lamports(k);
    const bal = Number(lamports) / LAMPORTS_PER_SOL;
    const low = lamports < setupCost() + TREASURY_RESERVE;
    this.log(`treasury ${k.toBase58()} holds ${bal.toFixed(4)} SOL${low ? " (low: it can't set up another agent; send it devnet SOL, e.g. from https://faucet.solana.com)" : ""}`);
    if (bal < 1 && !this.opts.dryRun) {
      try {
        const sig = await io.airdrop(k, LAMPORTS_PER_SOL);
        this.log(`treasury: devnet airdrop requested ${sig}`);
      } catch (e) {
        this.log(`treasury: devnet airdrop refused (${(e instanceof Error ? e.message : String(e)).slice(0, 100)})`);
      }
    }
  }

  // ---------------------------------------------------------------- setup and status

  /**
   * Idempotent: every agent gets SOL, a wallet, a mandate and pUSDC, as far as
   * the treasury allows. Surplus SOL is handed back first; scouts are set up
   * first, then the busiest agents.
   */
  async setup(): Promise<void> {
    const ctx = this.walletCtx();
    await this.treasuryCheck();
    await this.returnSurplus();
    // Each new agent costs the treasury about 0.025 SOL: its key's fees, the wallet's SOL for
    // one batch's rent (lent, and paid back when the batch closes) and the Swig and token accounts' rent.
    const configs = await this.opts.io.many(this.agents.map((a) => a.keys.config));
    const missing = configs.filter((c) => !c).length;
    const has = Number(await this.opts.io.lamports(this.treasury.publicKey)) / LAMPORTS_PER_SOL;
    const each = Number(setupCost()) / LAMPORTS_PER_SOL;
    if (missing) this.log(`setup: ${missing} wallets to create, about ${(missing * each).toFixed(3)} SOL (${each.toFixed(4)} each); the treasury ${this.treasury.publicKey.toBase58()} has ${has.toFixed(4)} SOL`);
    const order = this.agents.map((_, i) => i).sort((x, y) => priority(this.agents[y].persona) - priority(this.agents[x].persona));
    for (const i of order) {
      const a = this.agents[i];
      try {
        if (!configs[i] && !(await this.canSetUp(a.persona.name))) continue;
        await ensureSol(ctx, a.keys, a.persona.name, false);
        await ensureWallet(ctx, a.keys, a.persona.name);
        await ensureSol(ctx, a.keys, a.persona.name, true);
        await ensureMandate(ctx, a.keys, a.persona.name, this.treasury);
        a.nextFaucetAt = await ensurePusdc(ctx, a.keys, a.persona.name, this.opts.gatewayUrl, USER_AGENT, null);
        a.maintainedAt = this.now();
      } catch (e) {
        this.log(`${a.persona.name}: setup stopped: ${e instanceof Error ? e.message : String(e)}`);
      }
    }
  }

  async status(): Promise<Record<string, unknown>> {
    const io = this.opts.io;
    const [slot, secs] = await Promise.all([io.slot(), io.slotSeconds()]);
    // Every account in two or three RPC calls: treasury, then per agent its key, wallet, config and pUSDC account.
    const keys = [this.treasury.publicKey, ...this.agents.flatMap((a) => [a.keys.agent.publicKey, a.keys.wallet, a.keys.config, ata(a.keys.wallet, this.opts.mint, TOKEN_PROGRAM)])];
    const accts = await io.many(keys);
    const sol = (i: number) => Number(accts[i]?.lamports ?? 0n) / LAMPORTS_PER_SOL;
    const agents = this.agents.map((a, n) => {
      const base = 1 + 4 * n;
      const cfg = accts[base + 2];
      const swig = cfg ? Swig.fromRawAccountData(a.keys.config, cfg.data) : null;
      const m = swig ? mandateOf(swig, a.keys.agent.publicKey, this.opts.mint) : null;
      const usdc = accts[base + 3];
      return {
        name: a.persona.name,
        archetype: a.persona.archetype,
        agentKey: a.keys.agent.publicKey.toBase58(),
        wallet: a.keys.wallet.toBase58(),
        walletExists: !!swig,
        agentSol: sol(base),
        walletSol: sol(base + 1),
        pusdc: usdc && usdc.data.length >= 72 ? Number(Buffer.from(usdc.data).readBigUInt64LE(64)) / 1e6 : 0,
        mandate: m
          ? {
              approved: !!m.agent,
              budgetLeft: Number(m.remaining) / 1e6,
              solAllowanceLeft: Number(m.solRemaining) / 1e9,
              hoursLeft: m.expirySlot > slot ? Math.round((Number(m.expirySlot - slot) * secs) / 360) / 10 : 0,
            }
          : null,
        lastTrades: a.trades.slice(0, 5),
      };
    });
    return { treasury: { address: this.treasury.publicKey.toBase58(), sol: sol(0) }, slot: slot.toString(), agents };
  }

  // ---------------------------------------------------------------- state between restarts

  private loadState() {
    const f = this.opts.stateFile;
    if (!f) return;
    try {
      const s = JSON.parse(readFileSync(f, "utf8")) as { agents?: { name: string; trades?: TradeRecord[]; entries?: AgentState["entries"] }[] };
      for (const x of s.agents ?? []) {
        const a = this.agents.find((y) => y.persona.name === x.name);
        if (!a) continue;
        a.trades = x.trades ?? [];
        a.entries = x.entries ?? {};
      }
    } catch {
      // No state yet.
    }
  }

  saveState() {
    const f = this.opts.stateFile;
    if (!f || this.opts.dryRun) return;
    try {
      mkdirSync(dirname(f), { recursive: true });
      const body = { updated: new Date(this.now()).toISOString(), agents: this.agents.map((a) => ({ name: a.persona.name, trades: a.trades, entries: a.entries })) };
      writeFileSync(`${f}.tmp`, JSON.stringify(body, null, 1));
      renameSync(`${f}.tmp`, f);
    } catch (e) {
      this.log(`state not saved: ${e instanceof Error ? e.message : String(e)}`);
    }
  }
}

/** Setup order: scouts first, then by activity. */
const priority = (p: Persona) => (p.archetype === "scout" ? 10 : 0) + p.activity;

function shuffle<T>(xs: T[], r: Rng): T[] {
  const out = [...xs];
  for (let i = out.length - 1; i > 0; i--) {
    const j = Math.floor(r.next() * (i + 1));
    [out[i], out[j]] = [out[j], out[i]];
  }
  return out;
}

function sleep(ms: number, signal?: AbortSignal): Promise<void> {
  return new Promise((resolve) => {
    const t = setTimeout(resolve, ms);
    signal?.addEventListener("abort", () => {
      clearTimeout(t);
      resolve();
    });
  });
}
