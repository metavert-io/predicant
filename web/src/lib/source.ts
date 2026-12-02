/**
 * The one interface every page reads through. Three implementations:
 *   GatewaySource  docs/API.md REST + /v1/stream, unsigned transactions from /v1/tx/*
 *   ChainSource    Solana RPC only: getProgramAccounts + Anchor decoding, client-built transactions
 *   MockSource     fixtures for demos and screenshots (VITE_MOCK=1)
 */
import type { Transaction } from "@solana/web3.js";
import type { Action } from "./actions";
import type { FeedView, HistoryPoint, MarketDetail, MarketFilter, MarketView, PortfolioView, StakesView, StreamMessage } from "./types";

export type SourceKind = "gateway" | "chain" | "mock";

export interface BuiltTx {
  /** Send in order, each confirmed before the next. */
  transactions: Transaction[];
  message: string;
  /** Extra fields from the builder, e.g. the new market's address. */
  extra?: Record<string, unknown>;
}

export interface DataSource {
  readonly kind: SourceKind;
  listMarkets(filter: MarketFilter): Promise<{ slot: number; markets: MarketView[] }>;
  getMarket(address: string): Promise<MarketDetail>;
  history(address: string): Promise<HistoryPoint[]>;
  portfolio(owner: string): Promise<PortfolioView>;
  feeds(): Promise<FeedView[]>;
  /** A wallet's bonds and vote on a question market. */
  stakes(market: MarketView, owner: string): Promise<StakesView>;
  slot(): Promise<number>;
  /** Live updates. Returns an unsubscribe function. */
  subscribe(onMessage: (m: StreamMessage) => void): () => void;
  /** Unsigned transactions for an action (fee payer set, signatures empty). */
  build(action: Action): Promise<BuiltTx>;
}

/** Filter markets the same way /v1/markets does, for sources that read everything. */
export function applyFilter(markets: MarketView[], f: MarketFilter): MarketView[] {
  const q = f.q?.trim().toLowerCase();
  return markets
    .filter((m) => (f.status === "open" ? m.status !== "settled" : f.status === "settled" ? m.status === "settled" : true))
    .filter((m) => (f.kind ? m.rule_kind === f.kind : true))
    .filter((m) => (q ? `${m.title} ${m.rule_text}`.toLowerCase().includes(q) : true))
    .sort((a, b) => b.created_ts - a.created_ts);
}
