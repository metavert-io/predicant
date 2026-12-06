/**
 * Gateway data source (docs/API.md v1). Reads come from the gateway's cache;
 * writes come back as unsigned transactions that the wallet signs and the app
 * sends to Solana itself. Evidence signatures (which the gateway's view leaves
 * out) are read straight from the chain, so anyone can re-check them.
 */
import { Transaction } from "@solana/web3.js";
import type { Action } from "./actions";
import type { ChainSource } from "./chain";
import { fmtScaled } from "./format";
import { normalizePortfolio, ordersInBatches } from "./portfolio";
import { headline } from "./render";
import { solPriceFrom } from "./warnings";
import { BuiltTx, DataSource } from "./source";
import { checkBuilt } from "./txcheck";
import type {
  FaucetClaim,
  FaucetStatus,
  PnlView,
  TotalsView,
  WalletHistoryView,
  WalletBalances,
  EvidenceView,
  ExplainerView,
  MetarLookupView,
  FeedView,
  HealthView,
  HistoryPoint,
  MarketDetail,
  MarketFilter,
  MarketView,
  PortfolioView,
  PositionView,
  StreamMessage,
  TradesPage,
  TradesQuery,
  WebSourceView,
  WitnessBoardView,
  WitnessPaymentView,
  WitnessView,
} from "./types";

export class GatewayError extends Error {
  constructor(
    message: string,
    readonly status: number,
    /** True when the gateway could not be reached at all (network error or timeout). */
    readonly unreachable = false,
  ) {
    super(message);
    this.name = "GatewayError";
  }
}

async function request<T>(base: string, path: string, init: RequestInit = {}, timeoutMs = 6000): Promise<T> {
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), timeoutMs);
  let res: Response;
  try {
    res = await fetch(`${base}${path}`, {
      ...init,
      signal: ctrl.signal,
      headers: { "content-type": "application/json", ...(init.headers ?? {}) },
    });
  } catch {
    throw new GatewayError("The gateway did not answer.", 0, true);
  } finally {
    clearTimeout(timer);
  }
  const text = await res.text();
  let body: unknown = undefined;
  try {
    body = text ? JSON.parse(text) : undefined;
  } catch {
    /* not JSON */
  }
  if (!res.ok) {
    const msg = (body as { error?: string; message?: string } | undefined)?.error ?? (body as { message?: string } | undefined)?.message ?? `HTTP ${res.status}`;
    throw new GatewayError(msg, res.status, res.status >= 502);
  }
  return body as T;
}

export async function gatewayHealth(base: string, timeoutMs = 2500): Promise<HealthView> {
  return request<HealthView>(base, "/v1/health", {}, timeoutMs);
}

const str = (x: bigint | number) => Number(x);

/**
 * JSON with integers that may not fit a double (an i64 check value) written as
 * exact JSON numbers: values wrapped by `exact()` are emitted without quotes.
 */
const EXACT = "\u0000exact:";
const exact = (v: number | string | bigint) => `${EXACT}${BigInt(v)}`;
function stringifyExact(body: unknown): string {
  return JSON.stringify(body).replace(/"\\u0000exact:(-?\d+)"/g, "$1");
}

interface TxResponse {
  transactions?: string[];
  transaction?: string;
  message?: string;
  [k: string]: unknown;
}

export class GatewaySource implements DataSource {
  readonly kind = "gateway" as const;

  constructor(
    readonly base: string,
    /** Builds what the gateway does not, and reads the chain slot. */
    private readonly chain: ChainSource,
  ) {}

  private get<T>(path: string) {
    return request<T>(this.base, path);
  }

  async listMarkets(f: MarketFilter) {
    const qs = new URLSearchParams();
    if (f.status === "settled") qs.set("status", "settled");
    if (f.kind) qs.set("kind", f.kind);
    if (f.q) qs.set("q", f.q);
    if (f.tag) qs.set("tag", f.tag);
    qs.set("limit", "200");
    const res = await this.get<{ slot: number; markets: MarketView[] }>(`/v1/markets?${qs}`);
    const markets = f.status === "open" ? res.markets.filter((m) => m.status !== "settled") : res.markets;
    return { slot: res.slot, markets };
  }

  async getMarket(address: string): Promise<MarketDetail> {
    const d = await this.get<MarketDetail>(`/v1/markets/${address}`);
    // The gateway's v1 market view predates the witness-pay and placement-fee
    // fields: read them from the account itself when they're missing.
    if (d.market.order_fee === undefined) {
      const extra = await this.chain.marketExtras(address).catch(() => null);
      if (extra) Object.assign(d.market, extra);
    }
    const e = d.market.evidence;
    if (e && !e.settles) {
      e.settles = e.challenged ? "invalid" : e.complete === false ? "waiting for more sources" : e.claim_outcome;
    }
    return d;
  }

  async history(address: string): Promise<HistoryPoint[]> {
    const res = await this.get<{ points: HistoryPoint[] }>(`/v1/markets/${address}/history`);
    return res.points;
  }

  async portfolio(owner: string): Promise<PortfolioView> {
    const res = await this.get<{ slot: number; positions: PositionView[]; usdc: number; unclaimed?: unknown; pending?: unknown }>(`/v1/positions/${owner}`);
    // Older gateways send `unclaimed` as flat rows and no `pending`; normalizing never throws on them.
    const view = normalizePortfolio(res);
    if (res.unclaimed === undefined) {
      // Not in API.md v1: find this owner's undelivered and pending orders in the markets' recent batches.
      const { markets } = await this.listMarkets({});
      const recent = markets.slice(0, 25);
      const details = await Promise.allSettled(recent.map((m) => this.getMarket(m.address)));
      view.unclaimed = [];
      const pending: PortfolioView["pending"] = [];
      for (const d of details) {
        if (d.status !== "fulfilled") continue;
        const mine = ordersInBatches(owner, d.value.market.address, headline(d.value.market), d.value.batches);
        view.unclaimed.push(...mine.unclaimed);
        pending.push(...mine.pending);
      }
      if (res.pending === undefined) view.pending = pending;
    }
    return view;
  }

  async feeds(): Promise<FeedView[]> {
    // The gateway sends the price as decimal text ("62.09932342"); the app works with numbers.
    const raw = (await this.get<{ feeds: Array<Omit<FeedView, "price"> & { price: number | string }> }>("/v1/feeds")).feeds;
    return raw.map((f) => ({ ...f, price: Number(f.price) }));
  }

  async slot(): Promise<number> {
    return (await gatewayHealth(this.base)).rpc_slot;
  }

  subscribe(onMessage: (m: StreamMessage) => void, onState?: (open: boolean) => void): () => void {
    let ws: WebSocket | null = null;
    let closed = false;
    let retry = 500;
    const url = `${this.base.replace(/^http/, "ws")}/v1/stream`;
    const connect = () => {
      if (closed) return;
      try {
        ws = new WebSocket(url);
      } catch {
        setTimeout(connect, retry);
        return;
      }
      ws.onopen = () => {
        retry = 500;
        onState?.(true);
      };
      ws.onmessage = (ev) => {
        try {
          onMessage(JSON.parse(String(ev.data)) as StreamMessage);
        } catch {
          /* ignore */
        }
      };
      ws.onclose = () => {
        onState?.(false);
        if (closed) return;
        retry = Math.min(retry * 2, 8000);
        setTimeout(connect, retry);
      };
    };
    connect();
    return () => {
      closed = true;
      ws?.close();
    };
  }

  /** Builds through the gateway and checks the result against `a` before anything is signed (txcheck.ts). */
  private async tx(a: Action, path: string, body: unknown, timeoutMs = 6000): Promise<BuiltTx> {
    const res = await request<TxResponse>(this.base, `/v1/tx/${path}`, { method: "POST", body: stringifyExact(body) }, timeoutMs);
    const list = res.transactions?.length ? res.transactions : res.transaction ? [res.transaction] : [];
    if (!list.length) throw new GatewayError("The gateway returned no transaction.", 500);
    const { transactions: _t, transaction: _one, message, ...extra } = res;
    void _t;
    void _one;
    const transactions = list.map((b64) => Transaction.from(Buffer.from(b64, "base64")));
    checkBuilt(a, transactions);
    return {
      transactions,
      message: message ?? "",
      extra,
    };
  }

  async build(a: Action): Promise<BuiltTx> {
    switch (a.type) {
      case "order":
        // The gateway's v1 builder leaves the owner's collateral account out of
        // sells, but every order now pays the placement fee from it: build
        // sells on markets that charge one here instead.
        if (a.action === "sell" && (a.market.order_fee ?? 0) > 0) return this.chain.build(a);
        return this.tx(a, "order", {
          owner: a.owner,
          market: a.market.address,
          side: a.side,
          action: a.action,
          shares: str(a.shares),
          limit: str(a.limit),
        });
      case "check_volume":
      case "open_price":
      case "open": {
        // The gateway asks the witnesses server-side; a gateway without these
        // endpoints (older than price-market opening) leaves it to the browser.
        const path = a.type === "check_volume" ? "check-volume" : a.type === "open_price" ? "open-price" : "open";
        const submitter = a.type === "open" ? a.creator : a.submitter;
        try {
          // Witnesses get up to 45 seconds to answer.
          return await this.tx(a, path, { submitter, market: a.market.address }, a.type === "open" ? 6000 : 60_000);
        } catch (e) {
          if (e instanceof GatewayError && (e.status === 404 || e.status === 405)) return this.chain.build(a);
          throw e;
        }
      }
      case "claim":
        return this.tx(a, "claim", { payer: a.payer, market: a.market.address, batch_id: a.batchId, index: a.index });
      case "sets":
        return this.tx(a, "sets", { owner: a.owner, market: a.market.address, amount: str(a.amount), mint: a.mint });
      case "observe":
        return this.tx(a, "observe", { observer: a.observer, market: a.market.address });
      case "settle":
        return this.tx(a, "settle", { settler: a.settler, market: a.market.address });
      case "redeem":
        return this.tx(a, "redeem", { owner: a.owner, market: a.market.address });
      case "redeem_many":
        // The gateway builds one market at a time; this one is built here (no reads needed).
        return this.chain.build(a);
      case "create": {
        const r = a.spec.rule;
        const rule =
          r.kind === "pyth_price"
            ? {
                kind: r.kind,
                feed_id: r.feedId,
                expo: r.expo,
                mint: r.mint,
                // Prices as decimal text in the feed's units (view::price_test_from_json).
                test:
                  r.test.type === "level"
                    ? { type: "level", cmp: r.test.cmp, level: fmtScaled(r.test.level, r.expo) }
                    : r.test.type === "move"
                      ? { type: "move", bps: r.test.bps }
                      : { type: "range", low: fmtScaled(r.test.low, r.expo), high: fmtScaled(r.test.high, r.expo) },
                witnesses: r.witnesses,
                threshold: r.threshold,
                max_conf_bps: r.maxConfBps,
                max_delay_secs: r.maxDelaySecs,
              }
            : r.kind === "token_supply"
              ? { kind: r.kind, mint: r.mint, cmp: r.cmp, threshold: str(r.threshold) }
              : r.kind === "token_balance"
                ? (() => {
                    throw new Error("Token balance markets are retired; existing ones still trade and settle.");
                  })()
                : {
                    kind: r.kind,
                    // Every source with its own check (api::rule_from_json: sources[] + sources_needed).
                    sources: r.sources.map((x) => ({
                      url: x.url,
                      check: x.check.type === "json" && x.check.test.type === "number" ? { ...x.check, test: { ...x.check.test, value: exact(x.check.test.value) } } : x.check,
                    })),
                    sources_needed: r.sourcesNeeded,
                    witnesses: r.witnesses,
                    threshold: r.threshold,
                    max_age_secs: r.maxAgeSecs,
                    grace_secs: r.graceSecs,
                    mode: r.mode,
                    observe_after: r.observeAfter,
                  };
        const p = a.params;
        return this.tx(a, "create-market", {
          creator: a.creator,
          rule,
          close_ts: a.spec.closeTs,
          params: {
            b: str(p.b),
            initial_price_bps: p.initialPriceBps,
            fee_bps: p.feeBps,
            batch_slots: p.batchSlots,
            challenge_slots: p.challengeSlots,
            keeper_bounty: str(p.keeperBounty),
            max_vault: str(p.maxVault),
            witness_fee: str(r.kind === "web_proof" ? p.witnessFee : 0n),
            clear_reward: str(p.clearReward),
            clear_reserve: str(p.clearReserve),
            order_fee: str(p.orderFee),
          },
          collateral_mint: a.collateralMint,
          ...(a.tags?.length ? { tags: a.tags } : {}),
          ...(a.tradingEndTs ? { trading_end_ts: a.tradingEndTs } : {}),
        });
      }
    }
  }

  /** The record on chain: the gateway's evidence view leaves out the signatures. */
  evidence(m: MarketView): Promise<EvidenceView | null> {
    return this.chain.evidence(m);
  }

  witnessPayments(m: MarketView): Promise<WitnessPaymentView[]> {
    return this.chain.witnessPayments(m);
  }

  async witnesses(): Promise<WitnessView[]> {
    return (await this.get<{ witnesses: WitnessView[] }>("/v1/witnesses")).witnesses;
  }

  /**
   * /v1/witnesses carries each witness's payoff from the gateway's event index and
   * the SOL price it read. A gateway from before payoffs: read the chain instead.
   */
  async witnessBoard(): Promise<WitnessBoardView> {
    const r = await this.get<{ slot: number; sol_usd?: number | null; witnesses: WitnessView[] }>("/v1/witnesses");
    if (r.witnesses.some((w) => !w.payoff)) return this.chain.witnessBoard();
    const sol = r.sol_usd ?? solPriceFrom(await this.feeds().catch(() => null));
    return { slot: r.slot, sol_usd: sol, earnings: "events", witnesses: r.witnesses };
  }

  async sources(): Promise<WebSourceView[]> {
    return (await this.get<{ sources: WebSourceView[] }>("/v1/sources")).sources;
  }

  async explainer(address: string): Promise<ExplainerView | null> {
    try {
      return await this.get<ExplainerView>(`/v1/markets/${address}/explainer`);
    } catch (e) {
      if (e instanceof GatewayError && !e.unreachable && (e.status === 404 || e.status === 501)) return null;
      throw e;
    }
  }

  async metarReports(ids: string[]): Promise<MetarLookupView | null> {
    try {
      return await this.get<MetarLookupView>(`/v1/lookup/metar?ids=${ids.map(encodeURIComponent).join(",")}`);
    } catch (e) {
      // A gateway from before the lookup.
      if (e instanceof GatewayError && !e.unreachable && e.status === 404) return null;
      throw e;
    }
  }

  /** Ask the gateway to write a description (202 while it writes; 501 without an AI key). */
  async requestExplainer(address: string): Promise<void> {
    await request<unknown>(this.base, `/v1/markets/${address}/explainer`, { method: "POST", body: "{}" });
  }

  async faucet(owner: string): Promise<FaucetClaim> {
    return request<FaucetClaim>(this.base, "/v1/faucet", { method: "POST", body: JSON.stringify({ owner }) }, 30_000);
  }

  /** How a wallet has done: every market it traded, its record, gain by day, calibration and other income. */
  async walletHistory(owner: string): Promise<WalletHistoryView> {
    return this.get<WalletHistoryView>(`/v1/history/${owner}`);
  }

  async totals(): Promise<TotalsView> {
    return this.get<TotalsView>("/v1/totals");
  }

  async pnl(owner: string): Promise<PnlView> {
    return this.get<PnlView>(`/v1/pnl/${owner}`);
  }

  /** A wallet's SOL (lamports) and pUSDC (base units), read with the gateway's own RPC. */
  async balances(owner: string): Promise<WalletBalances> {
    return this.get<WalletBalances>(`/v1/balances/${owner}`);
  }

  async trades(q: TradesQuery = {}): Promise<TradesPage> {
    const qs = new URLSearchParams();
    if (q.market) qs.set("market", q.market);
    if (q.limit) qs.set("limit", String(q.limit));
    if (q.before) qs.set("before", q.before);
    return this.get<TradesPage>(`/v1/trades?${qs}`);
  }

  async faucetStatus(owner: string): Promise<FaucetStatus> {
    return this.get<FaucetStatus>(`/v1/faucet/${owner}`);
  }
}
