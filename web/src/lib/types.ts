/**
 * The app's data model: the gateway's JSON shapes from docs/API.md. The
 * direct-to-chain reader and the mock fixtures produce exactly these shapes,
 * so every page works the same whichever source is behind it.
 */

export type RuleKind = "pyth_price" | "token_supply" | "token_balance" | "question";
export type MarketStatus = "trading" | "observed" | "proposed" | "voting" | "settled";
export type Outcome = "none" | "yes" | "no" | "invalid";
export type CmpName = "gte" | "gt" | "lte" | "lt";

export interface PythRuleView {
  feed_id: string;
  feed_symbol?: string;
  feed_account?: string;
  cmp: CmpName;
  threshold: number;
  expo: number;
  threshold_display?: string;
  max_conf_bps: number;
  max_delay_secs: number;
}
export interface TokenRuleView {
  mint?: string;
  account?: string;
  cmp: CmpName;
  threshold: number;
}
export interface QuestionRuleView {
  text: string;
  source: string;
  proposal_bond: number;
}
export type RuleView = Partial<PythRuleView & TokenRuleView & QuestionRuleView> & Record<string, unknown>;

export interface OpenBatchView {
  id: number;
  close_slot: number;
  orders: number;
}

export interface ObservationView {
  value: number;
  value_display?: string;
  publish_time: number;
  by: string;
  challenge_end_slot: number;
}

export interface QuestionStateView {
  proposed_outcome: Outcome;
  current_bond: number;
  dispute_round: number;
  challenge_end_slot: number;
  vote_commit_end_slot: number;
  vote_reveal_end_slot: number;
  votes: { yes: number; no: number; invalid: number };
  total_stake: number;
  /** Direct mode (not in the gateway view): the vote tied, so every stake and bond is returned. */
  tied?: boolean;
  /** Direct mode: bonds posted on each outcome, for exact payouts. */
  bond_totals?: { yes: number; no: number; invalid: number };
}

/** A wallet's bonds and vote on a question market. */
export interface StakesView {
  bonds: Array<{ round: number; outcome: Outcome; amount: number; claimed: boolean }>;
  vote: { stake: number; revealed: boolean; choice: Outcome; claimed: boolean } | null;
}

export interface MarketView {
  address: string;
  event_id: string;
  creator: string;
  title: string;
  rule_kind: RuleKind;
  rule: RuleView;
  rule_text: string;
  close_ts: number;
  created_ts: number;
  status: MarketStatus;
  outcome: Outcome;
  price_yes: number;
  b: number;
  subsidy: number;
  initial_price_bps: number;
  fee_bps: number;
  batch_slots: number;
  challenge_slots: number;
  keeper_bounty: number;
  volume: number;
  trades: number;
  collateral_mint: string;
  collateral_decimals: number;
  yes_mint: string;
  no_mint: string;
  vault_balance: number;
  open_batch: OpenBatchView | null;
  next_batch_id: number;
  next_to_clear: number;
  observation: ObservationView | null;
  question: QuestionStateView | null;
  slot: number;
  /**
   * Not in docs/API.md v1 (optional): the LMSR quantities as decimal strings.
   * With them a client quotes exactly; without them it rebuilds an
   * equivalent state from price_yes (prices depend only on q_yes − q_no).
   */
  q_yes?: string;
  q_no?: string;
  /** The vault cap for question markets (null when uncapped). */
  max_vault?: number | null;
  /** The collateral's token program (classic SPL Token). */
  collateral_program?: string;
  /** False while create_market has run but open_market has not. */
  opened?: boolean;
}

export type OrderStateName = "pending" | "filled" | "excluded" | "claimed";

export interface OrderView {
  index: number;
  owner: string;
  side: "yes" | "no";
  action: "buy" | "sell";
  shares: number;
  limit: number;
  state: OrderStateName;
  amount: number;
  fee: number;
}

export interface BatchView {
  address: string;
  market: string;
  id: number;
  status: "open" | "cleared";
  open_slot: number;
  close_slot: number;
  cleared_slot: number;
  price_yes: number | null;
  price_no: number | null;
  orders: OrderView[];
}

export interface QuoteView {
  side: "yes" | "no";
  action: "buy" | "sell";
  shares: number;
  amount: number;
  fee: number;
  avg_price: number;
  price_yes_after: number;
  batch_orders: number;
  suggested_limit: number;
}

export interface HistoryPoint {
  slot: number;
  ts: number;
  price_yes: number;
  volume: number;
}

export interface PositionView {
  market: string;
  title: string;
  yes: number;
  no: number;
  status: MarketStatus;
  outcome: Outcome;
  redeemable: number;
}

export interface FeedView {
  symbol: string;
  feed_id: string;
  account: string;
  price: number;
  publish_time: number;
}

export interface HealthView {
  ok: boolean;
  cluster: string;
  program_id: string;
  rpc_slot: number;
  indexed_slot: number;
  version: string;
  mongo: boolean;
}

export interface MarketDetail {
  slot: number;
  market: MarketView;
  batches: BatchView[];
}

export interface PortfolioView {
  slot: number;
  positions: PositionView[];
  usdc: number;
  /** Orders of this owner in cleared batches that have not been delivered yet. */
  unclaimed: Array<{ market: string; title: string; batch_id: number; order: OrderView; price: number | null }>;
}

/** Messages on /v1/stream. */
export interface StreamMessage {
  type: "market" | "batch_cleared" | "order_placed" | "observed" | "settled";
  market: string;
  slot: number;
  [k: string]: unknown;
}

export interface MarketFilter {
  status?: "open" | "settled" | "";
  kind?: RuleKind | "";
  q?: string;
}
