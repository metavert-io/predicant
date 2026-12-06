/**
 * The one interface every page reads through. Three implementations:
 *   GatewaySource  docs/API.md REST + /v1/stream, unsigned transactions from /v1/tx/*
 *   ChainSource    Solana RPC only: getProgramAccounts + Anchor decoding, client-built transactions
 *   MockSource     fixtures for demos and screenshots (VITE_MOCK=1)
 */
import type { Transaction } from "@solana/web3.js";
import type { Action } from "./actions";
import type {
  EvidenceView,
  ExplainerView,
  MetarLookupView,
  FeedView,
  HistoryPoint,
  MarketDetail,
  MarketFilter,
  MarketView,
  PortfolioView,
  StreamMessage,
  WebSourceView,
  WitnessBoardView,
  WitnessPaymentView,
  WitnessView,
} from "./types";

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
  /**
   * A web-proof market's evidence record with every sighting's signature (null
   * when nothing was posted). Read from chain whatever the source, so anyone
   * can re-check the signatures themselves.
   */
  evidence(market: MarketView): Promise<EvidenceView | null>;
  /**
   * Which of a web-proof market's listed witnesses have been paid their fee
   * (a witness-pay receipt exists). Read from chain whatever the source.
   */
  witnessPayments(market: MarketView): Promise<WitnessPaymentView[]>;
  /** Every registered witness. */
  witnesses(): Promise<WitnessView[]>;
  /** Every registered witness with its payoff (earned, backing now) and SOL/USD, for the Witnesses page. */
  witnessBoard(): Promise<WitnessBoardView>;
  /** Every web source seen in evidence, most proofs first. */
  sources(): Promise<WebSourceView[]>;
  /** The gateway's neutral AI description of a market (null where there is no gateway). */
  explainer(address: string): Promise<ExplainerView | null>;
  /**
   * Airports' latest METAR reports for the world-weather picker (the gateway's
   * /v1/lookup/metar: aviationweather.gov can't be read from a browser). null
   * where there is no gateway, or one without the lookup.
   */
  metarReports(ids: string[]): Promise<MetarLookupView | null>;
  slot(): Promise<number>;
  /** Live updates. Returns an unsubscribe function. */
  subscribe(onMessage: (m: StreamMessage) => void): () => void;
  /** Unsigned transactions for an action (fee payer set, signatures empty; signAndSend sets the blockhash). */
  build(action: Action): Promise<BuiltTx>;
}

/** Filter markets the same way /v1/markets does, for sources that read everything. */
export function applyFilter(markets: MarketView[], f: MarketFilter): MarketView[] {
  const q = f.q?.trim().toLowerCase();
  return markets
    .filter((m) => (f.status === "open" ? m.status !== "settled" : f.status === "settled" ? m.status === "settled" : true))
    .filter((m) => (f.kind ? m.rule_kind === f.kind : true))
    .filter((m) => (q ? `${m.title} ${m.rule_text}`.toLowerCase().includes(q) : true))
    .filter((m) => (f.tag ? (m.tags ?? []).includes(f.tag) : true))
    .sort((a, b) => b.created_ts - a.created_ts);
}
