/**
 * Witness payoff maths: what a witness has earned, what its stake is worth,
 * its return so far, and what it backs. Shared by the Witnesses page, the
 * market page's backing line and the direct-to-chain and demo sources.
 */
import { CASH_MINT } from "./cash";
import { slotsToSeconds } from "./format";
import type { MarketView, TokenAmountView, WitnessPayoffView, WitnessView } from "./types";

/** instructions::witness::UNBOND_SLOTS: the stake unlocks this many slots after the operator unbonds. */
export const UNBOND_SLOTS = 3_024_000;
/** instructions::witness::MIN_STAKE_LAMPORTS (0.1 SOL). */
export const MIN_WITNESS_STAKE = 100_000_000;
/** The witness fee a new web market funds per listed witness unless its creator changes it (0.25 of the collateral). */
export const DEFAULT_WITNESS_FEE = 250_000;
/** Below this age an annualised return says more about luck than about the job. */
export const MIN_AGE_TO_ANNUALISE_SECS = 7 * 86_400;

const YEAR_SECS = 365 * 86_400;

export type WitnessState = "active" | "unbonding" | "slashed";

export function witnessState(w: Pick<WitnessView, "slashed" | "unbond_at_slot">): WitnessState {
  return w.slashed ? "slashed" : w.unbond_at_slot > 0 ? "unbonding" : "active";
}

/**
 * Collateral amounts valued in dollars: the app's own dollar (pUSDC/USDC) at
 * $1; other tokens can't be valued here, so they are counted apart.
 * Null in, null out (unknown stays unknown, never zero).
 */
export function cashValue(rows: TokenAmountView[] | null | undefined, cashMint = CASH_MINT): { usd: number; otherTokens: number } | null {
  if (!rows) return null;
  let usd = 0;
  let otherTokens = 0;
  for (const r of rows) {
    if (r.mint === cashMint) usd += r.amount / 10 ** r.decimals;
    else if (r.amount > 0) otherTokens += 1;
  }
  return { usd, otherTokens };
}

/**
 * How long the witness has been registered, in seconds. From its registration's
 * block time when the source knows it; otherwise from slots at the app's
 * measured slot time (SLOT_MS, about 200 ms on devnet; mainnet runs nearer
 * 400 ms), so it's an estimate and is flagged as one.
 */
export function witnessAge(w: Pick<WitnessView, "registered_slot" | "payoff">, slot: number, nowSecs: number): { secs: number; estimated: boolean } | null {
  const ts = w.payoff?.registered_ts;
  if (ts && ts > 0) return { secs: Math.max(0, nowSecs - ts), estimated: false };
  if (slot > 0 && w.registered_slot > 0 && slot >= w.registered_slot) return { secs: slotsToSeconds(slot - w.registered_slot), estimated: true };
  return null;
}

/**
 * When the stake can come out, in unix seconds (estimated from slots). Unbonding:
 * at its unbond slot, and not before the markets it serves are done. Active:
 * the earliest it could, if its operator unbonded now. Slashed: null (no stake left).
 */
export function lockedUntil(w: Pick<WitnessView, "slashed" | "unbond_at_slot" | "obligations_until">, slot: number, nowSecs: number): number | null {
  if (w.slashed) return null;
  const obligations = w.obligations_until ?? 0;
  if (w.unbond_at_slot > 0) {
    const unlock = slot > 0 ? nowSecs + Math.max(0, slotsToSeconds(w.unbond_at_slot - slot)) : nowSecs;
    return Math.max(unlock, obligations);
  }
  return Math.max(nowSecs + slotsToSeconds(UNBOND_SLOTS), obligations);
}

export interface PayoffSummary {
  state: WitnessState;
  stakeSol: number;
  /** Stake in dollars (null without a SOL price). */
  stakeUsd: number | null;
  /** Earned, in dollars (null: the source can't tell). */
  earnedUsd: number | null;
  /** Earnings in tokens other than the app's dollar (counted, not valued). */
  earnedOtherTokens: number;
  paidReadings: number | null;
  /** earnedUsd / stakeUsd (null when either is unknown or the stake is 0). */
  returnOnStake: number | null;
  age: { secs: number; estimated: boolean } | null;
  /** returnOnStake scaled to a year from its age; null under MIN_AGE_TO_ANNUALISE_SECS. */
  annualised: number | null;
  backingMarkets: number;
  /** Of those, price markets (listed for their opening checks only). */
  backingPriceMarkets: number;
  /** Money in the web markets it backs now, in dollars (other tokens left out). */
  atStakeUsd: number;
  lockedUntil: number | null;
}

export function summarise(w: WitnessView, ctx: { slot: number; nowSecs: number; solUsd: number | null }): PayoffSummary {
  const p = w.payoff;
  const stakeSol = w.stake / 1e9;
  const stakeUsd = ctx.solUsd != null ? stakeSol * ctx.solUsd : null;
  const earned = cashValue(p?.earned);
  const earnedUsd = earned?.usd ?? null;
  const returnOnStake = earnedUsd != null && stakeUsd != null && stakeUsd > 0 ? earnedUsd / stakeUsd : null;
  const age = witnessAge(w, ctx.slot, ctx.nowSecs);
  const annualised = returnOnStake != null && age && age.secs >= MIN_AGE_TO_ANNUALISE_SECS ? returnOnStake * (YEAR_SECS / age.secs) : null;
  return {
    state: witnessState(w),
    stakeSol,
    stakeUsd,
    earnedUsd,
    earnedOtherTokens: earned?.otherTokens ?? 0,
    paidReadings: p?.paid_readings ?? null,
    returnOnStake,
    age,
    annualised,
    backingMarkets: p?.backing.markets ?? 0,
    backingPriceMarkets: p?.backing.price_markets ?? 0,
    atStakeUsd: cashValue(p?.backing.at_stake)?.usd ?? 0,
    lockedUntil: lockedUntil(w, ctx.slot, ctx.nowSecs),
  };
}

function listedWitnesses(m: MarketView): string[] {
  if (m.rule_kind !== "web_proof" && m.rule_kind !== "pyth_price") return [];
  return ((m.rule.witnesses as string[] | undefined) ?? []).map((a) => a.toLowerCase());
}

function addAmount(rows: TokenAmountView[], mint: string | null, decimals: number, amount: number) {
  const r = rows.find((x) => x.mint === mint);
  if (r) r.amount += amount;
  else rows.push({ mint, decimals, amount });
}

/**
 * Payoffs from accounts alone (no event index): backing from every unsettled
 * market that lists each witness, and, when `paid` is given (market → the
 * 0x addresses whose witness-pay receipt exists), earnings as one fee per
 * receipt. A payment is min(fee, what's left of the budget), and the budget
 * is funded at n × fee, so a receipt is one fee. Times and results need events: null.
 */
export function payoffsFromAccounts(witnesses: WitnessView[], markets: MarketView[], paid: Map<string, Set<string>> | null): Map<string, WitnessPayoffView> {
  const out = new Map<string, WitnessPayoffView>();
  for (const w of witnesses)
    out.set(w.address.toLowerCase(), {
      earned: paid ? [] : null,
      paid_readings: paid ? 0 : null,
      paid_by_result: null,
      markets_paid: paid ? 0 : null,
      first_paid_ts: null,
      last_paid_ts: null,
      backing: { markets: 0, web_markets: 0, price_markets: 0, addresses: [], at_stake: [] },
      registered_ts: null,
    });
  for (const m of markets) {
    const listed = listedWitnesses(m);
    const paidHere = paid?.get(m.address);
    for (const a of listed) {
      const p = out.get(a);
      if (!p) continue;
      if (m.status !== "settled") {
        p.backing.markets += 1;
        p.backing.addresses.push(m.address);
        // A price market's witnesses only check volume and the opening price (Pyth decides it): its money isn't theirs to back.
        if (m.rule_kind === "web_proof") {
          p.backing.web_markets += 1;
          addAmount(p.backing.at_stake, m.collateral_mint, m.collateral_decimals, m.vault_balance ?? 0);
        } else p.backing.price_markets += 1;
      }
      if (paidHere?.has(a) && p.earned) {
        addAmount(p.earned, m.collateral_mint, m.collateral_decimals, m.witness_fee ?? 0);
        p.paid_readings = (p.paid_readings ?? 0) + 1;
        p.markets_paid = (p.markets_paid ?? 0) + 1;
      }
    }
  }
  return out;
}

export interface MarketBacking {
  /** Listed witnesses. */
  listed: number;
  /** Of those, still registered (the others' stakes can't be counted). */
  registered: number;
  /** n − f: how many must sign for the market to settle. */
  threshold: number;
  stakeSol: number;
  stakeUsd: number | null;
  /**
   * The cheapest quorum: the `threshold` lowest stakes among the listed witnesses
   * (slashed or unregistered count as 0). What the fewest witnesses who could
   * settle it on their own have at stake.
   */
  quorumSol: number;
  quorumUsd: number | null;
  /** Money in the market now, in dollars (null when its collateral isn't the app's dollar). */
  moneyUsd: number | null;
  /**
   * The most the market may hold, in dollars: its stake cap (stake_cap, 20× the
   * cheapest quorum's stake when it opened; collateral counted at $1 a unit).
   * Null for markets opened before the cap.
   */
  capUsd: number | null;
  /** quorumUsd / capUsd when the market has a cap, else quorumUsd / moneyUsd (null when unknown or empty). */
  ratio: number | null;
}

/**
 * The stake behind a web market's listed witnesses: their total, and the
 * cheapest quorum's (as the stake-value warning counts it). Price markets'
 * witnesses only check volume and the opening price, so they get no figure.
 */
export function marketBacking(m: MarketView, registry: WitnessView[], solUsd: number | null, cashMint = CASH_MINT): MarketBacking | null {
  if (m.rule_kind !== "web_proof") return null;
  const listed = listedWitnesses(m);
  if (!listed.length) return null;
  const byAddr = new Map(registry.map((w) => [w.address.toLowerCase(), w]));
  const found = listed.map((a) => byAddr.get(a)).filter((w): w is WitnessView => !!w);
  const stakes = listed.map((a) => {
    const w = byAddr.get(a);
    return w && !w.slashed ? w.stake : 0;
  });
  const threshold = Math.min(listed.length, Math.max(1, Number(m.rule.threshold ?? listed.length)));
  const stakeSol = stakes.reduce((s, x) => s + x, 0) / 1e9;
  const quorumSol = [...stakes].sort((a, b) => a - b).slice(0, threshold).reduce((s, x) => s + x, 0) / 1e9;
  const usd = (sol: number) => (solUsd != null ? sol * solUsd : null);
  const quorumUsd = usd(quorumSol);
  const moneyUsd = m.collateral_mint === cashMint ? (m.vault_balance ?? 0) / 10 ** m.collateral_decimals : null;
  // With a stake cap the ratio is against what the market can hold, not what it holds now.
  const capUsd = m.stake_cap?.cap ? m.stake_cap.cap / 10 ** m.collateral_decimals : null;
  const against = capUsd ?? moneyUsd;
  const ratio = quorumUsd != null && against != null && against > 0 ? quorumUsd / against : null;
  return { listed: listed.length, registered: found.length, threshold, stakeSol, stakeUsd: usd(stakeSol), quorumSol, quorumUsd, moneyUsd, capUsd, ratio };
}

/**
 * A stake against an amount of money, in words: "≈ 4% of", "≈ 2.5× ". `of`
 * names the money ("the money in it now"; once markets store a cap tied to
 * their witnesses' stake, "what this market can hold").
 */
export function ratioWords(ratio: number, of = "the money in it now"): string {
  if (ratio >= 1.05) return `≈ ${ratio < 10 ? ratio.toFixed(1) : Math.round(ratio).toLocaleString("en-US")}× ${of}`;
  if (ratio >= 0.95) return `≈ ${of}`;
  const pct = ratio * 100;
  return `≈ ${pct < 1 ? "under 1" : Math.round(pct)}% of ${of}`;
}

export interface ListingPace {
  /** Web markets created in the window (they pay witnesses). */
  webMarkets: number;
  /** Price markets created in the window (they list witnesses, no fee). */
  priceMarkets: number;
  /** Mean witnesses listed per web market. */
  meanListed: number;
  /** Mean fee per listed witness, in dollars (web markets in the app's dollar). */
  meanFeeUsd: number;
  /** What a witness listed in every one of those web markets would have been paid, in dollars. */
  perWitnessUsd: number;
  days: number;
}

/** How often markets list witnesses lately, and what that paid a witness listed in all of them. */
export function listingPace(markets: MarketView[], nowSecs: number, days = 30, cashMint = CASH_MINT): ListingPace {
  const since = nowSecs - days * 86_400;
  const recent = markets.filter((m) => m.created_ts >= since);
  const web = recent.filter((m) => m.rule_kind === "web_proof");
  const price = recent.filter((m) => m.rule_kind === "pyth_price");
  const listed = web.reduce((s, m) => s + listedWitnesses(m).length, 0);
  const paying = web.filter((m) => m.collateral_mint === cashMint && m.witness_fee != null);
  const fees = paying.map((m) => (m.witness_fee ?? 0) / 10 ** m.collateral_decimals);
  const meanFeeUsd = fees.length ? fees.reduce((a, b) => a + b, 0) / fees.length : DEFAULT_WITNESS_FEE / 1e6;
  return {
    webMarkets: web.length,
    priceMarkets: price.length,
    meanListed: web.length ? listed / web.length : 0,
    meanFeeUsd,
    perWitnessUsd: fees.reduce((a, b) => a + b, 0),
    days,
  };
}
