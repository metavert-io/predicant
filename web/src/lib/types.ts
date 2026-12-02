/**
 * The app's data model: the gateway's JSON shapes from docs/API.md. The
 * direct-to-chain reader and the mock fixtures produce exactly these shapes,
 * so every page works the same whichever source is behind it.
 */

/** "question" markets are retired: none can be created and any that exist settle INVALID. */
export type RuleKind = "pyth_price" | "token_supply" | "token_balance" | "web_proof" | "question";
/** "proposed" and "voting" only ever appear on retired question markets. */
export type MarketStatus = "trading" | "observed" | "proposed" | "voting" | "settled";
export type Outcome = "none" | "yes" | "no" | "invalid";
export type CmpName = "gte" | "gt" | "lte" | "lt" | "eq" | "ne";
export type WebMode = "final_result" | "before_deadline";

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
/** Retired question markets keep their text for display only. */
export interface QuestionRuleView {
  text: string;
  source: string;
  proposal_bond: number;
  retired: boolean;
}

/** Where a JSON check looks (view::select_json). */
export type SelectJson = { type: "pointer"; pointer: string } | { type: "find"; array: string; key: string; key_value: string; field: string };
/** How a JSON check tests the value. Literals (`value`, `equals`, `key_value`) are JSON text: "true", "\"Final\"", "3". */
export type TestJson =
  | { type: "equals"; value: string }
  | { type: "number"; cmp: CmpName; value: number | string; decimals: number; allow_string: boolean };
/** A web check in the shape view::check_json produces (and /v1/tx/create-market accepts). */
export type CheckJson =
  | { type: "text_contains"; text: string; marker: string; visible: boolean; case_insensitive: boolean }
  | { type: "json"; guard: { select: SelectJson; equals: string } | null; select: SelectJson; test: TestJson };

export interface WebRuleView {
  url: string;
  host: string;
  check: CheckJson;
  check_text: string;
  /** 0x-prefixed witness addresses. */
  witnesses: string[];
  threshold: number;
  max_age_secs: number;
  grace_secs: number;
  mode: WebMode;
  challenge_threshold: number;
}

export type RuleView = Partial<PythRuleView & TokenRuleView & QuestionRuleView & WebRuleView> & Record<string, unknown>;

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

export type WebResultName = "holds" | "does_not_hold" | "malformed" | "fetch_failed" | "unknown";

/** One witness's own fetch, as recorded with the evidence. */
export interface SightingView {
  witness: string;
  fetched_at: number;
  http_status: number;
  content_sha256: string;
  extracted: string;
  /** r ‖ s ‖ v, hex. Not in the gateway's view; read from the record on chain (or the demo fixtures). */
  signature?: string;
}

/** The evidence posted on a web-proof market (WebProofRecord), as GET /v1/markets/{a} shows it. */
export interface EvidenceView {
  claim: WebResultName;
  claim_outcome: "yes" | "no";
  claim_bond: number;
  sightings: SightingView[];
  posted_by: string;
  posted_slot: number;
  posted_ts: number;
  challenged: boolean;
  challenger: string | null;
  challenge_bond: number;
  challenged_ts: number;
  challenge_sightings: SightingView[];
  recheck_end_ts: number;
  recheck_claim: boolean;
  recheck_challenge: boolean;
  owed_claimant: number;
  owed_challenger: number;
}

/** A registered witness (GET /v1/witnesses). */
export interface WitnessView {
  address: string;
  account: string;
  operator: string;
  name: string;
  endpoint: string;
  stake: number;
  registered_slot: number;
  unbond_at_slot: number;
  slashed: boolean;
  attestations: number;
  last_attested_slot: number;
  active: boolean;
  /** Direct reads only: until when markets may still need this witness. */
  obligations_until?: number;
}

/** A web source's public observation history (GET /v1/sources), one per host. */
export interface WebSourceView {
  host: string;
  account: string;
  proofs: number;
  sightings: { holds: number; does_not_hold: number; malformed: number; fetch_failed: number };
  disagreements: number;
  retractions: number;
  first_seen_slot: number;
  last_seen_slot: number;
}

/** GET /v1/markets/{a}/explainer: a neutral AI-written description. It decides nothing. */
export interface ExplainerView {
  market: string;
  note: { description: string; sources: Array<{ url: string; title?: string }>; model: string; created_ts: number } | null;
  stale: boolean;
  generating: boolean;
  available: boolean;
}

export interface MarketView {
  address: string;
  event_id: string;
  creator: string;
  title: string;
  rule_kind: RuleKind;
  rule: RuleView;
  rule_text: string;
  /** The rule as a deterministic listing of exactly what code checks (view::rule_symbolic). */
  rule_symbolic?: string;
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
  /** Web-proof markets, in a market detail: the posted evidence (null until someone posts it). */
  evidence?: EvidenceView | null;
  /** A retired question market (settles INVALID after close). */
  retired?: boolean;
  slot: number;
  /**
   * Not in docs/API.md v1 (optional): the LMSR quantities as decimal strings.
   * With them a client quotes exactly; without them it rebuilds an
   * equivalent state from price_yes (prices depend only on q_yes − q_no).
   */
  q_yes?: string;
  q_no?: string;
  /** The vault cap (null when uncapped). */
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
  type: "market" | "batch_cleared" | "order_placed" | "observed" | "web_proven" | "settled" | "explainer_ready";
  market: string;
  slot: number;
  [k: string]: unknown;
}

export interface MarketFilter {
  status?: "open" | "settled" | "";
  kind?: RuleKind | "";
  q?: string;
}
