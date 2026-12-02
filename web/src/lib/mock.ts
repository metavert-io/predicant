/**
 * Mock data source (VITE_MOCK=1): fixtures in the exact docs/API.md shapes and
 * a small simulation (slots tick, a keeper clears batches with the real
 * clearing code, bots place orders), so every page renders and every flow can
 * be clicked through with no network. Everything it shows is labelled as a demo.
 */
import { sha256 } from "@noble/hashes/sha2";
import { PublicKey } from "@solana/web3.js";
import type { Action } from "./actions";
import { findMask, PendingOrder, toFloat } from "./clearing";
import { FEEDS, SIDE } from "./constants";
import { bytesToHex, eventIdHex, EventSpec } from "./eventspec";
import { fmtScaled } from "./format";
import { LmsrState, opening, priceYes } from "./lmsr";
import { ruleText, title } from "./render";
import { applyFilter, BuiltTx, DataSource } from "./source";
import type { BatchView, FeedView, HistoryPoint, MarketDetail, MarketFilter, MarketView, OrderView, PortfolioView, PositionView, StakesView, StreamMessage } from "./types";
import { stakePayouts } from "./payouts";

const key = (seed: string) => new PublicKey(sha256(new TextEncoder().encode(seed))).toBase58();

export const DEMO_WALLET = key("predicant-demo-wallet");
const MOCK_USDC = key("predicant-mock-usdc");
const KEEPER = key("predicant-keeper");
const BOTS = [key("bot-1"), key("bot-2"), key("bot-3"), key("bot-4")];
const SOL = FEEDS[0];

const U = 1_000_000; // one USDC / one share in base units
const SLOT0 = 412_345_000;

/** Deterministic pseudo-random numbers so screenshots are stable. */
function rng(seed: number) {
  let x = seed >>> 0;
  return () => {
    x = (x * 1664525 + 1013904223) >>> 0;
    return x / 2 ** 32;
  };
}

interface MockMarket {
  view: MarketView;
  q: LmsrState;
  batches: BatchView[];
  history: HistoryPoint[];
}

export class MockSource implements DataSource {
  readonly kind = "mock" as const;
  private markets = new Map<string, MockMarket>();
  private listeners = new Set<(m: StreamMessage) => void>();
  private startMs = Date.now();
  private balances = new Map<string, { yes: number; no: number }>();
  private usdc = 2_480 * U;
  private rand = rng(7);
  private timer: ReturnType<typeof setInterval> | null = null;

  constructor() {
    this.seed();
  }

  /** Current simulated slot (400 ms each). */
  currentSlot(): number {
    return SLOT0 + Math.floor((Date.now() - this.startMs) / 400);
  }

  private now() {
    return Math.floor(Date.now() / 1000);
  }

  // ------------------------------------------------------------------ fixtures

  private make(
    name: string,
    spec: EventSpec,
    rule: MarketView["rule"],
    opts: Partial<MarketView> & { b: number; bps: number; walk: number; points: number; seed: number; drift?: number },
  ): MockMarket {
    const address = key(`market-${name}`);
    const o = opening(opts.b, opts.bps);
    const q: LmsrState = { qYes: o.qYes, qNo: o.qNo, b: opts.b };
    const r = rng(opts.seed);
    const history: HistoryPoint[] = [];
    let p = opts.bps / 10_000;
    const slot = this.currentSlot();
    for (let i = 0; i < opts.points; i++) {
      p = Math.min(0.97, Math.max(0.03, p + (r() - 0.5) * opts.walk + (opts.drift ?? 0)));
      history.push({ slot: slot - (opts.points - i) * 900, ts: this.now() - (opts.points - i) * 360, price_yes: p, volume: Math.round((5 + r() * 60) * U) });
    }
    // Put the LMSR state where the history ends.
    q.qYes = opts.b * Math.log(p / (1 - p));
    q.qNo = 0;
    const kind = (opts.rule_kind ?? "pyth_price") as MarketView["rule_kind"];
    const view: MarketView = {
      address,
      event_id: eventIdHex(spec),
      creator: opts.creator ?? key(`creator-${name}`),
      title: title(kind, rule, spec.closeTs),
      rule_kind: kind,
      rule,
      rule_text: ruleText(kind, rule, spec.closeTs),
      close_ts: spec.closeTs,
      created_ts: this.now() - opts.points * 360 - 600,
      status: opts.status ?? "trading",
      outcome: opts.outcome ?? "none",
      price_yes: priceYes(q),
      q_yes: String(Math.round(q.qYes)),
      q_no: "0",
      b: opts.b,
      subsidy: o.subsidy,
      initial_price_bps: opts.bps,
      fee_bps: opts.fee_bps ?? 100,
      batch_slots: opts.batch_slots ?? 10,
      challenge_slots: opts.challenge_slots ?? 150,
      keeper_bounty: 2 * U,
      volume: history.reduce((a, h) => a + h.volume, 0),
      trades: opts.points * 3,
      collateral_mint: MOCK_USDC,
      collateral_decimals: 6,
      yes_mint: key(`yes-${name}`),
      no_mint: key(`no-${name}`),
      vault_balance: o.subsidy + history.reduce((a, h) => a + h.volume, 0) / 2,
      open_batch: null,
      next_batch_id: opts.points + 1,
      next_to_clear: opts.points + 1,
      observation: opts.observation ?? null,
      question: opts.question ?? null,
      max_vault: opts.max_vault,
      slot,
    };
    const batches: BatchView[] = [];
    return { view, q, batches, history };
  }

  private seed() {
    const now = this.now();
    const hour = 3600;
    const at21 = (days: number) => Math.floor((now + days * 86_400) / 86_400) * 86_400 + 21 * hour;
    const solRule = (cmp: "gte" | "lt", price: number, closeTs: number): { spec: EventSpec; rule: MarketView["rule"] } => {
      const threshold = BigInt(Math.round(price * 1e8));
      return {
        spec: { version: 1, closeTs, rule: { kind: "pyth_price", feedId: SOL.feedIdHex, cmp, threshold, expo: -8, maxConfBps: 100, maxDelaySecs: 60 } },
        rule: {
          feed_id: SOL.feedIdHex,
          feed_symbol: "SOL/USD",
          feed_account: SOL.account,
          cmp,
          threshold: Number(threshold),
          expo: -8,
          threshold_display: fmtScaled(threshold, -8),
          max_conf_bps: 100,
          max_delay_secs: 60,
        },
      };
    };

    // 1. SOL/USD price market, mid-trading, with an open batch.
    const a = solRule("gte", 150, at21(4));
    const m1 = this.make("sol-150", a.spec, a.rule, { b: 500 * U, bps: 4500, walk: 0.035, points: 64, seed: 11 });
    this.markets.set(m1.view.address, m1);
    this.openBatch(m1, [
      { owner: BOTS[0], side: "yes", action: "buy", shares: 120 * U, limit: 60 * U },
      { owner: BOTS[1], side: "no", action: "buy", shares: 45 * U, limit: 30 * U },
      { owner: BOTS[2], side: "yes", action: "buy", shares: 30 * U, limit: 15 * U },
    ]);
    // An older cleared batch in which the demo wallet's order was filled but not yet delivered.
    const cleared: BatchView = {
      address: key("batch-sol-150-62"),
      market: m1.view.address,
      id: m1.view.next_to_clear - 2,
      status: "cleared",
      open_slot: this.currentSlot() - 1900,
      close_slot: this.currentSlot() - 1890,
      cleared_slot: this.currentSlot() - 1888,
      price_yes: 0.4412,
      price_no: 0.5611,
      orders: [
        { index: 0, owner: DEMO_WALLET, side: "yes", action: "buy", shares: 50 * U, limit: 23 * U, state: "filled", amount: 22_060_000, fee: 220_600 },
        { index: 1, owner: BOTS[3], side: "no", action: "buy", shares: 20 * U, limit: 12 * U, state: "claimed", amount: 11_222_000, fee: 112_220 },
      ],
    };
    m1.batches.push(cleared);

    // 2. Settled SOL market.
    const s = solRule("lt", 120, now - 2 * 86_400);
    const m2 = this.make("sol-120", s.spec, s.rule, {
      b: 300 * U,
      bps: 3000,
      walk: 0.04,
      drift: -0.004,
      points: 48,
      seed: 5,
      status: "settled",
      outcome: "no",
      observation: { value: 13_752_310_000, value_display: "137.5231", publish_time: now - 2 * 86_400 + 1, by: KEEPER, challenge_end_slot: this.currentSlot() - 400_000 },
    });
    m2.view.created_ts = now - 9 * 86_400;
    this.markets.set(m2.view.address, m2);

    // 3. Question market in its staked vote.
    const qText = "Will the Solana Foundation announce the Perps and Prediction Markets hackathon winners before 15 January 2027?";
    const qSpec: EventSpec = { version: 1, closeTs: now - 6 * hour, rule: { kind: "question", text: qText, source: "solana.org/news", proposalBond: BigInt(20 * U) } };
    const m3 = this.make("q-winners", qSpec, { text: qText, source: "solana.org/news", proposal_bond: 20 * U }, {
      rule_kind: "question",
      b: 200 * U,
      bps: 5000,
      walk: 0.05,
      points: 36,
      seed: 3,
      status: "voting",
      max_vault: 500 * U,
      challenge_slots: 9000,
      question: {
        proposed_outcome: "yes",
        current_bond: 80 * U,
        dispute_round: 2,
        challenge_end_slot: 0,
        vote_commit_end_slot: this.currentSlot() + 5400,
        vote_reveal_end_slot: this.currentSlot() + 14_400,
        votes: { yes: 0, no: 0, invalid: 0 },
        total_stake: 340 * U,
      },
    });
    this.markets.set(m3.view.address, m3);

    // 4. Token-balance fundraising market.
    const fund = key("fundraising-usdc-account");
    const fSpec: EventSpec = { version: 1, closeTs: at21(26), rule: { kind: "token_balance", account: fund, cmp: "gte", threshold: BigInt(10_000 * U) } };
    const m4 = this.make("fund-10k", fSpec, { account: fund, cmp: "gte", threshold: 10_000 * U, token_decimals: 6, token_symbol: "USDC" }, {
      rule_kind: "token_balance",
      b: 400 * U,
      bps: 5500,
      walk: 0.03,
      drift: 0.002,
      points: 40,
      seed: 21,
    });
    this.markets.set(m4.view.address, m4);

    // 5. Question market with a proposal waiting out its challenge window.
    const q2Text = "Will Solana mainnet produce blocks for all of 1 to 7 January 2027 without a cluster restart?";
    const q2Spec: EventSpec = { version: 1, closeTs: now - 2 * hour, rule: { kind: "question", text: q2Text, source: "status.solana.com", proposalBond: BigInt(25 * U) } };
    const m5 = this.make("q-uptime", q2Spec, { text: q2Text, source: "status.solana.com", proposal_bond: 25 * U }, {
      rule_kind: "question",
      b: 250 * U,
      bps: 8000,
      walk: 0.025,
      points: 30,
      seed: 9,
      status: "proposed",
      max_vault: 600 * U,
      challenge_slots: 9000,
      question: {
        proposed_outcome: "yes",
        current_bond: 25 * U,
        dispute_round: 0,
        challenge_end_slot: this.currentSlot() + 6100,
        vote_commit_end_slot: 0,
        vote_reveal_end_slot: 0,
        votes: { yes: 0, no: 0, invalid: 0 },
        total_stake: 0,
      },
    });
    this.markets.set(m5.view.address, m5);

    // 6. Token supply market.
    const mint = key("community-token-mint");
    const tSpec: EventSpec = { version: 1, closeTs: at21(12), rule: { kind: "token_supply", mint, cmp: "gte", threshold: BigInt(1_000_000 * U) } };
    const m6 = this.make("supply-1m", tSpec, { mint, cmp: "gte", threshold: 1_000_000 * U, token_decimals: 6 }, {
      rule_kind: "token_supply",
      b: 150 * U,
      bps: 3500,
      walk: 0.03,
      points: 22,
      seed: 33,
    });
    this.markets.set(m6.view.address, m6);

    // 7. A question settled by its vote, where the demo wallet proposed the winner and voted for it.
    const q3Text = "Will the Firedancer validator client be running on more than 20% of mainnet stake on 1 December 2026?";
    const q3Spec: EventSpec = { version: 1, closeTs: now - 3 * 86_400, rule: { kind: "question", text: q3Text, source: "validators.app", proposalBond: BigInt(20 * U) } };
    const m7 = this.make("q-firedancer", q3Spec, { text: q3Text, source: "validators.app", proposal_bond: 20 * U }, {
      rule_kind: "question",
      b: 200 * U,
      bps: 4000,
      walk: 0.04,
      drift: 0.006,
      points: 40,
      seed: 17,
      status: "settled",
      outcome: "yes",
      max_vault: 500 * U,
      challenge_slots: 9000,
      question: {
        proposed_outcome: "yes",
        current_bond: 80 * U,
        dispute_round: 2,
        challenge_end_slot: 0,
        vote_commit_end_slot: this.currentSlot() - 30_000,
        vote_reveal_end_slot: this.currentSlot() - 20_000,
        votes: { yes: 260 * U, no: 90 * U, invalid: 0 },
        total_stake: 380 * U,
        tied: false,
        bond_totals: { yes: 100 * U, no: 40 * U, invalid: 0 },
      },
    });
    m7.view.created_ts = now - 12 * 86_400;
    this.markets.set(m7.view.address, m7);
    this.stakeFixtures.set(m7.view.address, {
      bonds: [
        { round: 0, outcome: "yes", amount: 20 * U, claimed: false },
        { round: 2, outcome: "yes", amount: 80 * U, claimed: false },
      ],
      vote: { stake: 60 * U, revealed: true, choice: "yes", claimed: false },
    });

    // The demo wallet's holdings.
    this.balances.set(m1.view.address, { yes: 180 * U, no: 0 });
    this.balances.set(m2.view.address, { yes: 0, no: 95 * U });
    this.balances.set(m4.view.address, { yes: 60 * U, no: 25 * U });
    this.balances.set(m3.view.address, { yes: 40 * U, no: 0 });
    this.balances.set(m7.view.address, { yes: 35 * U, no: 0 });
  }

  private stakeFixtures = new Map<string, StakesView>();

  async stakes(m: MarketView, owner: string): Promise<StakesView> {
    const s = owner === DEMO_WALLET ? this.stakeFixtures.get(m.address) : undefined;
    return structuredClone(s ?? { bonds: [], vote: null });
  }

  private openBatch(m: MockMarket, orders: Array<Omit<OrderView, "index" | "state" | "amount" | "fee">>): BatchView {
    const slot = this.currentSlot();
    const id = m.view.next_batch_id;
    const b: BatchView = {
      address: key(`batch-${m.view.address}-${id}`),
      market: m.view.address,
      id,
      status: "open",
      open_slot: slot,
      close_slot: slot + m.view.batch_slots + 6,
      cleared_slot: 0,
      price_yes: null,
      price_no: null,
      orders: orders.map((o, index) => ({ ...o, index, state: "pending", amount: 0, fee: 0 })),
    };
    m.batches.unshift(b);
    m.view.next_batch_id = id + 1;
    m.view.open_batch = { id, close_slot: b.close_slot, orders: b.orders.length };
    return b;
  }

  // ------------------------------------------------------------------ simulation

  private emit(msg: StreamMessage) {
    this.listeners.forEach((l) => l(msg));
  }

  private tick() {
    const slot = this.currentSlot();
    for (const m of this.markets.values()) {
      m.view.slot = slot;
      const open = m.batches.find((b) => b.status === "open");
      if (open && slot >= open.close_slot + 2) this.clear(m, open, slot);
      // Keepers deliver filled orders a little after clearing (not the demo wallet's old one).
      for (const b of m.batches) {
        if (b.status !== "cleared" || slot < b.cleared_slot + 6) continue;
        for (const o of b.orders) {
          if (o.state === "filled" || o.state === "excluded") {
            if (o.owner === DEMO_WALLET && b.cleared_slot < SLOT0) continue;
            this.deliver(m, o);
          }
        }
      }
      // Bots trade on the open SOL and fundraising markets now and then.
      if (m.view.status === "trading" && !m.view.open_batch && this.rand() < 0.035 && m.view.rule_kind !== "token_supply") {
        const side = this.rand() < m.view.price_yes ? "yes" : "no";
        const shares = Math.round(10 + this.rand() * 80) * U;
        const p = side === "yes" ? m.view.price_yes : 1 - m.view.price_yes;
        this.openBatch(m, [{ owner: BOTS[Math.floor(this.rand() * BOTS.length)], side, action: "buy", shares, limit: Math.ceil(shares * Math.min(0.99, p * 1.2)) }]);
        this.emit({ type: "order_placed", market: m.view.address, slot });
      }
    }
  }

  private deliver(m: MockMarket, o: OrderView) {
    if (o.owner === DEMO_WALLET) {
      const h = this.balances.get(m.view.address) ?? { yes: 0, no: 0 };
      if (o.state === "filled" && o.action === "buy") {
        h[o.side] += o.shares;
        this.usdc += o.limit - o.amount - o.fee;
      } else if (o.state === "filled") this.usdc += o.amount - o.fee;
      else if (o.action === "buy") this.usdc += o.limit;
      else h[o.side] += o.shares;
      this.balances.set(m.view.address, h);
    }
    o.state = "claimed";
  }

  private clear(m: MockMarket, b: BatchView, slot: number) {
    const orders: PendingOrder[] = b.orders.map((o) => ({ side: o.side === "yes" ? SIDE.yes : SIDE.no, isBuy: o.action === "buy", shares: BigInt(o.shares), limit: BigInt(o.limit) }));
    const { clearing } = findMask(m.q, orders, m.view.fee_bps);
    let volume = 0;
    clearing.fills.forEach((f, i) => {
      const o = b.orders[i];
      o.state = f.state;
      o.amount = Number(f.amount);
      o.fee = Number(f.fee);
      volume += o.amount;
    });
    m.q = { ...m.q, qYes: m.q.qYes + clearing.dYes, qNo: m.q.qNo + clearing.dNo };
    b.status = "cleared";
    b.cleared_slot = slot;
    b.price_yes = clearing.dYes !== 0 || b.orders.some((o) => o.side === "yes") ? toFloat(clearing.priceYes) : null;
    b.price_no = b.orders.some((o) => o.side === "no") ? toFloat(clearing.priceNo) : null;
    const v = m.view;
    v.price_yes = priceYes(m.q);
    v.q_yes = String(Math.round(m.q.qYes));
    v.q_no = String(Math.round(m.q.qNo));
    v.volume += volume;
    v.trades += clearing.fills.filter((f) => f.state === "filled").length;
    v.next_to_clear = b.id + 1;
    v.open_batch = null;
    v.vault_balance += volume;
    m.history.push({ slot, ts: this.now(), price_yes: v.price_yes, volume });
    // Keep at most 10 batches, like the gateway's detail view.
    m.batches = m.batches.slice(0, 10);
    this.emit({ type: "batch_cleared", market: v.address, slot, batch_id: b.id });
  }

  // ------------------------------------------------------------------ reads

  async listMarkets(filter: MarketFilter) {
    return { slot: this.currentSlot(), markets: applyFilter([...this.markets.values()].map((m) => structuredClone(m.view)), filter) };
  }

  async getMarket(address: string): Promise<MarketDetail> {
    const m = this.markets.get(address);
    if (!m) throw new Error("No market at this address in the demo data.");
    return { slot: this.currentSlot(), market: structuredClone(m.view), batches: structuredClone(m.batches) };
  }

  async history(address: string): Promise<HistoryPoint[]> {
    return structuredClone(this.markets.get(address)?.history ?? []);
  }

  async portfolio(owner: string): Promise<PortfolioView> {
    const positions: PositionView[] = [];
    const unclaimed: PortfolioView["unclaimed"] = [];
    for (const m of this.markets.values()) {
      if (owner === DEMO_WALLET) {
        const h = this.balances.get(m.view.address);
        if (h && (h.yes || h.no)) {
          const v = m.view;
          const redeemable = v.status !== "settled" ? 0 : v.outcome === "yes" ? h.yes : v.outcome === "no" ? h.no : Math.floor((h.yes + h.no) / 2);
          positions.push({ market: v.address, title: v.title, yes: h.yes, no: h.no, status: v.status, outcome: v.outcome, redeemable });
        }
      }
      for (const b of m.batches) {
        if (b.status !== "cleared") continue;
        for (const o of b.orders) {
          if (o.owner === owner && (o.state === "filled" || o.state === "excluded")) {
            unclaimed.push({ market: m.view.address, title: m.view.title, batch_id: b.id, order: structuredClone(o), price: o.side === "yes" ? b.price_yes : b.price_no });
          }
        }
      }
    }
    return { slot: this.currentSlot(), positions, usdc: owner === DEMO_WALLET ? this.usdc : 0, unclaimed };
  }

  async feeds(): Promise<FeedView[]> {
    const t = (Date.now() - this.startMs) / 1000;
    const price = 141.86 + Math.sin(t / 9) * 0.42 + Math.sin(t / 2.3) * 0.08;
    return [{ symbol: "SOL/USD", feed_id: SOL.feedIdHex, account: SOL.account, price, publish_time: this.now() }];
  }

  async slot(): Promise<number> {
    return this.currentSlot();
  }

  subscribe(onMessage: (m: StreamMessage) => void): () => void {
    this.listeners.add(onMessage);
    if (!this.timer) this.timer = setInterval(() => this.tick(), 400);
    return () => {
      this.listeners.delete(onMessage);
      if (!this.listeners.size && this.timer) {
        clearInterval(this.timer);
        this.timer = null;
      }
    };
  }

  async build(): Promise<BuiltTx> {
    throw new Error("Demo mode does not build real transactions.");
  }

  async faucet(owner: string): Promise<{ signature: string }> {
    if (owner === DEMO_WALLET) this.usdc += 1000 * U;
    return { signature: bytesToHex(sha256(new TextEncoder().encode(String(Date.now())))).slice(0, 64) };
  }

  /** Apply an action to the demo state (what the program would do once the transaction lands). */
  execute(a: Action): { extra?: Record<string, unknown> } {
    const slot = this.currentSlot();
    if (a.type === "create") {
      return { extra: { market: [...this.markets.keys()][0] } };
    }
    const m = this.markets.get(a.market.address);
    if (!m) throw new Error("Unknown demo market.");
    const v = m.view;
    switch (a.type) {
      case "order": {
        let open = m.batches.find((b) => b.status === "open" && slot < b.close_slot);
        if (!open) open = this.openBatch(m, []);
        if (a.action === "buy") this.usdc -= Number(a.limit);
        else {
          const h = this.balances.get(v.address) ?? { yes: 0, no: 0 };
          h[a.side] -= Number(a.shares);
          this.balances.set(v.address, h);
        }
        open.orders.push({ index: open.orders.length, owner: a.owner, side: a.side, action: a.action, shares: Number(a.shares), limit: Number(a.limit), state: "pending", amount: 0, fee: 0 });
        v.open_batch = { id: open.id, close_slot: open.close_slot, orders: open.orders.length };
        this.emit({ type: "order_placed", market: v.address, slot });
        return { extra: { batch_id: open.id } };
      }
      case "claim": {
        const b = m.batches.find((x) => x.id === a.batchId);
        const o = b?.orders[a.index];
        if (o) this.deliver(m, o);
        return {};
      }
      case "sets": {
        const h = this.balances.get(v.address) ?? { yes: 0, no: 0 };
        const amt = Number(a.amount);
        if (a.mint) {
          this.usdc -= amt;
          h.yes += amt;
          h.no += amt;
        } else {
          this.usdc += amt;
          h.yes -= amt;
          h.no -= amt;
        }
        this.balances.set(v.address, h);
        return {};
      }
      case "redeem": {
        const h = this.balances.get(v.address) ?? { yes: 0, no: 0 };
        const paid = v.outcome === "yes" ? h.yes : v.outcome === "no" ? h.no : Math.floor((h.yes + h.no) / 2);
        this.usdc += paid;
        this.balances.set(v.address, { yes: 0, no: 0 });
        return { extra: { paid } };
      }
      case "bond": {
        this.usdc -= Number(a.amount);
        const q = v.question!;
        q.dispute_round = a.round;
        q.proposed_outcome = a.choice;
        q.current_bond = Number(a.amount);
        if (a.round >= 2) {
          v.status = "voting";
          q.vote_commit_end_slot = slot + v.challenge_slots;
          q.vote_reveal_end_slot = q.vote_commit_end_slot + v.challenge_slots;
        } else {
          v.status = "proposed";
          q.challenge_end_slot = slot + v.challenge_slots;
        }
        this.emit({ type: "market", market: v.address, slot });
        return {};
      }
      case "commit": {
        this.usdc -= Number(a.stake);
        v.question!.total_stake += Number(a.stake);
        this.emit({ type: "market", market: v.address, slot });
        return {};
      }
      case "reveal": {
        return {};
      }
      case "claimBond":
      case "claimVote": {
        const s = this.stakeFixtures.get(v.address);
        const pay = s ? stakePayouts(v, s) : null;
        if (s && pay) {
          if (a.type === "claimBond") {
            const b = s.bonds.find((x) => x.round === a.round);
            if (b && !b.claimed) {
              this.usdc += pay.bonds.get(b.round) ?? 0;
              b.claimed = true;
            }
          } else if (s.vote && !s.vote.claimed) {
            this.usdc += pay.vote;
            s.vote.claimed = true;
          }
        }
        return {};
      }
      case "observe":
      case "settle":
        return {};
    }
  }
}

let instance: MockSource | null = null;
export function mockSource(): MockSource {
  if (!instance) instance = new MockSource();
  return instance;
}
