/**
 * Gateway data source (docs/API.md v1). Reads come from the gateway's cache;
 * writes come back as unsigned transactions that the wallet signs and the app
 * sends to Solana itself. Actions the gateway has no endpoint for (sealed
 * votes) are built client-side by the chain source.
 */
import { Transaction } from "@solana/web3.js";
import type { Action } from "./actions";
import type { ChainSource } from "./chain";
import { bytesToHex } from "./eventspec";
import { fmtScaled } from "./format";
import { BuiltTx, DataSource } from "./source";
import type {
  FeedView,
  HealthView,
  HistoryPoint,
  MarketDetail,
  MarketFilter,
  MarketView,
  PortfolioView,
  PositionView,
  StreamMessage,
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
    qs.set("limit", "200");
    const res = await this.get<{ slot: number; markets: MarketView[] }>(`/v1/markets?${qs}`);
    const markets = f.status === "open" ? res.markets.filter((m) => m.status !== "settled") : res.markets;
    return { slot: res.slot, markets };
  }

  getMarket(address: string) {
    return this.get<MarketDetail>(`/v1/markets/${address}`);
  }

  async history(address: string): Promise<HistoryPoint[]> {
    const res = await this.get<{ points: HistoryPoint[] }>(`/v1/markets/${address}/history`);
    return res.points;
  }

  async portfolio(owner: string): Promise<PortfolioView> {
    const res = await this.get<{ slot: number; positions: PositionView[]; usdc: number; unclaimed?: PortfolioView["unclaimed"] }>(`/v1/positions/${owner}`);
    let unclaimed = res.unclaimed;
    if (!unclaimed) {
      // Not in API.md v1: find this owner's undelivered orders in the markets' recent batches.
      const { markets } = await this.listMarkets({});
      const recent = markets.slice(0, 25);
      const details = await Promise.allSettled(recent.map((m) => this.getMarket(m.address)));
      unclaimed = [];
      for (const d of details) {
        if (d.status !== "fulfilled") continue;
        for (const b of d.value.batches) {
          if (b.status !== "cleared") continue;
          for (const o of b.orders) {
            if (o.owner === owner && (o.state === "filled" || o.state === "excluded")) {
              unclaimed.push({ market: b.market, title: d.value.market.title, batch_id: b.id, order: o, price: o.side === "yes" ? b.price_yes : b.price_no });
            }
          }
        }
      }
    }
    return { slot: res.slot, positions: res.positions, usdc: res.usdc, unclaimed };
  }

  async feeds(): Promise<FeedView[]> {
    return (await this.get<{ feeds: FeedView[] }>("/v1/feeds")).feeds;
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

  private async tx(path: string, body: unknown): Promise<BuiltTx> {
    const res = await request<TxResponse>(this.base, `/v1/tx/${path}`, { method: "POST", body: JSON.stringify(body) });
    const list = res.transactions?.length ? res.transactions : res.transaction ? [res.transaction] : [];
    if (!list.length) throw new GatewayError("The gateway returned no transaction.", 500);
    const { transactions: _t, transaction: _one, message, ...extra } = res;
    void _t;
    void _one;
    return {
      transactions: list.map((b64) => Transaction.from(Buffer.from(b64, "base64"))),
      message: message ?? "",
      extra,
    };
  }

  async build(a: Action): Promise<BuiltTx> {
    switch (a.type) {
      case "order":
        return this.tx("order", {
          owner: a.owner,
          market: a.market.address,
          side: a.side,
          action: a.action,
          shares: str(a.shares),
          limit: str(a.limit),
        });
      case "claim":
        return this.tx("claim", { payer: a.payer, market: a.market.address, batch_id: a.batchId, index: a.index });
      case "sets":
        return this.tx("sets", { owner: a.owner, market: a.market.address, amount: str(a.amount), mint: a.mint });
      case "observe":
        return this.tx("observe", { observer: a.observer, market: a.market.address });
      case "settle":
        return this.tx("settle", { settler: a.settler, market: a.market.address });
      case "redeem":
        return this.tx("redeem", { owner: a.owner, market: a.market.address });
      case "bond":
        return this.tx("bond", { poster: a.poster, market: a.market.address, choice: a.choice });
      case "create": {
        const r = a.spec.rule;
        const rule =
          r.kind === "pyth_price"
            ? { kind: r.kind, feed_id: r.feedId, cmp: r.cmp, threshold: str(r.threshold), expo: r.expo, max_conf_bps: r.maxConfBps, max_delay_secs: r.maxDelaySecs, threshold_display: fmtScaled(r.threshold, r.expo) }
            : r.kind === "token_supply"
              ? { kind: r.kind, mint: r.mint, cmp: r.cmp, threshold: str(r.threshold) }
              : r.kind === "token_balance"
                ? { kind: r.kind, account: r.account, cmp: r.cmp, threshold: str(r.threshold) }
                : { kind: r.kind, text: r.text, source: r.source, proposal_bond: str(r.proposalBond) };
        const p = a.params;
        return this.tx("create-market", {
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
          },
          collateral_mint: a.collateralMint,
        });
      }
      case "commit":
        // The commitment is computed here; the gateway never sees the choice or the salt.
        return this.tx("vote-commit", { voter: a.voter, market: a.market.address, commitment: bytesToHex(a.commitment), stake: str(a.stake) });
      case "reveal":
        return this.tx("vote-reveal", { voter: a.voter, market: a.market.address, choice: a.choice, salt: bytesToHex(a.salt) });
      case "claimBond":
        return this.tx("claim-bond", { payer: a.payer, market: a.market.address, round: a.round, owner: a.owner });
      case "claimVote":
        return this.tx("claim-vote", { payer: a.payer, market: a.market.address, owner: a.owner });
    }
  }

  /** Bonds and votes are read straight from their accounts (the gateway has no endpoint for them). */
  stakes(m: MarketView, owner: string) {
    return this.chain.stakes(m, owner);
  }

  async faucet(owner: string): Promise<{ signature: string }> {
    return request<{ signature: string }>(this.base, "/v1/faucet", { method: "POST", body: JSON.stringify({ owner }) }, 30_000);
  }
}
