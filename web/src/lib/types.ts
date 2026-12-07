/**
 * The app's data model: the gateway's JSON shapes from docs/API.md. The
 * direct-to-chain reader and the mock fixtures produce exactly these shapes,
 * so every page works the same whichever source is behind it.
 */

/**
 * "question" markets are retired: none can be created and any that exist settle INVALID.
 * Token supply and balance markets are retired too (a bundle could stage the value around
 * the reading): none can be created; existing ones still display and settle.
 */
export type RuleKind = "pyth_price" | "token_supply" | "token_balance" | "web_proof" | "question";
/**
 * "proposed" and "voting" only ever appear on retired question markets.
 * "never_opened": created, never opened, and past its end of trading, so it can
 * no longer open, trade or settle (on chain it still says trading; see `shownStatus`).
 */
export type MarketStatus = "trading" | "observed" | "proposed" | "voting" | "settled" | "never_opened";
export type Outcome = "none" | "yes" | "no" | "invalid";
export type CmpName = "gte" | "gt" | "lte" | "lt" | "eq" | "ne";
export type WebMode = "final_result" | "before_deadline";

/**
 * A price market's test (view::price_test_json). Prices are integers in the
 * feed's exponent, as decimal text; the *_display fields are the same prices
 * in the feed's units ("80.00").
 */
export type PriceTestJson =
  | { type: "level"; cmp: CmpName; level: string; level_display?: string }
  | { type: "move"; bps: number }
  | { type: "range"; low: string; high: string; low_display?: string; high_display?: string };

/** A price market's rule (view::rule_json for pyth_price). */
export interface PythRuleView {
  feed_id: string;
  feed_symbol?: string;
  feed_account?: string;
  /** The token on Solana the market names (its volume and price are checked before opening). */
  mint: string;
  expo: number;
  test: PriceTestJson;
  /** The test in words: "at or above 80.00", "at least 5.00% above its opening price". */
  test_text?: string;
  max_conf_bps: number;
  max_delay_secs: number;
  /** 0x witness addresses that checked volume and price before opening. */
  witnesses: string[];
  /** How many of them each check needs (n − f). */
  threshold: number;
  fault_tolerance?: number;
  /**
   * The fixed public sources the opening checks may read (any one is enough):
   * 0 = CoinGecko's token price and 24-hour volume, 1 = GeckoTerminal's token endpoint.
   */
  volume_sources?: string[];
  min_daily_volume_usd?: number;
  max_price_gap_bps?: number;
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
  /** The number's whole part (rounded down) compared with an integer; any decimals. */
  | { type: "floor"; cmp: CmpName; value: number | string }
  | { type: "number"; cmp: CmpName; value: number | string; decimals: number; allow_string: boolean };
/** A web check in the shape view::check_json produces (and /v1/tx/create-market accepts). */
export type CheckJson =
  | { type: "text_contains"; text: string; marker: string; visible: boolean; case_insensitive: boolean }
  | { type: "json"; guard: { select: SelectJson; equals: string } | null; select: SelectJson; test: TestJson };

/** One public source a web market reads (view::rule_json's `sources` items): where, and exactly what is checked there. */
export interface SourceView {
  url: string;
  host: string;
  check: CheckJson;
  check_text: string;
}

export interface WebRuleView {
  /** The first listed source (for clients that show one); `sources` lists all of them. */
  url: string;
  host: string;
  check: CheckJson;
  check_text: string;
  /** Every listed source (1 to 3), each with its own check. Absent from views written before sources were lists. */
  sources: SourceView[];
  /**
   * How many listed sources must each show the claimed result (n − f readings each):
   * 1 = any one source, sources.length = every source agrees.
   */
  sources_needed: number;
  /** 0x-prefixed witness addresses. */
  witnesses: string[];
  threshold: number;
  max_age_secs: number;
  grace_secs: number;
  mode: WebMode;
  /** Unix seconds: readings fetched before this never count (0 = from creation). */
  observe_after: number;
  /** f = n − k: how many listed witnesses may be faulty (n ≥ 3f + 1). */
  fault_tolerance: number;
  /** f + 1: opposite readings in the challenge window that make the market settle INVALID. */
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

/** One of a price market's three readings (close, +30 s, +60 s). */
export interface PriceReadingView {
  at: number;
  posted: boolean;
  canonical: boolean;
  price: string;
  price_display: string | null;
  publish_time: number;
  end_slot: number;
  by: string | null;
}

export interface PriceReadingsView {
  readings: PriceReadingView[];
  /** Index of the median reading once all three are posted. */
  median_index: number | null;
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

/** One listed source's readings in a claim (state::SourceEvidence). */
export interface SourceEvidenceView {
  /** Index into the rule's `sources`. */
  source: number;
  /** n − f readings of the claimed result from this source. */
  sightings: SightingView[];
}

/** The evidence posted on a web-proof market (WebProofRecord), as GET /v1/markets/{a} shows it. */
export interface EvidenceView {
  claim: WebResultName;
  claim_outcome: "yes" | "no";
  /** The first posted source's readings (the gateway's view keeps this field; `evidence` has every source). */
  sightings: SightingView[];
  /** Readings per source, in the order posted. Absent from views written before sources were lists. */
  evidence?: SourceEvidenceView[];
  /** Enough sources (sources_needed) have shown the claim; the challenge window runs from then. */
  complete?: boolean;
  /** Which listed source the challenge's readings came from (null when not challenged). */
  challenge_source?: number | null;
  posted_by: string;
  posted_slot: number;
  posted_ts: number;
  /** f + 1 listed witnesses' readings contradicted the claim in its challenge window: the market settles INVALID. */
  challenged: boolean;
  challenger: string | null;
  challenged_ts: number;
  challenge_sightings: SightingView[];
  /** What settlement will be (the gateway adds it; derived otherwise). "waiting for more sources" until enough sources showed the claim. */
  settles?: "yes" | "no" | "invalid" | "waiting for more sources";
}

/** Whether a listed witness has been paid its fee for a market (receipt ["receipt", "witness-pay", market, address]). */
export interface WitnessPaymentView {
  address: string;
  receipt: string;
  paid: boolean;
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
  /** Direct reads only: the furthest ahead (seconds) its operator lets a new market tie up its stake. */
  max_obligation_secs?: number;
  /** What it has earned and what it backs now (GET /v1/witnesses; `witnessBoard()` fills it on every source). */
  payoff?: WitnessPayoffView;
}

/** An amount of one collateral token, in base units (mint null: the paying market is gone). */
export interface TokenAmountView {
  mint: string | null;
  decimals: number;
  amount: number;
}

/**
 * A witness's payoff (the gateway computes it from indexed WitnessPaid and
 * WitnessRegistered events). Fields a source can't know are null: straight
 * from Solana there is no event index, so payment times and results are
 * unknown, and earnings come from witness-pay receipts if they could be read.
 */
export interface WitnessPayoffView {
  /** Fees received, per collateral mint (null: unknown on this source). */
  earned: TokenAmountView[] | null;
  /** Paid readings (one per market at most). */
  paid_readings: number | null;
  paid_by_result: { holds: number; does_not_hold: number; malformed: number; fetch_failed: number } | null;
  markets_paid: number | null;
  first_paid_ts: number | null;
  last_paid_ts: number | null;
  /** Markets not yet settled whose rule lists this witness, and the collateral in the web ones (price markets' witnesses only check before opening). */
  backing: { markets: number; web_markets: number; price_markets: number; addresses: string[]; at_stake: TokenAmountView[] };
  /** Block time of its registration (null: unknown, estimate from registered_slot). */
  registered_ts: number | null;
}

/** The Witnesses page's data: every witness with its payoff, and SOL/USD to value stakes. */
export interface WitnessBoardView {
  slot: number;
  /** SOL/USD (the gateway's Pyth reading, else the live feed); null when unavailable. */
  sol_usd: number | null;
  /**
   * Where the earnings came from: "events" (the gateway's index: exact, with times),
   * "receipts" (straight from Solana: witness-pay receipts × each market's fee, no times),
   * "none" (straight from Solana and the receipts couldn't be read), "demo".
   */
  earnings: "events" | "receipts" | "none" | "demo";
  witnesses: WitnessView[];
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
  /** `ai_written` is always true: the app labels the note as an AI-written summary. */
  note: { description: string; sources: Array<{ url: string; title?: string }>; model: string; created_ts: number; ai_written?: boolean } | null;
  /** The label to show above the note. */
  label?: string;
  stale: boolean;
  generating: boolean;
  available: boolean;
}

/** What INVALID pays (SDK view::invalid_json). */
export interface InvalidTerms {
  /** "closing_average": each YES token pays the market's YES price averaged up to the end of trading, each NO token the rest; "half": every token pays 0.5 (markets opened before that rule, retired questions). */
  terms: "closing_average" | "half";
  /** The average so far (as of price_avg_ts); null under "half". */
  price_avg: number | null;
  price_avg_ts: number | null;
  /** Fixed once the market settles INVALID (always 0.5 under "half"). */
  yes_pays: number | null;
  no_pays: number | null;
  /** One plain sentence. */
  text: string;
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
  /** The last moment an order is accepted (program: Market::trading_end); absent from older gateways. */
  trading_end?: number;
  /** The creator's own end of trading before close (null or absent: trading runs to close). Readings and settlement stay at close. */
  trading_end_ts?: number | null;
  /** "Trading stops at …, before the result is read at …" when trading_end_ts is set (render::schedule_text). */
  schedule_text?: string | null;
  /** What INVALID pays; absent from older gateways (then half). */
  invalid?: InvalidTerms;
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
  /** Price markets: the readings posted so far (null before the first). */
  price_readings?: PriceReadingsView | null;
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
  /** Web-proof markets: the most they may hold, 20× their cheapest quorum's stake (null for others and older markets). */
  stake_cap?: StakeCapView | null;
  /** The collateral's token program (classic SPL Token). */
  collateral_program?: string;
  /** Whether the collateral's issuer can freeze accounts holding it (null/absent: not read). */
  collateral_freezable?: boolean | null;
  /** False while create_market has run but open_market has not. */
  opened?: boolean;
  /**
   * Fields appended to the Market account by the witness-pay and placement-fee
   * change. Not in the gateway's market view (v1); read from chain when absent.
   */
  /** Paid once to each listed witness for a timely signed reading (web-proof markets). */
  witness_fee?: number;
  /** Witness payments not yet made. */
  witness_budget?: number;
  /** Paid to whoever clears a batch with a fill, while the reserve lasts. */
  clear_reward?: number;
  /** Clearing rewards not yet paid. */
  clear_budget?: number;
  /** Non-refundable fee every order pays when placed; burned when its batch clears. */
  order_fee?: number;
  /** Web markets: earliest fetch time among the evidence's readings; batches that took orders at or after it are refunded. */
  obs_first_fetched?: number;
  /** Price markets: when witnesses showed the token's 24-hour volume meets the minimum (0 = not yet). */
  volume_checked_ts?: number;
  /** Price markets: the verified Pyth price recorded before opening, in the feed's exponent (as text; "0" = not yet). */
  open_price?: string;
  /** The opening price in the feed's units ("79.90"); null until recorded. */
  open_price_display?: string | null;
  /** Publish time of that Pyth reading (0 = not yet). */
  open_publish_time?: number;
  /**
   * Gateway only: plain-language warnings about the market's design (view::market_view).
   * The app computes the same list itself (lib/warnings.ts) whatever the source.
   */
  warnings?: Array<{ code: string; severity: "info" | "caution" | "serious"; text: string }>;
  /** Which optional inputs the gateway's warnings used. */
  warnings_basis?: { witness_records: boolean; stake_value: boolean };
  /** The creator's tags (MarketTags account): 1–3 lowercase words, fixed once set; [] or absent when untagged. */
  tags?: string[];
  /**
   * The operator marked it as a test market (the gateway's POST /v1/ops/test-markets):
   * left out of every list, still opened by its address. Only the gateway knows it;
   * absent when reading Solana directly.
   */
  test?: boolean;
  /**
   * Gateway only: what the market is about, from its rule and the sources it reads (teams and
   * records, the weather station's name, the token): never AI-written, never part of the rule.
   * null when there's nothing reliable to say yet. lib/context.ts builds price and weather
   * contexts from the rule alone when it's absent.
   */
  context?: MarketContext | null;
  /**
   * Gateway only: display names for a market built exactly from a template (ESPN, MLB, NWS),
   * which `headline` uses in place of the ids. null or absent until fetched, for other markets,
   * and without a gateway. Never part of the rule: rule text keeps the ids.
   */
  labels?: MarketLabels | null;
}

/** Display names for a template market's title (render::Labels); fields it lacks are absent. */
export interface MarketLabels {
  /** The team YES backs: the one the rule's check names ("Boston Celtics"). */
  yes_team?: string;
  /** Its opponent ("New York Knicks"). */
  other_team?: string;
  /** Scheduled date, YYYY-MM-DD. */
  event_date?: string;
  /** A cricket match's class as ESPN prints it ("ODI", "Test", "T20I"). */
  match_class?: string;
  /** NWS's name for the station ("New York City, Central Park"), or the airport a METAR market reads ("London Heathrow"). */
  station_name?: string;
}

/** One team in a game, as its source names it (context.rs Team). */
export interface ContextTeam {
  /** "Boston Bruins". */
  name: string;
  /** "Bruins" (ESPN only). */
  short_name: string | null;
  abbreviation: string | null;
  /** Season record as the source prints it: "16-10-1". */
  record: string | null;
}

/** A source a context names: its host and, for well-known hosts, who publishes it. */
export interface ContextSource {
  host: string;
  name: string | null;
}

/** A game market, from ESPN's summary or MLB's schedule (fetched by the gateway). */
export interface SportsContext {
  kind: "sports";
  source: string;
  sport: string | null;
  /** "NHL". */
  league: string | null;
  league_name: string | null;
  event_id: string;
  /** "regular season", "preseason" or "postseason". */
  season_type: string | null;
  /** A cricket match's class ("ODI", "Test", "T20I"); absent or null for other sports. */
  match_class?: string | null;
  /** Scheduled start, unix seconds. */
  start_ts: number | null;
  neutral_site: boolean;
  venue: { name: string; city: string | null; state: string | null } | null;
  home: ContextTeam;
  away: ContextTeam;
  /** The team YES backs, from the rule's check (null when the check isn't a plain winner check). */
  yes: "home" | "away" | null;
  fetched_ts: number;
  /** When the records were taken (at most daily). */
  records_ts: number;
}

/** A temperature reading at a National Weather Service station, or an airport's METAR report, before a deadline. */
export interface WeatherContext {
  kind: "weather";
  /** "metar": an airport's report from the Aviation Weather Center (whole °C); absent for an NWS station. */
  network?: "metar";
  /** METAR airports in the list: the country ("United Kingdom"). */
  country?: string | null;
  /** "KMIA". */
  station: string;
  /** NWS's name for it ("Miami, Miami International Airport"); null until fetched, or without a gateway. */
  station_name: string | null;
  /** That name split: "Miami International Airport", "Miami". */
  place: string | null;
  city: string | null;
  measure: "temperature";
  unit: "celsius";
  cmp: CmpName;
  /** °C, then °F to a tenth, without trailing zeros: "30", "86". */
  threshold: string;
  threshold_f: string;
  mode: WebMode;
  deadline_ts: number;
  sources: ContextSource[];
  sources_needed: number;
}

/** A price market: the token, its test and opening price. */
export interface PriceContext {
  kind: "price";
  /** "SOL/USD"; the rest null for a feed the table doesn't know. */
  feed: string | null;
  symbol: string | null;
  /** "Solana". */
  name: string | null;
  quote: string | null;
  test: PriceTestJson;
  /** In the feed's units ("70.82"); null until recorded. */
  open_price: string | null;
  close_ts: number;
}

/** Any other web market: where it reads. */
export interface WebContext {
  kind: "web";
  mode: WebMode;
  deadline_ts: number;
  sources: ContextSource[];
  sources_needed: number;
}

/** The ECB's euro reference rate for one currency on one day. */
export interface FxContext {
  kind: "fx";
  source: "ecb";
  base: "EUR";
  /** "USD". */
  currency: string;
  /** "US dollar"; null for a currency the list doesn't name. */
  currency_name: string | null;
  /** The rate's day, YYYY-MM-DD. */
  date: string;
  cmp: CmpName;
  /** Units of the currency per euro, without trailing zeros: "1.09". */
  rate: string;
  /** As the title writes it: "$1.0900", "101.00 Indian rupees". */
  rate_display: string;
  mode: WebMode;
  deadline_ts: number;
  sources: ContextSource[];
  sources_needed: number;
}

export type MarketContext = SportsContext | WeatherContext | PriceContext | WebContext | FxContext;

/** One airport's latest METAR report, as the gateway's /v1/lookup/metar gives it. */
export interface MetarReportView {
  icao: string;
  /** The Aviation Weather Center's name ("London/Heathrow Intl, EN, GB"). */
  name: string | null;
  /** °C as reported: the field the METAR template reads. */
  temp_c: number | null;
  observed_ts: number | null;
  raw: string | null;
}

export interface MetarLookupView {
  reports: MetarReportView[];
  /** Codes with no report. */
  missing: string[];
  source: string;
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
  /** Whether the deployed program takes tag_market (null until the gateway has checked; absent on older gateways). */
  tags_supported?: boolean | null;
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
  unclaimed: UnclaimedOrder[];
  /** Orders of this owner still in an open (uncleared) batch. Older gateways leave it out; normalizePortfolio makes it []. */
  pending: PendingOrderEntry[];
}

/**
 * A cleared order not delivered yet. `order` is missing when an older gateway
 * sent only `{market, batch_id, index, state}`; then `index` and `state` say
 * which order it is, and the market page fills `order` in from the batch.
 */
export interface UnclaimedOrder {
  market: string;
  title: string;
  batch_id: number;
  order?: OrderView;
  /** The batch's price for the order's side, if known. */
  price: number | null;
  index?: number;
  state?: OrderStateName;
}

/**
 * An order still in an open batch. A buy holds `order.limit` in escrow (the
 * most it may spend, fee included); a sell holds `order.shares`. `order.amount`
 * is only set once the batch clears.
 */
export interface PendingOrderEntry {
  market: string;
  title: string;
  batch_id: number;
  close_slot: number;
  order: OrderView;
}

/** One order as a trade row (GET /v1/trades, `trade` on /v1/stream). */
export type TradeStatus = "placed" | "filled" | "refunded";

export interface TradeView {
  /** `market:batch_id:index`: stable, and the paging cursor. */
  id: string;
  market: string;
  title: string | null;
  kind: RuleKind | null;
  batch_id: number;
  index: number;
  trader: string;
  side: "yes" | "no";
  action: "buy" | "sell";
  shares: number;
  /** Per share, the batch's price for this side (filled only). */
  price: number | null;
  /** Collateral paid (buy) or received before fee (sell); 0 when refunded, null until known. */
  amount: number | null;
  fee: number | null;
  status: TradeStatus;
  /** Where the order was placed. */
  slot: number;
  ts: number | null;
  signature: string;
  /** Slot of the latest change. */
  updated_slot: number;
  /** An order in a test market (only from a gateway): left out of the Live feed. */
  test?: boolean;
}

export interface TradeSummary {
  trades_1h: number;
  volume_24h: number;
  traders_24h: number;
}

export interface TradesPage {
  slot: number;
  /** The chain's clock when answered (unix seconds). */
  now: number;
  trades: TradeView[];
  /** Cursor for the next, older page; null at the end. */
  next: string | null;
  summary: TradeSummary;
}

export interface TradesQuery {
  market?: string;
  limit?: number;
  before?: string;
}

/** Messages on /v1/stream. */
export interface StreamMessage {
  type: "market" | "batch_cleared" | "order_placed" | "observed" | "web_proven" | "settled" | "explainer_ready" | "trade";
  market: string;
  slot: number;
  [k: string]: unknown;
}

export interface MarketFilter {
  status?: "open" | "settled" | "";
  kind?: RuleKind | "";
  q?: string;
  /** Only markets carrying this tag (already normalized). */
  tag?: string;
  /**
   * The app's own: also the markets lists leave out (test markets, retired kinds, old
   * INVALID ones; lib/listing.ts), for pages that look markets up rather than list them
   * (the Portfolio's own positions, the Live feed's market names). Never sent to a gateway.
   */
  includeHidden?: boolean;
}

/** GET /v1/faucet/{owner}: the faucet's terms and when this wallet may claim next. */
export interface FaucetStatus {
  enabled: boolean;
  symbol: string;
  mint: string | null;
  /** Base units per claim. */
  amount: number;
  every_secs: number;
  /** Unix seconds; null when the wallet may claim now. */
  next_claim_at: number | null;
  now: number;
  /** The one-time devnet SOL a wallet's first claim adds. Absent from older gateways (they send no SOL). */
  sol?: FaucetSol;
}

export interface FaucetSol {
  /** Lamports the one-time drop sends. */
  amount: number;
  /** This wallet gets it with its next claim. */
  available: boolean;
  /** This wallet already got it. */
  received: boolean;
  /** Why not, in plain words, when unavailable. */
  note: string | null;
}

/** POST /v1/faucet: what one claim sent. */
export interface FaucetClaim {
  signature: string;
  next_claim_at?: number;
  /** Lamports of SOL sent with this claim (0 or absent: none). */
  sol_sent?: number;
  /** Why no SOL was sent, when it wasn't. */
  sol_note?: string | null;
}

/** GET /v1/pnl/{owner}: a wallet's gain or loss, in collateral base units. */
/** `GET /v1/balances/{owner}`: lamports and pUSDC base units; 0 for an account that doesn't exist yet. */
export interface WalletBalances {
  owner: string;
  sol: number;
  usdc: number;
}

/** One thing that happened to a wallet in one market (GET /v1/history, `markets[].fills`). */
export interface HistoryFill {
  kind: "buy" | "sell" | "refund" | "placed" | "sets_in" | "sets_out" | "redeem";
  action?: "buy" | "sell";
  side?: "yes" | "no";
  shares?: number;
  /** Price per share paid or received (fills only). */
  price?: number | null;
  /** Collateral moved, base units. */
  amount?: number | null;
  fee?: number | null;
  placement_fee?: number;
  batch_id?: number;
  /** Redemptions: the shares turned in. */
  yes?: number;
  no?: number;
  ts: number | null;
  slot: number;
  signature: string;
}

export type HistoryResult = "won" | "lost" | "even" | "open";

/** One market a wallet traded, with its result (GET /v1/history). Money in base units. */
export interface HistoryMarket {
  market: string;
  title: string;
  status: string;
  outcome: "yes" | "no" | "invalid" | null;
  settled_ts: number | null;
  close_ts: number;
  first_ts: number | null;
  last_ts: number | null;
  result: HistoryResult;
  /** Which side this wallet bought: "none" when it only used complete sets. */
  side: "yes" | "no" | "both" | "none";
  held: { yes: number; no: number };
  bought: { yes: number; no: number };
  /** Average price paid per share, fees included. */
  avg_price: { yes: number | null; no: number | null };
  orders: number;
  fees: number;
  cost: number;
  received: number;
  value: number;
  pnl: number;
  pnl_pct: number | null;
  fills: HistoryFill[];
}

export interface CalibrationBucket {
  from: number;
  to: number;
  orders: number;
  won_orders: number;
  shares: number;
  won_shares: number;
  avg_price: number | null;
  won_rate: number | null;
}

export interface IncomeTotal {
  amount: number;
  count: number;
}

export interface IncomeItem {
  kind: "settle_bounty" | "keeper_reward" | "witness_pay" | "slash_reward";
  market: string | null;
  amount: number;
  unit: "collateral" | "lamports";
  ts: number | null;
  slot: number;
  signature: string;
}

/** GET /v1/history/{owner}: how a wallet has done, from the gateway's records. */
export interface WalletHistoryView {
  slot: number;
  now: number;
  owner: string;
  summary: { value: number; cost: number; received: number; pnl: number; pnl_pct: number | null; realized: number; open_pnl: number; fees: number };
  record: {
    markets: number;
    settled: number;
    won: number;
    lost: number;
    even: number;
    win_rate: number | null;
    avg_settled_pnl: number | null;
    best: { market: string; title: string | null; pnl: number } | null;
    worst: { market: string; title: string | null; pnl: number } | null;
  };
  /** Realized gain by the UTC day markets settled (`day` = that midnight, unix seconds). */
  daily: Array<{ day: number; pnl: number; cumulative: number }>;
  calibration: { buckets: CalibrationBucket[]; shares: number; won_rate: number | null; avg_price: number | null };
  income: {
    settle_bounties: IncomeTotal;
    keeper_rewards: IncomeTotal;
    witness_pay: IncomeTotal;
    slash_rewards_lamports: IncomeTotal;
    creator: { markets: number; subsidy: number; fees_earned: number };
    items: IncomeItem[];
  };
  markets: HistoryMarket[];
}

/** GET /v1/totals: open positions across every wallet and the money in the markets. */
export interface TotalsView {
  slot: number;
  /** Wallet-and-market pairs holding shares in a market that hasn't settled. */
  open_positions: number;
  wallets_with_open_positions: number;
  open_markets: number;
  /** Collateral in every market's vault, base units. */
  held_in_markets: number;
  held_in_open_markets: number;
  collateral_mint: string | null;
}

export interface PnlView {
  value: number;
  cost: number;
  received: number;
  pnl: number;
  /** pnl ÷ cost; null before anything was spent. */
  pnl_pct: number | null;
  markets: Array<{ market: string; title: string; status: string; yes: number; no: number; value: number; cost: number; received: number; pnl: number }>;
}

/** view::stake_cap_json: a web-proof market's cap from its witnesses' stake, fixed when it opened. */
export interface StakeCapView {
  multiple: number;
  /** The combined stake of the `threshold` least-staked witnesses that could attest, in lamports. */
  quorum_stake_lamports: number;
  /** The most collateral (base units, taken at $1 a unit) the market may hold. */
  cap: number;
  text: string | null;
}
