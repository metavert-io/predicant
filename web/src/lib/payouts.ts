/**
 * What a bond or a vote on a settled question market pays, as
 * programs/predicant/src/instructions/question.rs (claim_bond, claim_vote) computes it.
 */
import type { MarketView, StakesView } from "./types";

/** The vote tied for first place (or had no votes): every stake and bond is returned. */
export function isTied(m: MarketView): boolean {
  const q = m.question;
  if (!q) return false;
  if (q.tied !== undefined) return q.tied;
  if (q.dispute_round < 2) return false; // settled from an undisputed proposal, no vote
  const { yes: y, no: n, invalid: i } = q.votes;
  const unique = (y > n && y > i) || (n > y && n > i) || (i > y && i > n);
  return !unique;
}

/**
 * Payout per bond round and for the vote; a bond payout is null when the
 * view lacks the bond totals (the gateway's MarketView does not carry them).
 */
export function stakePayouts(m: MarketView, s: StakesView): { bonds: Map<number, number | null>; vote: number } {
  const q = m.question!;
  const out = m.outcome as "yes" | "no" | "invalid";
  const tied = isTied(m);
  const bonds = new Map<number, number | null>();
  for (const b of s.bonds) {
    if (b.claimed) {
      bonds.set(b.round, 0);
      continue;
    }
    const totals = q.bond_totals;
    if (!totals) {
      bonds.set(b.round, tied ? b.amount : b.outcome === out ? null : 0);
      continue;
    }
    const winners = totals[out] ?? 0;
    const total = totals.yes + totals.no + totals.invalid;
    if (tied || winners === 0) bonds.set(b.round, b.amount);
    else if (b.outcome === out) bonds.set(b.round, b.amount + Math.floor((b.amount * (total - winners)) / winners));
    else bonds.set(b.round, 0);
  }
  let vote = 0;
  if (s.vote && !s.vote.claimed) {
    const winners = q.votes[out] ?? 0;
    if (winners === 0 || tied) vote = s.vote.stake;
    else if (s.vote.revealed && s.vote.choice === out) vote = s.vote.stake + Math.floor((s.vote.stake * (q.total_stake - winners)) / winners);
  }
  return { bonds, vote };
}
