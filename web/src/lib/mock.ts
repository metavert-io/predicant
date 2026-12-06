/**
 * Mock data source (VITE_MOCK=1): fixtures in the exact docs/API.md shapes and
 * a small simulation (slots tick, a keeper clears batches with the real
 * clearing code, bots place orders), so every page renders and every flow can
 * be clicked through with no network. Everything it shows is labelled as a demo.
 */
import { sha256 } from "@noble/hashes/sha2";
import { invalidTerms, redeemable as redeemableAmount } from "./invalid";
import { hiddenReason } from "./listing";
import { PublicKey } from "@solana/web3.js";
import type { Action } from "./actions";
import { findMask, PendingOrder, toFloat } from "./clearing";
import { DEVNET_DONATE_ADDRESS } from "./config";
import { FEEDS, marketTradingEnd, SIDE } from "./constants";
import { bytesToHex, eventIdHex, EventSpec, SourceSpec, statementDigest, WebRuleSpec } from "./eventspec";
import { fmtScaled } from "./format";
import { ordersInBatches } from "./portfolio";
import { LmsrState, opening, priceYes } from "./lmsr";
import { pythRuleView } from "./price";
import { ruleContext } from "./context";
import { awcLookup } from "./airports";
import AWC_FIXTURE from "./fixtures-api/awc-metar.json";
import * as pda from "./pda";
import { headline, ruleSymbolic, ruleText, title } from "./render";
import { applyFilter, BuiltTx, DataSource } from "./source";
import type {
  SportsContext,
  WeatherContext,
  FaucetClaim,
  FaucetStatus,
  TotalsView,
  WalletHistoryView,
  HistoryMarket,
  HistoryFill,
  BatchView,
  EvidenceView,
  ExplainerView,
  MetarLookupView,
  FeedView,
  HistoryPoint,
  MarketDetail,
  MarketFilter,
  MarketView,
  OrderView,
  PortfolioView,
  PositionView,
  SightingView,
  StreamMessage,
  TradesPage,
  TradesQuery,
  TradeView,
  WebSourceView,
  WitnessBoardView,
  WitnessPaymentView,
  WitnessView,
} from "./types";
import { pageOf } from "./trades";
import { payoffsFromAccounts } from "./payoff";
import {
  defaultThreshold,
  DEFAULT_MAX_OBLIGATION_SECS,
  espnMlbSideSource,
  espnTemplate,
  mlbTemplate,
  noaaTemplate,
  sightingStatement,
  signDigest,
  treasuryTemplate,
  WEB_RESULT,
  WebDraft,
  webRuleView,
  witnessAddressOf,
} from "./webproof";
import { friendlyErrorText } from "./send";

const key = (seed: string) => new PublicKey(sha256(new TextEncoder().encode(seed))).toBase58();

export const DEMO_WALLET = key("predicant-demo-wallet");
/** Predicant's devnet test USDC (a dollar stablecoin the warnings know). */
const MOCK_USDC = "RD11Y2hL8rJNQVz4FcY7vcvJu2WPQQ4Q7hiJixJHKcv";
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

/** Demo witness keys: derived from fixed seeds so the fixtures' signatures really verify. */
const WITNESS_KEYS = [0, 1, 2, 3, 4].map((i) => sha256(new TextEncoder().encode(`predicant-demo-witness-${i}`)));
const WITNESS_ADDRS = WITNESS_KEYS.map(witnessAddressOf);
const SOL_LAMPORTS = 1_000_000_000;
/** The faucet's one-time SOL (the gateway's default, 0.03 SOL), and its answer once a wallet has had it. */
const MOCK_FAUCET_SOL = 30_000_000;
const SOL_TAKEN = "This wallet already got its one-time SOL from this faucet.";

interface MockMarket {
  view: MarketView;
  evidence?: EvidenceView | null;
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
  /** Every order as a trade row (GET /v1/trades in demo form). */
  private tradeRows = new Map<string, TradeView>();

  constructor() {
    this.seed();
    // `?demo=no-cash` (before the #): the demo wallet holds its shares but no pUSDC,
    // so a sell can't pay the placement fee until the faucet sends some.
    if (demoScenario() === "no-cash") this.usdc = 0;
    // Like the gateway: every `title` (markets, trades, positions) is the readable headline.
    for (const m of this.markets.values()) m.view.title = headline(m.view);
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
      created_ts: opts.created_ts ?? this.now() - opts.points * 360 - 600,
      status: opts.status ?? "trading",
      outcome: opts.outcome ?? "none",
      price_yes: priceYes(q),
      invalid: invalidTerms({
        status: opts.status ?? "trading",
        outcome: opts.outcome ?? "none",
        rule_kind: kind,
        price_avg_ppm: Math.round(priceYes(q) * 1_000_000),
        price_avg_ts: this.now() - 600,
        invalid_yes_ppm: Math.round(priceYes(q) * 1_000_000),
      }),
      q_yes: String(Math.round(q.qYes)),
      q_no: "0",
      b: opts.b,
      subsidy: o.subsidy,
      initial_price_bps: opts.bps,
      fee_bps: opts.fee_bps ?? 200,
      batch_slots: opts.batch_slots ?? 10,
      challenge_slots: opts.challenge_slots ?? 150,
      keeper_bounty: 2 * U,
      // Placement fee (burned at clearing), clearing reward and reserve as the create page's defaults.
      order_fee: U / 100,
      clear_reward: U / 100,
      clear_budget: U - Math.min(opts.points, 40) * (U / 100),
      volume: history.reduce((a, h) => a + h.volume, 0),
      trades: opts.points * 3,
      collateral_mint: MOCK_USDC,
      collateral_decimals: 6,
      // Predicant's devnet test dollar has no freeze authority.
      collateral_freezable: false,
      yes_mint: key(`yes-${name}`),
      no_mint: key(`no-${name}`),
      vault_balance: o.subsidy + history.reduce((a, h) => a + h.volume, 0) / 2,
      open_batch: null,
      next_batch_id: opts.points + 1,
      next_to_clear: opts.points + 1,
      observation: opts.observation ?? null,
      retired: opts.retired,
      max_vault: opts.max_vault ?? null,
      tags: opts.tags ?? [],
      ...(opts.test ? { test: true } : {}),
      slot,
    };
    view.rule_symbolic = ruleSymbolic(kind, rule, spec.closeTs, view.created_ts);
    const batches: BatchView[] = [];
    return { view, q, batches, history };
  }

  private seed() {
    const now = this.now();
    const hour = 3600;
    const at21 = (days: number) => Math.floor((now + days * 86_400) / 86_400) * 86_400 + 21 * hour;
    // Price markets name wrapped SOL and list four witnesses (3 of 4 for each opening check).
    const solRule = (cmp: "gte" | "lt", price: number, closeTs: number): { spec: EventSpec; rule: MarketView["rule"] } => {
      const level = BigInt(Math.round(price * 1e8));
      const witnesses = WITNESS_ADDRS.slice(0, 4);
      const spec: EventSpec = {
        version: 1,
        closeTs,
        rule: { kind: "pyth_price", feedId: SOL.feedIdHex, expo: -8, mint: SOL.mint, test: { type: "level", cmp, level }, maxConfBps: 100, maxDelaySecs: 120, witnesses, threshold: 3 },
      };
      const rule = pythRuleView({
        feed_id: SOL.feedIdHex,
        expo: -8,
        mint: SOL.mint,
        test: { type: "level", cmp, level: level.toString() },
        max_conf_bps: 100,
        max_delay_secs: 120,
        witnesses,
        threshold: 3,
      }) as unknown as MarketView["rule"];
      return { spec, rule };
    };
    /** What the opening checks recorded: volume checked, then a Pyth opening price, just before the market opened. */
    const qualified = (v: MarketView, openPrice: number) => {
      const p = BigInt(Math.round(openPrice * 1e8));
      v.volume_checked_ts = v.created_ts - 95;
      v.open_price = p.toString();
      v.open_price_display = fmtScaled(p, -8);
      v.open_publish_time = v.created_ts - 40;
    };

    // 1. SOL/USD price market, mid-trading, with an open batch.
    const a = solRule("gte", 150, at21(4));
    const m1 = this.make("sol-150", a.spec, a.rule, { b: 500 * U, bps: 4500, walk: 0.035, points: 64, seed: 11, tags: ["sol", "crypto"] });
    qualified(m1.view, 146.37);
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
      tags: ["sol", "crypto"],
      status: "settled",
      outcome: "no",
      observation: { value: 13_752_310_000, value_display: "137.5231", publish_time: now - 2 * 86_400 + 1, by: KEEPER, challenge_end_slot: this.currentSlot() - 400_000 },
    });
    m2.view.created_ts = now - 9 * 86_400;
    qualified(m2.view, 131.12);
    this.markets.set(m2.view.address, m2);

    // 3. Two markets the lists leave out (lib/listing.ts) that still open by their address:
    // a test market (the live end-to-end check makes one every run and the operator marks it
    // through the gateway), and an INVALID result from the testing period before launch.
    const t = solRule("gte", 1, at21(1));
    const mt = this.make("e2e-test", t.spec, t.rule, { b: 5 * U, bps: 5000, walk: 0.01, points: 6, seed: 23, test: true, creator: key("e2e-run-wallet") });
    qualified(mt.view, 140.2);
    this.markets.set(mt.view.address, mt);
    const iv = solRule("gte", 200, now - 2 * 86_400 - 3 * hour);
    const mi = this.make("sol-200-invalid", iv.spec, iv.rule, { b: 50 * U, bps: 5000, walk: 0.02, points: 12, seed: 29, status: "settled", outcome: "invalid" });
    mi.view.created_ts = now - 5 * 86_400;
    qualified(mi.view, 131.4);
    this.markets.set(mi.view.address, mi);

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

    this.seedWeb(now);

    // What a gateway adds to each market (context.rs): the rule's own context where the web
    // fixtures didn't give one (their games and station come from their sources).
    for (const m of this.markets.values()) {
      if (m.view.context === undefined) m.view.context = ruleContext(m.view);
    }

    // The demo wallet's holdings.
    this.balances.set(m1.view.address, { yes: 180 * U, no: 0 });
    this.balances.set(m2.view.address, { yes: 0, no: 95 * U });
    this.balances.set(m4.view.address, { yes: 60 * U, no: 25 * U });
  }

  // ------------------------------------------------------------------ web-proof fixtures

  private witnessList: WitnessView[] = [];
  private sourceList: WebSourceView[] = [];
  private notes = new Map<string, string>();

  /** A witness's signed sighting of one of the market's sources, with a real signature from its demo key. */
  private sighting(source: SourceSpec, witness: number, fetchedAt: number, extracted: string, result: number): SightingView {
    const s: SightingView = {
      witness: WITNESS_ADDRS[witness],
      fetched_at: fetchedAt,
      http_status: 200,
      content_sha256: bytesToHex(sha256(new TextEncoder().encode(`${source.url}|${fetchedAt}|${extracted}|${witness}`))),
      extracted,
    };
    const digest = statementDigest(sightingStatement(source, s, result));
    s.signature = bytesToHex(signDigest(WITNESS_KEYS[witness], digest));
    return s;
  }

  private webMarket(
    name: string,
    draft: WebDraft,
    witnesses: number[],
    closeTs: number,
    opts: Partial<MarketView> & { b: number; bps: number; walk: number; points: number; seed: number; drift?: number },
  ): { m: MockMarket; rule: WebRuleSpec } {
    const threshold = defaultThreshold(witnesses.length)!;
    const rule: WebRuleSpec = {
      kind: "web_proof",
      sources: draft.sources,
      sourcesNeeded: draft.sourcesNeeded,
      witnesses: witnesses.map((i) => WITNESS_ADDRS[i]),
      threshold,
      maxAgeSecs: draft.maxAgeSecs,
      graceSecs: draft.graceSecs,
      mode: draft.mode,
      observeAfter: draft.observeAfter,
    };
    const view = webRuleView({
      sources: rule.sources,
      sources_needed: rule.sourcesNeeded,
      witnesses: rule.witnesses,
      threshold,
      max_age_secs: rule.maxAgeSecs,
      grace_secs: rule.graceSecs,
      mode: rule.mode,
      observe_after: rule.observeAfter,
    });
    const m = this.make(name, { version: 1, closeTs, rule }, view as unknown as MarketView["rule"], { rule_kind: "web_proof", challenge_slots: 1500, ...opts });
    m.evidence = null;
    // n × 0.25 USDC funded at opening; what's left after the payments made so far.
    m.view.witness_fee = U / 4;
    m.view.witness_budget = (witnesses.length * U) / 4;
    this.markets.set(m.view.address, m);
    return { m, rule };
  }

  /** Mark listed witnesses of a market as paid (their witness-pay receipts exist). */
  private pay(m: MockMarket, indices: number[]) {
    const list = (m.view.rule.witnesses as string[]) ?? [];
    const paid = this.paid.get(m.view.address) ?? new Set<string>();
    for (const i of indices) if (list[i]) paid.add(list[i]);
    this.paid.set(m.view.address, paid);
    m.view.witness_budget = Math.max(0, (list.length - paid.size) * (m.view.witness_fee ?? 0));
  }

  private seedWeb(now: number) {
    const slot = this.currentSlot();
    const hour = 3600;
    // As on devnet today: the first four witnesses are run by one operator on one server.
    const sharedOperator = key("witness-operator-devnet");

    this.witnessList = [
      ["Northwind Witness", 5.0, 41, 0, false],
      ["Harbor Labs", 3.0, 28, 0, false],
      ["Ostrava Node", 2.5, 17, 0, false],
      ["Quillon", 1.0, 9, 0, false],
      ["Lantern", 0, 3, slot + 180_000, true],
    ].map(([name, sol, att, unbond, slashed], i) => ({
      address: WITNESS_ADDRS[i],
      account: pda.witnessPda(WITNESS_ADDRS[i]).toBase58(),
      operator: i < 4 ? sharedOperator : key(`witness-operator-${i}`),
      name: String(name),
      endpoint: `https://witness-${i + 1}.predicant.example`,
      stake: Math.round(Number(sol) * SOL_LAMPORTS),
      registered_slot: SLOT0 - 2_000_000 + i * 90_000,
      unbond_at_slot: Number(unbond),
      slashed: Boolean(slashed),
      attestations: Number(att),
      last_attested_slot: slot - 4_000 * (i + 1),
      active: !slashed && !unbond,
      obligations_until: now + 9 * 86_400,
      max_obligation_secs: i === 3 ? 14 * 86_400 : DEFAULT_MAX_OBLIGATION_SECS,
    }));

    // 1. An NBA game from ESPN's summary, still trading: 3 of 4 witnesses (tolerates 1 faulty).
    // Trading closes at the scheduled tip-off; readings count from 2.5 hours after it.
    const tipoff = Math.floor((now + 2 * 86_400) / 1800) * 1800;
    const w1 = this.webMarket(
      "espn-bos",
      { ...espnTemplate({ sport: "basketball", league: "nba", event: "401705123", team: "BOS" }), observeAfter: tipoff + 9_000 },
      [0, 1, 2, 3],
      tipoff,
      { b: 300 * U, bps: 5500, walk: 0.04, points: 34, seed: 41, tags: ["nba", "basketball"] },
    );
    w1.m.view.context = demoGame("espn", "basketball", "NBA", "401705123", tipoff, ["Boston Celtics", "Celtics", "BOS", "14-8"], ["New York Knicks", "Knicks", "NY", "13-9"], ["TD Garden", "Boston", "MA"], "home");
    this.notes.set(
      w1.m.view.address,
      "This market asks whether the team with the abbreviation BOS is marked as the winner of ESPN game 401705123 in ESPN's public game summary. " +
        "Trading stops at the scheduled tip-off. It settles YES when 3 of the 4 listed witnesses sign that the summary, fetched after the game is marked completed, shows BOS with winner set to true; " +
        "NO when 3 sign that it shows false. While the game is not marked completed the page does not count either way. If no readable evidence is posted within " +
        "2 days after close, for example because the page changed shape, the market settles INVALID and nobody wins.",
    );

    // 2. An MLB game, 3 of 3 (every witness must sign): evidence posted three minutes ago, challenge window still open.
    const w2 = this.webMarket("mlb-home", { ...mlbTemplate({ gamePk: "778412", side: "home" }), observeAfter: now - 3 * hour }, [0, 1, 2], now - 4 * hour, {
      tags: ["mlb", "baseball"],
      b: 250 * U,
      bps: 5000,
      walk: 0.05,
      points: 28,
      seed: 52,
    });
    w2.m.view.context = demoGame("mlb", "baseball", "MLB", "778412", now - 4 * hour, ["Los Angeles Dodgers", null, null, "93-69"], ["San Diego Padres", null, null, "90-72"], ["Dodger Stadium", "Los Angeles", "CA"], "home");
    {
      const posted = now - 180;
      const sightings = [0, 1, 2].map((i) => this.sighting(w2.rule.sources[0], i, posted - 40 + i * 6, "true", WEB_RESULT.holds));
      w2.m.evidence = {
        claim: "holds",
        claim_outcome: "yes",
        sightings,
        evidence: [{ source: 0, sightings }],
        complete: true,
        challenge_source: null,
        posted_by: KEEPER,
        posted_slot: slot - 450,
        posted_ts: posted,
        challenged: false,
        challenger: null,
        challenged_ts: 0,
        challenge_sightings: [],
        settles: "yes",
      };
      w2.m.view.status = "observed";
      w2.m.view.observation = { value: 1, publish_time: posted - 28, by: KEEPER, challenge_end_slot: slot - 450 + w2.m.view.challenge_slots };
      this.pay(w2.m, [0, 1]);
    }

    // 2b. An MLB game read from two sources, MLB's Stats API and ESPN's summary, and both must
    // agree (3 of 4 witnesses on each). MLB's readings are posted; ESPN's aren't yet, so the
    // challenge window hasn't started and the market waits for the second source.
    const start2 = now - 5 * hour;
    const mlb2 = mlbTemplate({ gamePk: "778433", side: "away" });
    const w2b = this.webMarket(
      "mlb-espn-away",
      { ...mlb2, sources: [...mlb2.sources, espnMlbSideSource({ event: "401816951", side: "away" })], sourcesNeeded: 2, observeAfter: start2 + 3 * hour },
      [0, 1, 2, 3],
      start2,
      { b: 300 * U, bps: 4800, walk: 0.045, points: 32, seed: 58 },
    );
    w2b.m.view.context = demoGame("mlb", "baseball", "MLB", "778433", start2, ["New York Yankees", null, null, "94-68"], ["Boston Red Sox", null, null, "89-73"], ["Yankee Stadium", "Bronx", "NY"], "away");
    {
      const posted = now - 140;
      const sightings = [0, 1, 3].map((i, j) => this.sighting(w2b.rule.sources[0], i, posted - 50 + j * 7, "true", WEB_RESULT.holds));
      w2b.m.evidence = {
        claim: "holds",
        claim_outcome: "yes",
        sightings,
        evidence: [{ source: 0, sightings }],
        complete: false,
        challenge_source: null,
        posted_by: KEEPER,
        posted_slot: slot - 350,
        posted_ts: posted,
        challenged: false,
        challenger: null,
        challenged_ts: 0,
        challenge_sightings: [],
        settles: "waiting for more sources",
      };
      w2b.m.view.status = "observed";
      // The program sets challenge_end_slot to u64::MAX until enough sources agree.
      w2b.m.view.observation = { value: 1, publish_time: posted - 36, by: KEEPER, challenge_end_slot: Number("18446744073709551615") };
      this.pay(w2b.m, [0, 1, 3]);
    }
    this.notes.set(
      w2b.m.view.address,
      "This market asks whether the away team won MLB game 778433, and it reads two sources: MLB's own Stats API and ESPN's game summary. " +
        "It settles YES only when 3 of the 4 listed witnesses sign that each source, once it marks the game final, shows the away team as the winner. " +
        "If 2 witnesses see the opposite on either source around the claim, or if ESPN never shows the result within 2 days after close, it settles INVALID and nobody wins.",
    );

    // 3. A NOAA station reading before a deadline, 3 of 4: claimed YES, then 2 (f + 1) witnesses
    // saw the opposite around the claim, so it settles INVALID.
    const w3 = this.webMarket("noaa-knyc", noaaTemplate({ station: "KNYC", cmp: "gte", celsius: "30" }), [0, 1, 2, 3], now - 2 * hour, {
      b: 200 * U,
      bps: 3500,
      walk: 0.05,
      drift: 0.004,
      points: 30,
      seed: 63,
    });
    w3.m.view.context = { ...(ruleContext(w3.m.view) as WeatherContext), station_name: "New York City, Central Park", place: "Central Park", city: "New York City" };
    {
      const posted = now - 40 * 60;
      const fetched = posted - 3 * hour;
      const sightings = [0, 1, 3].map((i, j) => this.sighting(w3.rule.sources[0], i, fetched - 50 + j * 10, "30.6", WEB_RESULT.holds));
      const ev: EvidenceView = {
        claim: "holds",
        claim_outcome: "yes",
        sightings,
        evidence: [{ source: 0, sightings }],
        complete: true,
        challenge_source: 0,
        posted_by: KEEPER,
        posted_slot: slot - 6000,
        posted_ts: posted,
        challenged: true,
        challenger: key("challenger-1"),
        challenged_ts: now - 34 * 60,
        challenge_sightings: [2, 1].map((i, j) => this.sighting(w3.rule.sources[0], i, fetched - 20 + j * 30, "29.4", WEB_RESULT.does_not_hold)),
        settles: "invalid",
      };
      w3.m.evidence = ev;
      w3.m.view.status = "observed";
      w3.m.view.observation = { value: 3, publish_time: fetched - 30, by: KEEPER, challenge_end_slot: slot - 6000 + w3.m.view.challenge_slots };
      this.pay(w3.m, [0, 1, 2, 3]);
    }

    // 4. US debt to the penny on a date: settled YES, every witness paid. The demo wallet posted the evidence.
    const date = new Date((now - 4 * 86_400) * 1000).toISOString().slice(0, 10);
    const recordDay = Math.floor(Date.parse(`${date}T00:00:00Z`) / 1000);
    const w4 = this.webMarket(
      "treasury",
      { ...treasuryTemplate({ date, cmp: "gte", dollars: "38000000000000" }), observeAfter: recordDay + 86_400 },
      [0, 1, 2],
      recordDay + 20 * hour,
      { b: 400 * U, bps: 6000, walk: 0.03, drift: 0.003, points: 40, seed: 74, status: "settled", outcome: "yes", created_ts: now - 20 * 86_400 },
    );
    {
      const posted = recordDay + 86_400 + 15 * hour;
      const value = '"38214377951234.56"';
      const sightings = [0, 1, 2].map((i) => this.sighting(w4.rule.sources[0], i, posted - 60 + i * 9, value, WEB_RESULT.holds));
      w4.m.evidence = {
        claim: "holds",
        claim_outcome: "yes",
        sightings,
        evidence: [{ source: 0, sightings }],
        complete: true,
        challenge_source: null,
        posted_by: DEMO_WALLET,
        posted_slot: slot - 640_000,
        posted_ts: posted,
        challenged: false,
        challenger: null,
        challenged_ts: 0,
        challenge_sightings: [],
        settles: "yes",
      };
      w4.m.view.observation = { value: 1, publish_time: posted - 42, by: DEMO_WALLET, challenge_end_slot: slot - 638_500 };
      this.pay(w4.m, [0, 1, 2]);
    }

    // 5. A retired question market: nobody decides it; after close it settles INVALID.
    const qText = "Will the Solana Foundation announce the Perps and Prediction Markets hackathon winners before 15 January 2027?";
    const qRule = { text: qText, source: "solana.org/news", proposal_bond: 20 * U, retired: true };
    const q = this.make("q-winners", { version: 1, closeTs: now - 6 * hour, rule: { kind: "token_supply", mint: key("retired-question"), cmp: "gte", threshold: 0n } }, qRule, {
      rule_kind: "question",
      retired: true,
      b: 200 * U,
      bps: 5000,
      walk: 0.05,
      points: 36,
      seed: 3,
    });
    // A retired market's event id comes from its question text (it can't be re-encoded: questions are no longer created).
    q.view.event_id = bytesToHex(sha256(new TextEncoder().encode(qText)));
    this.markets.set(q.view.address, q);

    this.balances.set(w1.m.view.address, { yes: 40 * U, no: 0 });
    this.balances.set(w4.m.view.address, { yes: 75 * U, no: 0 });
    this.balances.set(q.view.address, { yes: 30 * U, no: 0 });

    this.sourceList = [
      ["api.fiscaldata.treasury.gov", 6, [18, 4, 0, 1], 0, 0],
      ["statsapi.mlb.com", 4, [11, 3, 1, 0], 0, 0],
      ["site.api.espn.com", 3, [9, 5, 0, 2], 0, 0],
      ["api.weather.gov", 1, [6, 2, 2, 3], 1, 0],
    ].map(([host, proofs, c, dis, ret], i) => ({
      host: String(host),
      account: pda.sourcePda(String(host)).toBase58(),
      proofs: Number(proofs),
      sightings: { holds: (c as number[])[0], does_not_hold: (c as number[])[1], malformed: (c as number[])[2], fetch_failed: (c as number[])[3] },
      disagreements: Number(dis),
      retractions: Number(ret),
      first_seen_slot: SLOT0 - 1_800_000 + i * 120_000,
      last_seen_slot: slot - 500 * (i + 1),
    }));
  }

  private paid = new Map<string, Set<string>>();

  async witnessPayments(m: MarketView): Promise<WitnessPaymentView[]> {
    const paid = this.paid.get(m.address) ?? new Set<string>();
    const market = new PublicKey(m.address);
    return ((m.rule.witnesses as string[]) ?? []).map((w) => ({ address: w, receipt: pda.witnessPayReceiptPda(market, w).toBase58(), paid: paid.has(w) }));
  }

  async evidence(m: MarketView): Promise<EvidenceView | null> {
    return structuredClone(this.markets.get(m.address)?.evidence ?? null);
  }

  async witnesses(): Promise<WitnessView[]> {
    return structuredClone(this.witnessList);
  }

  /**
   * Demo payoffs: backing and this session's payments from the fixtures, plus a
   * made-up history of earlier paid readings so the page shows a working registry.
   */
  async witnessBoard(): Promise<WitnessBoardView> {
    const now = this.now();
    const markets = [...this.markets.values()].map((m) => m.view);
    const paid = new Map([...this.paid].map(([m, set]) => [m, new Set([...set].map((a) => a.toLowerCase()))]));
    const payoffs = payoffsFromAccounts(this.witnessList, markets, paid);
    // [earlier paid readings, of which failed fetches, days since registration]
    const history: Array<[number, number, number]> = [
      [38, 2, 64],
      [26, 1, 52],
      [15, 1, 41],
      [8, 0, 23],
      [3, 1, 30],
    ];
    const fee = 250_000;
    const witnesses = this.witnessList.map((w, i) => {
      const p = payoffs.get(w.address.toLowerCase())!;
      const [past, failed, days] = history[i] ?? [0, 0, 10];
      const readings = (p.paid_readings ?? 0) + past;
      const earned = p.earned ?? [];
      const row = earned.find((r) => r.mint === MOCK_USDC);
      if (row) row.amount += past * fee;
      else earned.push({ mint: MOCK_USDC, decimals: 6, amount: past * fee });
      const holds = Math.round((readings - failed) * 0.7);
      return {
        ...structuredClone(w),
        payoff: {
          ...p,
          earned,
          paid_readings: readings,
          markets_paid: readings,
          paid_by_result: { holds, does_not_hold: readings - failed - holds, malformed: 0, fetch_failed: failed },
          first_paid_ts: readings ? now - (days - 2) * 86_400 : null,
          last_paid_ts: readings ? now - (i + 1) * 5 * 3600 : null,
          registered_ts: now - days * 86_400,
        },
      };
    });
    const feeds = await this.feeds();
    return { slot: this.currentSlot(), sol_usd: feeds[0]?.price ?? null, earnings: "demo", witnesses };
  }

  async sources(): Promise<WebSourceView[]> {
    return structuredClone(this.sourceList);
  }

  /** The demo's airport reports: a saved real answer from the Aviation Weather Center. */
  async metarReports(ids: string[]): Promise<MetarLookupView | null> {
    return awcLookup(AWC_FIXTURE, ids);
  }

  async explainer(address: string): Promise<ExplainerView | null> {
    const text = this.notes.get(address);
    return {
      market: address,
      note: text ? { description: text, sources: [], model: "demo fixture (no model was called)", created_ts: this.now() - 3600 } : null,
      stale: false,
      generating: false,
      available: true,
    };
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

  /** Bring the trade rows up to date with every batch's orders; stream the ones that changed. */
  private syncTrades(stream = true) {
    const slot = this.currentSlot();
    for (const m of this.markets.values()) {
      for (const b of m.batches) {
        for (const o of b.orders) {
          const filled = o.state === "filled" || (o.state === "claimed" && o.amount > 0);
          const status: TradeView["status"] = o.state === "pending" ? "placed" : filled ? "filled" : "refunded";
          const id = `${m.view.address}:${b.id}:${o.index}`;
          const prev = this.tradeRows.get(id);
          if (prev && prev.status === status && prev.amount === (status === "placed" ? null : filled ? o.amount : 0)) continue;
          const t: TradeView = {
            id,
            market: m.view.address,
            title: m.view.title,
            kind: m.view.rule_kind,
            batch_id: b.id,
            index: o.index,
            trader: o.owner,
            side: o.side,
            action: o.action,
            shares: o.shares,
            price: filled ? (o.side === "yes" ? b.price_yes : b.price_no) : null,
            amount: status === "placed" ? null : filled ? o.amount : 0,
            fee: status === "placed" ? null : filled ? o.fee : 0,
            status,
            slot: b.open_slot,
            ts: this.now() - Math.round(((slot - b.open_slot) * 400) / 1000),
            signature: bytesToHex(sha256(new TextEncoder().encode(id))).slice(0, 64),
            updated_slot: status === "placed" ? b.open_slot : b.cleared_slot,
            ...(m.view.test ? { test: true } : {}),
          };
          if (prev) t.ts = prev.ts;
          this.tradeRows.set(id, t);
          if (stream) this.emit({ type: "trade", market: t.market, slot: t.updated_slot, ts: t.ts, trade: t });
        }
      }
    }
  }

  async trades(q: TradesQuery): Promise<TradesPage> {
    this.syncTrades(false);
    // Like the gateway: without a market, test markets' orders are left out.
    const rows = [...this.tradeRows.values()].filter((t) => q.market || !t.test);
    return pageOf(rows, q, this.now(), this.currentSlot());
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
      // Bots trade on the open SOL and fundraising markets now and then (not the test market).
      if (m.view.status === "trading" && !m.view.test && marketTradingEnd(m.view) > this.now() && !m.view.open_batch && this.rand() < 0.035 && m.view.rule_kind !== "token_supply") {
        const side = this.rand() < m.view.price_yes ? "yes" : "no";
        const shares = Math.round(10 + this.rand() * 80) * U;
        const p = side === "yes" ? m.view.price_yes : 1 - m.view.price_yes;
        this.openBatch(m, [{ owner: BOTS[Math.floor(this.rand() * BOTS.length)], side, action: "buy", shares, limit: Math.ceil(shares * Math.min(0.99, p * 1.2)) }]);
        this.emit({ type: "order_placed", market: m.view.address, slot });
      }
    }
    this.syncTrades();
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
    m.q = { ...m.q, qYes: m.q.qYes + Number(clearing.dYes), qNo: m.q.qNo + Number(clearing.dNo) };
    b.status = "cleared";
    b.cleared_slot = slot;
    b.price_yes = clearing.dYes !== 0n || b.orders.some((o) => o.side === "yes") ? toFloat(clearing.priceYes) : null;
    b.price_no = b.orders.some((o) => o.side === "no") ? toFloat(clearing.priceNo) : null;
    const v = m.view;
    v.price_yes = priceYes(m.q);
    v.q_yes = String(Math.round(m.q.qYes));
    v.q_no = String(Math.round(m.q.qNo));
    v.volume += volume;
    if (clearing.fills.some((f) => f.state === "filled") && (v.clear_budget ?? 0) > 0) v.clear_budget = Math.max(0, (v.clear_budget ?? 0) - (v.clear_reward ?? 0));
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

  /** The Health page's demo answers (detail, history, events), pointing at the demo's own markets. */
  health(): { detail: () => unknown; history: (range: "24h" | "7d" | "30d") => unknown; events: (q: { kind?: string; level?: string }) => unknown; faucetLog: (ours: "" | "true" | "false") => unknown } {
    const views = () => [...this.markets.values()].map((m) => m.view);
    return { detail: () => mockHealthDetail(views()), history: (range) => mockHealthHistory(range), events: (q) => mockOpsEvents(views(), q), faucetLog: (ours) => mockFaucetLog(ours) };
  }

  async listMarkets(filter: MarketFilter) {
    return { slot: this.currentSlot(), markets: applyFilter([...this.markets.values()].map((m) => structuredClone(m.view)), filter) };
  }

  async getMarket(address: string): Promise<MarketDetail> {
    const m = this.markets.get(address);
    if (!m) throw new Error("No market at this address in the demo data.");
    const market = structuredClone(m.view);
    if (market.rule_kind === "web_proof") {
      // The gateway's evidence view has no signatures; the page reads them with evidence().
      const e = structuredClone(m.evidence ?? null);
      e?.sightings.forEach((x) => delete x.signature);
      e?.evidence?.forEach((g) => g.sightings.forEach((x) => delete x.signature));
      e?.challenge_sightings.forEach((x) => delete x.signature);
      market.evidence = e;
    }
    return { slot: this.currentSlot(), market, batches: structuredClone(m.batches) };
  }

  async history(address: string): Promise<HistoryPoint[]> {
    return structuredClone(this.markets.get(address)?.history ?? []);
  }

  /**
   * The demo wallet's history: its current holdings plus a handful of settled
   * markets (the demo's own settled ones and a few older, made-up ones), so the
   * record, the chart and calibration have something to show.
   */
  async walletHistory(owner: string): Promise<WalletHistoryView> {
    const now = this.now();
    const day = 86_400;
    const rows: HistoryMarket[] = [];
    const fill = (side: "yes" | "no", shares: number, price: number, ts: number, i: number): HistoryFill => ({
      kind: "buy", action: "buy", side, shares, price, amount: Math.round(shares * price), fee: Math.round(shares * price * 0.01), placement_fee: 1_000, batch_id: 100 + i, ts, slot: SLOT0 + i, signature: `demo-${i}`,
    });
    const make = (i: number, o: { market: string; title: string; status: string; outcome: "yes" | "no" | "invalid" | null; side: "yes" | "no"; shares: number; price: number; ts: number; settled_ts: number | null; close_ts: number; heldNow: boolean; priceNow?: number; /** What the held shares pay once settled (INVALID pays both sides something), when known. */ payoutNow?: number }): HistoryMarket => {
      const f = fill(o.side, o.shares, o.price, o.ts, i);
      const cost = (f.amount ?? 0) + (f.fee ?? 0) + 1_000;
      const won = o.outcome === o.side;
      const payout = o.outcome === null ? 0 : o.payoutNow ?? (won ? o.shares : 0);
      const fills: HistoryFill[] = [f];
      let received = 0;
      let value = 0;
      if (o.outcome === null) value = Math.round(o.shares * (o.side === "yes" ? o.priceNow ?? 0.5 : 1 - (o.priceNow ?? 0.5)));
      else if (o.heldNow) value = payout;
      else if (payout > 0) {
        received = payout;
        fills.push({ kind: "redeem", yes: o.side === "yes" ? o.shares : 0, no: o.side === "no" ? o.shares : 0, amount: payout, ts: (o.settled_ts ?? now) + 3600, slot: SLOT0 + i + 1, signature: `demo-r${i}` });
      }
      const pnl = value + received - cost;
      return {
        market: o.market, title: o.title, status: o.status, outcome: o.outcome, settled_ts: o.settled_ts, close_ts: o.close_ts, first_ts: o.ts, last_ts: fills[fills.length - 1].ts,
        result: o.outcome === null ? "open" : pnl > 0 ? "won" : pnl < 0 ? "lost" : "even",
        side: o.side, held: { yes: o.heldNow && o.side === "yes" ? o.shares : 0, no: o.heldNow && o.side === "no" ? o.shares : 0 },
        bought: { yes: o.side === "yes" ? o.shares : 0, no: o.side === "no" ? o.shares : 0 },
        avg_price: { yes: o.side === "yes" ? cost / o.shares : null, no: o.side === "no" ? cost / o.shares : null },
        orders: 1, fees: (f.fee ?? 0) + 1_000, cost, received, value, pnl, pnl_pct: pnl / cost, fills,
      };
    };
    if (owner === DEMO_WALLET) {
      let i = 0;
      for (const m of this.markets.values()) {
        const v = m.view;
        const h = this.balances.get(v.address);
        if (!h || !(h.yes || h.no)) continue;
        const side = h.yes ? "yes" : "no";
        const shares = h.yes || h.no;
        const settled = v.status === "settled";
        rows.push(make(i++, { market: v.address, title: v.title, status: v.status, outcome: settled ? (v.outcome as "yes" | "no" | "invalid") : null, side, shares, price: side === "yes" ? 0.42 : 0.47, ts: now - (3 + i) * day, settled_ts: settled ? v.close_ts + 300 : null, close_ts: v.close_ts, heldNow: true, priceNow: v.price_yes, payoutNow: settled ? redeemableAmount(v, h.yes, h.no) : undefined }));
      }
      for (const m of this.markets.values()) {
        const v = m.view;
        // The demo wallet never traded the markets lists leave out.
        if (v.status !== "settled" || hiddenReason(v) || rows.some((r) => r.market === v.address)) continue;
        rows.push(make(i++, { market: v.address, title: v.title, status: "settled", outcome: v.outcome as "yes" | "no", side: "yes", shares: 120 * U, price: 0.55, ts: v.close_ts - 4 * day, settled_ts: v.close_ts + 300, close_ts: v.close_ts, heldNow: false }));
      }
      const past: Array<[string, "yes" | "no", "yes" | "no", number, number, number]> = [
        ["Will SOL/USD be $140 or higher at 21:00 UTC, Fri 20 Nov?", "yes", "yes", 80, 0.36, 13],
        ["Will BTC/USD be $105,000 or higher at 21:00 UTC, Sun 22 Nov?", "no", "yes", 60, 0.58, 11],
        ["Will ETH/USD be $3,900 or higher at 21:00 UTC, Tue 24 Nov?", "yes", "yes", 150, 0.71, 9],
        ["Will SOL/USD be $150 or higher at 21:00 UTC, Thu 26 Nov?", "yes", "no", 90, 0.44, 7],
        ["Will BOS win ESPN NBA game 7?", "no", "no", 70, 0.31, 5],
      ];
      past.forEach(([title, side, outcome, n, price, ago], k) => {
        const close = now - ago * day;
        // The SOL $150 call lost, and its worthless YES shares are still in the wallet (Portfolio → Past shows them).
        rows.push(make(i++, { market: key(`demo-past-${k}`), title, status: "settled", outcome, side, shares: n * U, price, ts: close - 2 * day, settled_ts: close + 300, close_ts: close, heldNow: k === 3 }));
      });
    }
    rows.sort((a, b) => (b.settled_ts ?? b.last_ts ?? 0) - (a.settled_ts ?? a.last_ts ?? 0));
    const settled = rows.filter((r) => r.result !== "open");
    const won = settled.filter((r) => r.result === "won").length;
    const lost = settled.filter((r) => r.result === "lost").length;
    const realized = settled.reduce((a, r) => a + r.pnl, 0);
    const sum = (f: (r: HistoryMarket) => number) => rows.reduce((a, r) => a + f(r), 0);
    const best = [...settled].sort((a, b) => b.pnl - a.pnl)[0];
    const worst = [...settled].sort((a, b) => a.pnl - b.pnl)[0];
    const byDay = new Map<number, number>();
    for (const r of settled) {
      const d = Math.floor((r.settled_ts ?? now) / day) * day;
      byDay.set(d, (byDay.get(d) ?? 0) + r.pnl);
    }
    let cum = 0;
    const daily = [...byDay.entries()].sort((a, b) => a[0] - b[0]).map(([d, p]) => ({ day: d, pnl: p, cumulative: (cum += p) }));
    const buckets = [0, 1, 2, 3, 4].map((b) => {
      const inB = settled.filter((r) => r.outcome !== "invalid").flatMap((r) => r.fills.filter((f) => f.kind === "buy" && f.price !== undefined && f.price !== null && Math.min(4, Math.floor(f.price * 5)) === b).map((f) => ({ f, won: f.side === r.outcome })));
      const sh = inB.reduce((a, x) => a + (x.f.shares ?? 0), 0);
      const wsh = inB.filter((x) => x.won).reduce((a, x) => a + (x.f.shares ?? 0), 0);
      const paid = inB.reduce((a, x) => a + (x.f.price ?? 0) * (x.f.shares ?? 0), 0);
      return { from: b / 5, to: (b + 1) / 5, orders: inB.length, won_orders: inB.filter((x) => x.won).length, shares: sh, won_shares: wsh, avg_price: sh ? paid / sh : null, won_rate: sh ? wsh / sh : null };
    });
    const calShares = buckets.reduce((a, b) => a + b.shares, 0);
    const calWon = buckets.reduce((a, b) => a + b.won_shares, 0);
    const calPaid = buckets.reduce((a, b) => a + (b.avg_price ?? 0) * b.shares, 0);
    const value = sum((r) => r.value);
    const cost = sum((r) => r.cost);
    const received = sum((r) => r.received);
    const pnl = value + received - cost;
    const demo = owner === DEMO_WALLET;
    return {
      slot: this.currentSlot(),
      now,
      owner,
      summary: { value, cost, received, pnl, pnl_pct: cost ? pnl / cost : null, realized, open_pnl: pnl - realized, fees: sum((r) => r.fees) },
      record: {
        markets: rows.length, settled: settled.length, won, lost, even: settled.length - won - lost, win_rate: won + lost ? won / (won + lost) : null,
        avg_settled_pnl: settled.length ? Math.round(realized / settled.length) : null,
        best: best && best.pnl > 0 ? { market: best.market, title: best.title, pnl: best.pnl } : null,
        worst: worst && worst.pnl < 0 ? { market: worst.market, title: worst.title, pnl: worst.pnl } : null,
      },
      daily,
      calibration: { buckets, shares: calShares, won_rate: calShares ? calWon / calShares : null, avg_price: calShares ? calPaid / calShares : null },
      income: {
        settle_bounties: demo ? { amount: 150_000, count: 3 } : { amount: 0, count: 0 },
        keeper_rewards: demo ? { amount: 42_000, count: 21 } : { amount: 0, count: 0 },
        witness_pay: { amount: 0, count: 0 },
        slash_rewards_lamports: { amount: 0, count: 0 },
        creator: demo ? { markets: 1, subsidy: 69 * U, fees_earned: 3_180_000 } : { markets: 0, subsidy: 0, fees_earned: 0 },
        items: demo ? [{ kind: "settle_bounty", market: rows[0]?.market ?? null, amount: 50_000, unit: "collateral", ts: now - 5 * day, slot: SLOT0, signature: "demo-bounty" }] : [],
      },
      markets: rows,
    };
  }

  /** The demo's totals: its wallet's open positions plus a made-up crowd, and the vaults. */
  async totals(): Promise<TotalsView> {
    // Like the gateway, test markets aren't counted.
    const counted = [...this.markets.values()].filter((m) => !m.view.test);
    const open = counted.filter((m) => m.view.status !== "settled");
    const mine = open.filter((m) => {
      const h = this.balances.get(m.view.address);
      return !!h && (h.yes > 0 || h.no > 0);
    }).length;
    const held = counted.reduce((a, m) => a + (m.view.vault_balance ?? 0), 0);
    const heldOpen = open.reduce((a, m) => a + (m.view.vault_balance ?? 0), 0);
    return { slot: this.currentSlot(), open_positions: mine + open.length * 7, wallets_with_open_positions: 1 + open.length * 4, open_markets: open.length, held_in_markets: held, held_in_open_markets: heldOpen, collateral_mint: null };
  }

  async portfolio(owner: string): Promise<PortfolioView> {
    const positions: PositionView[] = [];
    const unclaimed: PortfolioView["unclaimed"] = [];
    const pending: PortfolioView["pending"] = [];
    for (const m of this.markets.values()) {
      if (owner === DEMO_WALLET) {
        const h = this.balances.get(m.view.address);
        if (h && (h.yes || h.no)) {
          const v = m.view;
          const redeemable = redeemableAmount(v, h.yes, h.no);
          positions.push({ market: v.address, title: v.title, yes: h.yes, no: h.no, status: v.status, outcome: v.outcome, redeemable });
        }
      }
      const mine = ordersInBatches(owner, m.view.address, m.view.title, structuredClone(m.batches));
      unclaimed.push(...mine.unclaimed);
      pending.push(...mine.pending);
    }
    return { slot: this.currentSlot(), positions, usdc: owner === DEMO_WALLET ? this.usdc : 0, unclaimed, pending };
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

  private nextClaim = 0;
  /** Wallets that already got the faucet's one-time SOL. */
  private solGiven = new Set<string>();

  /** Like the gateway: 100 pUSDC per claim, plus 0.03 SOL with a wallet's first claim. */
  async faucet(owner: string): Promise<FaucetClaim> {
    const now = Math.floor(Date.now() / 1000);
    if (now < this.nextClaim) throw new Error(`one claim per wallet per hour: this wallet can claim again in ${Math.ceil((this.nextClaim - now) / 60)} minutes`);
    if (owner === DEMO_WALLET) this.usdc += 100 * U;
    this.nextClaim = now + 3600;
    const first = !this.solGiven.has(owner);
    this.solGiven.add(owner);
    return {
      signature: bytesToHex(sha256(new TextEncoder().encode(String(Date.now())))).slice(0, 64),
      next_claim_at: this.nextClaim,
      sol_sent: first ? MOCK_FAUCET_SOL : 0,
      sol_note: first ? null : SOL_TAKEN,
    };
  }

  async faucetStatus(owner?: string): Promise<FaucetStatus> {
    const now = Math.floor(Date.now() / 1000);
    const received = !!owner && this.solGiven.has(owner);
    return {
      enabled: true,
      symbol: "pUSDC",
      mint: MOCK_USDC,
      amount: 100 * U,
      every_secs: 3600,
      next_claim_at: now < this.nextClaim ? this.nextClaim : null,
      now,
      sol: { amount: MOCK_FAUCET_SOL, available: !received, received, note: received ? SOL_TAKEN : null },
    };
  }

  /** Apply an action to the demo state (what the program would do once the transaction lands). */
  execute(a: Action): { extra?: Record<string, unknown> } {
    const slot = this.currentSlot();
    if (a.type === "create") {
      return { extra: { market: [...this.markets.keys()][0] } };
    }
    if (a.type === "check_volume" || a.type === "open_price" || a.type === "open") return {};
    if (a.type === "redeem_many") {
      let paid = 0;
      for (const it of a.items) paid += Number(this.execute({ type: "redeem", owner: a.owner, market: it.market, yes: it.yes, no: it.no }).extra?.paid ?? 0);
      return { extra: { paid } };
    }
    const m = this.markets.get(a.market.address);
    if (!m) throw new Error("Unknown demo market.");
    const v = m.view;
    switch (a.type) {
      case "order": {
        if (this.now() >= marketTradingEnd(v)) throw new Error("Orders have stopped for this market.");
        // Like the token program: the placement fee comes from the wallet's pUSDC.
        if (a.owner === DEMO_WALLET && this.usdc < (v.order_fee ?? 0)) throw new Error(friendlyErrorText("Program log: Error: insufficient funds"));
        this.usdc -= v.order_fee ?? 0;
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
        this.syncTrades();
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
        const paid = redeemableAmount(v, h.yes, h.no);
        this.usdc += paid;
        this.balances.set(v.address, { yes: 0, no: 0 });
        return { extra: { paid } };
      }
      case "settle": {
        const e = m.evidence;
        if (v.rule_kind === "web_proof" && e) {
          // Too few sources by close + grace settles INVALID too (resolve::settle).
          v.outcome = e.challenged || e.complete === false ? "invalid" : e.claim_outcome;
        } else if (v.rule_kind === "web_proof" || v.rule_kind === "question") v.outcome = "invalid";
        else if (!v.observation) v.outcome = "invalid";
        v.status = "settled";
        if (v.outcome === "invalid") {
          const avg = v.invalid?.price_avg;
          v.invalid = invalidTerms({
            status: v.status,
            outcome: v.outcome,
            rule_kind: v.rule_kind,
            price_avg_ppm: Math.round((avg ?? 0.5) * 1_000_000),
            price_avg_ts: avg == null ? 0 : v.invalid?.price_avg_ts ?? 0,
            invalid_yes_ppm: Math.round((avg ?? 0.5) * 1_000_000),
          });
        }
        this.emit({ type: "settled", market: v.address, slot });
        return {};
      }
      case "observe":
        return {};
    }
  }
}

// ------------------------------------------------------------------ the Health page's demo answers

/** Two demo markets the health fixtures point at: a price market and a web-proof one. */
function healthMarkets(views: MarketView[]): { price: Pick<MarketView, "address" | "title">; web: Pick<MarketView, "address" | "title"> } {
  const stand = { address: key("health-demo-market"), title: "A demo market" };
  const price = views.find((v) => v.rule_kind === "pyth_price") ?? views[0] ?? stand;
  const web = views.find((v) => v.rule_kind === "web_proof") ?? views[1] ?? price;
  return { price, web };
}

/** GET /v1/health/detail in demo form: every section has something to show, a few things need attention. */
export function mockHealthDetail(views: MarketView[], now = Math.floor(Date.now() / 1000)): unknown {
  const { price, web } = healthMarkets(views);
  const hour = now - (now % 3600);
  const r = rng(11);
  const hours = (n: number, make: (i: number) => Record<string, object>) => Array.from({ length: n }, (_, i) => ({ ts: hour - (n - 1 - i) * 3600, ...make(i) }));
  const series = Array.from({ length: 144 }, (_, i) => ({ ts: now - (now % 600) - (143 - i) * 600, credits: Math.round(70 + 40 * Math.sin(i / 9) + r() * 30) }));
  const keeperKey = KEEPER;
  const mmKey = BOTS[0];
  const findingPrice = {
    kind: "price_readings_missing",
    level: "warning",
    market: price.address,
    title: price.title,
    text: `“${price.title}” is missing 1 of its 3 price readings (the one at close + 60 s); the keeper can still post it from Pyth's history for 23.9 h.`,
    detail: { close_ts: now - 260, missing: [2], invalid_from_ts: now + 86_040 },
  };
  const findingBatch = {
    kind: "batch_overdue",
    level: "critical",
    market: web.address,
    title: web.title,
    text: `Batch #41 of “${web.title}” closed 12 min ago and hasn't been cleared.`,
    detail: { batch_id: 41, close_slot: 0 },
  };
  return {
    now,
    ok: false,
    issues: [
      { level: "warning", area: "markets", kind: "price_readings_missing", text: findingPrice.text, market: price.address, id: `price_readings_missing:${price.address}` },
      { level: "critical", area: "batches", kind: "batch_overdue", text: findingBatch.text, market: web.address, id: `batch_overdue:${web.address}` },
      { level: "warning", area: "wallets", kind: "wallet_runway", text: "The market-maker wallet spends about 0.610 SOL a day: 2.5 days left at that rate.", id: "wallet_runway:market-maker" },
    ],
    rpc: {
      plan: { name: "Helius Developer", credits_month: 10_000_000 },
      last_hour: { calls: 9_120, credits: 2_960, limited: 0 },
      last_24h: { calls: 214_800, credits: 71_400, limited: 0 },
      measured_secs: 86_400,
      projected_month_credits: 2_142_000,
      series,
      by_process: [
        { name: "gateway", last_hour: { calls: 5_200, credits: 1_640, limited: 0 }, last_24h: { calls: 124_000, credits: 39_200, limited: 0 }, by_method: [
          { method: "getMultipleAccounts", calls: 21_300, credits: 21_300 },
          { method: "getProgramAccountsV2", calls: 1_420, credits: 14_200 },
          { method: "getSignaturesForAddress", calls: 3_700, credits: 3_700 },
        ] },
        { name: "keeper", last_hour: { calls: 2_400, credits: 820, limited: 0 }, last_24h: { calls: 58_000, credits: 19_800, limited: 0 }, by_method: [
          { method: "sendTransaction", calls: 6_100, credits: 6_100 },
          { method: "getAccountInfo", calls: 13_700, credits: 13_700 },
        ] },
        { name: "market-maker", last_hour: { calls: 900, credits: 300, limited: 0 }, last_24h: { calls: 21_600, credits: 7_200, limited: 0 }, by_method: [{ method: "getMultipleAccounts", calls: 7_200, credits: 7_200 }] },
        { name: "swarm", last_hour: { calls: 620, credits: 200, limited: 0 }, last_24h: { calls: 11_200, credits: 5_200, limited: 0 }, by_method: [{ method: "sendTransaction", calls: 5_200, credits: 5_200 }] },
      ],
      pricing: "Helius: 10 credits for getProgramAccounts, 1 for every other call. Counted by these processes; the provider's dashboard is the bill.",
    },
    processes: [
      { name: "gateway", pubkey: null, started_ts: now - 3 * 86_400 - 7_200, updated_ts: now, reporting: true, last_ok_ts: now - 4, last_error_ts: null, last_error: null, ops: null },
      {
        name: "keeper",
        pubkey: keeperKey,
        started_ts: now - 3 * 86_400,
        updated_ts: now - 20,
        reporting: true,
        last_ok_ts: now - 31,
        last_error_ts: now - 840,
        last_error: "deliver failed (blockhash_not_found): RPC error -32002: Transaction simulation failed: Blockhash not found",
        ops: {
          v: 1,
          hours: hours(24, (i) => ({
            sent: { clear: 18 + (i % 5), deliver: 40 + (i % 7), close_batch: 18, reading: i % 3 === 0 ? 3 : 0, settle: i % 4 === 0 ? 1 : 0, web_evidence: i % 6 === 0 ? 1 : 0, pay_witness: i % 6 === 0 ? 3 : 0 },
            failed: i % 5 === 0 ? { deliver: 1 } : i % 7 === 0 ? { reading: 1 } : {},
            refused: { unprofitable: 2 + (i % 3), ...(i % 8 === 0 ? { pays_others_rent: 1 } : {}) },
            timeouts: i % 9 === 0 ? { web: 1 } : {},
          })),
          last_ok: { clear: now - 31, deliver: now - 29, close_batch: now - 33, reading: now - 1_400, settle: now - 4_300, web_evidence: now - 9_000, pay_witness: now - 9_100 },
          failures: {
            blockhash_not_found: { hour: 1, day: 5, last_ts: now - 840, example: "RPC error -32002: Transaction simulation failed: Blockhash not found", action: "deliver", market: price.address },
            StatementTooOld: { hour: 1, day: 3, last_ts: now - 200, example: "Error Code: StatementTooOld. The Pyth update is older than the reading allows.", action: "reading", market: price.address },
          },
          stuck: [{ key: `${price.address}:reading`, cause: "StatementTooOld", streak: 3, since: now - 380, last_ts: now - 200, example: "Error Code: StatementTooOld.", market: price.address, action: "reading" }],
          witnesses: {
            "0x12ab34cd56ef7890a1b2c3d4e5f60718293a4b5c": { asked: 40, answered: 39, failed: 1, last_ok_ts: now - 9_000, last_error_ts: now - 30_000, last_error: "HTTP 503: the witness is busy" },
            "0x9f8e7d6c5b4a39281706f5e4d3c2b1a098765432": { asked: 40, answered: 40, failed: 0, last_ok_ts: now - 9_000, last_error_ts: null, last_error: null },
          },
          backoff: { markets: 1, max_strikes: 2, slowest: [{ market: web.address, strikes: 2, next_try_ts: now + 240 }] },
          late_readings: [{ market: price.address, reading: 2, due_ts: now - 200, missed: false, why: "the Pyth feed account has no update at or after the reading time (newest 95 s before it)" }],
        },
      },
      {
        name: "market-maker",
        pubkey: mmKey,
        started_ts: now - 3 * 86_400,
        updated_ts: now - 35,
        reporting: true,
        last_ok_ts: now - 48,
        last_error_ts: null,
        last_error: null,
        ops: {
          v: 1,
          hours: hours(24, (i) => ({
            sent: { order: 22 + (i % 6) },
            failed: i % 11 === 0 ? { order: 1 } : {},
            skipped: { no_edge: 30 + (i % 9), closing: 4, price_uncertain: i % 4, own_order_pending: 6, exposure_cap: i % 6 === 0 ? 2 : 0 },
          })),
          last_ok: { order: now - 48 },
          failures: { not_confirmed: { hour: 0, day: 2, last_ts: now - 20_000, example: "sent but not confirmed within 60 s", action: "order", market: web.address } },
          stuck: [],
        },
      },
      {
        name: "witness",
        pubkey: null,
        started_ts: now - 3 * 86_400,
        updated_ts: now - 12,
        reporting: true,
        last_ok_ts: now - 12,
        last_error_ts: now - 5_000,
        last_error: "host_busy: the source's host is busy; try again shortly",
        ops: {
          v: 1,
          hours: hours(24, (i) => ({
            attested: { holds: 9 + (i % 4), does_not_hold: 5 + (i % 3), ...(i % 10 === 0 ? { fetch_failed: 1 } : {}) },
            refused: i % 6 === 0 ? { host_busy: 1 } : {},
            fetched: { direct: 15 + (i % 5), ...(i % 8 === 0 ? { fallback: 1 } : {}) },
          })),
          last_ok: {},
          failures: {},
          stuck: [],
          witnesses: {
            "0x12ab34cd56ef7890a1b2c3d4e5f60718293a4b5c": { index: 1, attested: 310, p50_ms: 1250, p95_ms: 3900, samples: 200, refused: { host_busy: 2 }, last_ok_ts: now - 12, last_error_ts: now - 5_000, last_error: "host_busy: the source's host is busy; try again shortly" },
            "0x9f8e7d6c5b4a39281706f5e4d3c2b1a098765432": { index: 2, attested: 298, p50_ms: 1180, p95_ms: 3400, samples: 200, refused: {}, last_ok_ts: now - 14, last_error_ts: null, last_error: null },
          },
          sources: {
            "api.weather.gov": { requests_hour: 30, errors_hour: 3, requests_day: 700, errors_day: 12, error_rate_hour: 0.1, error_rate_day: 0.017, fallback: 4, last_ok_ts: now - 60, last_error_ts: now - 900, last_error: "HTTP 503" },
            "site.api.espn.com": { requests_hour: 12, errors_hour: 0, requests_day: 260, errors_day: 1, error_rate_hour: 0, error_rate_day: 0.004, fallback: 0, last_ok_ts: now - 300, last_error_ts: now - 50_000, last_error: "timed out" },
            "api.coingecko.com": { requests_hour: 6, errors_hour: 0, requests_day: 140, errors_day: 0, error_rate_hour: 0, error_rate_day: 0, fallback: 0, last_ok_ts: now - 600, last_error_ts: null, last_error: null },
          },
          disagreements: { hour: 0, day: 1, last: { host: "site.api.espn.com", ts: now - 30_000, reading: { witness: 2, result: "holds", extracted: "21" }, against: [{ witness: 1, result: "does_not_hold", extracted: "20" }] } },
        },
      },
      {
        name: "swarm",
        pubkey: null,
        started_ts: now - 3 * 86_400,
        updated_ts: now - 25,
        reporting: true,
        last_ok_ts: now - 40,
        last_error_ts: now - 300,
        last_error: "degen-moon: That needs 34.52 USDC but only 34.51 USDC of the budget is left.",
        ops: {
          v: 1,
          hours: hours(24, (i) => ({ sent: { order: 14 + (i % 5) }, failed: { order: i % 3 === 0 ? 2 : 0 }, rescue: { helped: i % 4 === 0 ? 1 : 0, left_alone: i % 9 === 0 ? 1 : 0 } })),
          last_ok: { order: now - 40 },
          failures: { mandate_budget: { hour: 2, day: 14, last_ts: now - 300, example: "That needs 34.52 USDC but only 34.51 USDC of the budget is left.", action: "order", market: price.address } },
          stuck: [{ key: "degen-moon", cause: "mandate_budget", streak: 12, since: now - 7_200, last_ts: now - 300, example: "That needs 34.52 USDC but only 34.51 USDC of the budget is left.", market: price.address, action: "order" }],
          agents: {
            "degen-moon": { last_trade_ts: now - 9_000, last_failure: { ts: now - 300, cause: "mandate_budget", msg: "That needs 34.52 USDC but only 34.51 USDC of the budget is left.", market: price.address }, streak: 12, stuck: true, since: now - 7_200 },
            "steady-sam": { last_trade_ts: now - 120, last_failure: null, streak: 0, stuck: false, since: null },
            "contrarian-cleo": { last_trade_ts: now - 600, last_failure: { ts: now - 4_000, cause: "no_fill", msg: "The batch cleared above the limit price.", market: web.address }, streak: 0, stuck: false, since: null },
            "scout-ray": { last_trade_ts: now - 1_800, last_failure: null, streak: 0, stuck: false, since: null },
          },
        },
      },
    ],
    chain: { slot: SLOT0 + 1_000, indexed_slot: SLOT0 + 998, lag_slots: 2, chain_ts: now - 1 },
    markets: {
      overdue: [],
      missing_readings: [{ address: price.address, title: price.title, close_ts: now - 260, missing: [2], invalid_from: now + 86_040 }],
    },
    wallets: [
      { label: "keeper", address: keeperKey, sol: 1.826, lamports: 1_826_000_000, low_sol: 0.5, runway: { burn_sol_per_day: 0.0412, days_left: 44.3, measured_hours: 24, topped_up_sol: 0 } },
      { label: "market-maker", address: mmKey, sol: 1.543, lamports: 1_543_000_000, low_sol: 0.5, runway: { burn_sol_per_day: 0.61, days_left: 2.5, measured_hours: 24, topped_up_sol: 0 } },
      { label: "faucet", address: DEVNET_DONATE_ADDRESS, sol: 3.463, lamports: 3_463_000_000, low_sol: 0.5, runway: { burn_sol_per_day: 0.09, days_left: 38.5, measured_hours: 24, topped_up_sol: 2 } },
      { label: "swarm treasury", address: BOTS[1], sol: 6.124, lamports: 6_124_000_000, low_sol: 1, runway: { burn_sol_per_day: null, days_left: null, measured_hours: 24, topped_up_sol: 0 } },
    ],
    reports_configured: true,
    deadlines: { checked_ts: now - 5, price_readings: [findingPrice], web_evidence: [], batches_overdue: [findingBatch], undelivered: [], unsettled: [] },
    feed: {
      live: true,
      live_since_ts: now - 26_000,
      connects: 3,
      reconnects: 2,
      drops_last_hour: 0,
      drops_last_24h: 2,
      last_message_age_secs: 1,
      polling_secs: 41,
      down_for_secs: null,
      history_checks: 4_310,
      missed_last_hour: 0,
      missed_last_24h: 1,
      missed_total: 3,
    },
    money_checks: { checked_ts: now - 40, registry_pass: 4_302, markets_checked: views.length, markets_unchecked: 0, checks_total: views.length * 2, pending: 0, failures: [] },
    deploy: { commit: "5db8d0c4e2a1f7b93c6d8e0f1a2b3c4d5e6f7a8b", version: "0.9.0", started_ts: now - 3 * 86_400 - 7_200, uptime_secs: 3 * 86_400 + 7_200, history: "mongodb", replayed_transactions: 18_430, history_points_from_cache: 52_000, startup_secs: 6.4, mongo: true },
    client_errors: {
      last_hour: 1,
      last_24h: 6,
      by_action: [
        { action: "order", phase: "simulate", count: 4 },
        { action: "claim", phase: "send", count: 2 },
      ],
      by_error: [
        { error: "BatchClosed", count: 3 },
        { error: "SlippageExceeded", count: 1 },
      ],
    },
    events: { last_hour: { info: 41, warn: 2 }, last_24h: { info: 980, warn: 23, error: 2 }, by_kind_24h: { reading_posted: 62, settled: 21, send_failed: 19, reading_late: 2, agent_stuck: 1, issue_opened: 4, issue_closed: 3 }, not_stored_over_cap: 0, cap_per_hour: 2_000 },
    logs: {
      capture_dir: "/run/predicant-logs",
      route_enabled: false,
      processes: [
        { name: "gateway", lines_last_hour: 1_240, warn_last_hour: 3, error_last_hour: 0, lines_24h: 29_800, warn_24h: 41, error_24h: 1 },
        { name: "keeper", lines_last_hour: 820, warn_last_hour: 2, error_last_hour: 0, lines_24h: 19_600, warn_24h: 33, error_24h: 2 },
      ],
      stored_bytes_today: 2_400_000,
      daily_cap_bytes: 16_000_000,
      keep_days: 30,
    },
    snapshots: { kept_in_memory: 720, last_hour: hour - 3600, stored: true },
  };
}

/** GET /v1/health/history in demo form: a steady day-and-night rhythm of RPC credits, 30 days kept. */
export function mockHealthHistory(range: "24h" | "7d" | "30d", now = Math.floor(Date.now() / 1000)): unknown {
  const n = range === "24h" ? 24 : range === "7d" ? 168 : 720;
  const hour = now - (now % 3600);
  const r = rng(23);
  const snapshots = [];
  for (let i = n; i >= 1; i--) {
    const h = hour - i * 3600;
    // Two hours lost to a restart three days ago: blank on the chart, not zero.
    if (i === 70 || i === 71) continue;
    const credits = Math.round(2_600 + 700 * Math.sin((h / 3600 / 24) * 2 * Math.PI) + r() * 500);
    snapshots.push({
      hour: h,
      rpc: { calls: credits * 3, credits, by_process: { gateway: { calls: credits * 2, credits: Math.round(credits * 0.55) }, keeper: { calls: credits, credits: Math.round(credits * 0.28) } } },
      issues: { critical: i % 37 === 0 ? 1 : 0, warning: i % 11 === 0 ? 1 : 0 },
    });
  }
  return { range, now, stored: true, snapshots };
}

/** GET /v1/ops/events in demo form, filtered the way the gateway filters. */
export function mockOpsEvents(views: MarketView[], q: { kind?: string; level?: string }, now = Math.floor(Date.now() / 1000)): unknown {
  const { price, web } = healthMarkets(views);
  const all = [
    { ts: now - 200, kind: "reading_late", level: "warn", msg: "Reading 2 of the SOL market is 120 s overdue: the Pyth feed account has no update at or after the reading time.", market: price.address, source: "keeper" },
    { ts: now - 300, kind: "agent_stuck", level: "error", msg: "degen-moon failed the same way 3 times in a row (mandate_budget).", market: price.address, source: "swarm" },
    { ts: now - 720, kind: "issue_opened", level: "error", msg: "Batch #41 hasn't been cleared 10 minutes after it closed.", market: web.address, source: "gateway" },
    { ts: now - 840, kind: "send_failed", level: "warn", msg: "deliver failed (blockhash_not_found): RPC error -32002: Transaction simulation failed: Blockhash not found", market: price.address, source: "keeper" },
    { ts: now - 1_400, kind: "reading_posted", level: "info", msg: "Posted reading 1 (close + 30 s) from Pyth.", market: price.address, source: "keeper" },
    { ts: now - 4_300, kind: "settled", level: "info", msg: "Settled the market: YES.", market: web.address, source: "keeper" },
    { ts: now - 9_000, kind: "evidence_posted", level: "info", msg: "Posted web evidence signed by 3 of 4 witnesses.", market: web.address, source: "keeper" },
    { ts: now - 26_000, kind: "feed_reconnected", level: "info", msg: "The transaction feed is live again after 41 s of polling.", market: null, source: "gateway" },
    { ts: now - 30_000, kind: "witness_disagreement", level: "warn", msg: "Witnesses read site.api.espn.com both ways: 1 holds, 1 does not hold.", market: web.address, source: "keeper" },
    { ts: now - 40_000, kind: "money_check_cleared", level: "info", msg: "Every checked vault covers what it owes again.", market: null, source: "gateway" },
  ];
  const lv = q.level === "error" ? ["error"] : q.level === "warn" ? ["warn", "error"] : null;
  return { now, full: false, source: "memory", events: all.filter((e) => (!q.kind || e.kind === q.kind) && (!lv || lv.includes(e.level))) };
}

/** GET /v1/faucet/log in demo form: a week of claims from visitors and from our own bots and demo wallet. */
export function mockFaucetLog(ours: "" | "true" | "false", now = Math.floor(Date.now() / 1000)): unknown {
  const r = rng(31);
  const mine = [DEMO_WALLET, ...BOTS];
  const visitors = Array.from({ length: 14 }, (_, i) => key(`faucet-visitor-${i}`));
  const seen = new Set<string>();
  const claims: Array<{ ts: number; wallet: string; pusdc: number; sol_lamports: number; signatures: string[]; ours: boolean }> = [];
  let ts = now - 7 * 86_400 + 1_800;
  for (let i = 0; ts < now - 120; i++) {
    const isOurs = r() < 0.3;
    const wallet = isOurs ? mine[Math.floor(r() * mine.length)] : visitors[Math.floor(r() * visitors.length)];
    const first = !seen.has(wallet);
    seen.add(wallet);
    const signature = `${key(`faucet-sig-${i}`)}${key(`faucet-sig-${i}b`)}`.slice(0, 88);
    claims.push({ ts, wallet, pusdc: 100 * U, sol_lamports: first && !isOurs ? MOCK_FAUCET_SOL : 0, signatures: [signature], ours: isOurs });
    ts += Math.round(2_400 + r() * 14_000);
  }
  claims.reverse();
  type C = (typeof claims)[number];
  const sum = (l: C[], f: (x: C) => number) => l.reduce((a, x) => a + f(x), 0);
  const totals = (secs: number) => {
    const c = claims.filter((x) => x.ts >= now - secs);
    const o = c.filter((x) => x.ours);
    const day = secs <= 86_400;
    const refused = { hourly_limit: day ? 0 : 3, wallet_limit: day ? 2 : 9, cluster: 0, faucet_empty: 0 };
    return {
      claims: c.length,
      wallets: new Set(c.map((x) => x.wallet)).size,
      pusdc: sum(c, (x) => x.pusdc),
      sol_lamports: sum(c, (x) => x.sol_lamports),
      claims_with_sol: c.filter((x) => x.sol_lamports > 0).length,
      refused,
      refused_total: Object.values(refused).reduce((a, b) => a + b, 0),
      ours: { claims: o.length, wallets: new Set(o.map((x) => x.wallet)).size, pusdc: sum(o, (x) => x.pusdc), sol_lamports: sum(o, (x) => x.sol_lamports) },
      ours_share: c.length ? Math.round((sum(o, (x) => x.pusdc) / sum(c, (x) => x.pusdc)) * 1e4) / 1e4 : null,
    };
  };
  const minute = (t: number) => t - (t % 60);
  return {
    now,
    enabled: true,
    stored: true,
    covers_from: now - 30 * 86_400,
    keep_days: 30,
    wallet: { address: DEVNET_DONATE_ADDRESS, sol: 3.463, lamports: 3_463_000_000, low_sol: 0.5, runway: { burn_sol_per_day: 0.09, days_left: 38.5, measured_hours: 24, topped_up_sol: 2 } },
    issues: [],
    totals: { "24h": totals(86_400), "7d": totals(7 * 86_400) },
    claims: claims.filter((c) => ours === "" || c.ours === (ours === "true")),
    more: false,
    refusals: [
      { ts: minute(now - 5_400), reason: "wallet_limit", count: 2 },
      { ts: minute(now - 2 * 86_400), reason: "hourly_limit", count: 3 },
      { ts: minute(now - 3 * 86_400), reason: "wallet_limit", count: 7 },
    ],
  };
}

let instance: MockSource | null = null;
/** The demo's starting state, from the page address's query (`?demo=no-cash`); null for the usual one. */
export function demoScenario(): string | null {
  try {
    return typeof location === "undefined" ? null : new URLSearchParams(location.search).get("demo");
  } catch {
    return null;
  }
}

export function mockSource(): MockSource {
  if (!instance) instance = new MockSource();
  return instance;
}

/** A game's context as a gateway would send it (demo teams, records and venues). */
function demoGame(
  source: "espn" | "mlb",
  sport: string,
  league: string,
  event: string,
  start: number,
  home: [string, string | null, string | null, string],
  away: [string, string | null, string | null, string],
  venue: [string, string, string],
  yes: "home" | "away",
): SportsContext {
  const team = ([name, short_name, abbreviation, record]: [string, string | null, string | null, string]) => ({ name, short_name, abbreviation, record });
  return {
    kind: "sports",
    source,
    sport,
    league,
    league_name: null,
    event_id: event,
    season_type: "regular season",
    start_ts: start,
    neutral_site: false,
    venue: { name: venue[0], city: venue[1], state: venue[2] },
    home: team(home),
    away: team(away),
    yes,
    fetched_ts: start - 86_400,
    records_ts: start - 86_400,
  };
}
