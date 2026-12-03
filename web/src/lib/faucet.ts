/**
 * The faucet's words: one claim sends pUSDC and, the first time only, a little
 * devnet SOL (when the gateway offers it). Pure, so the Faucet page and the
 * Welcome modal say the same thing and the states are tested on their own.
 */
import { CASH } from "./cash";
import { usd } from "./format";
import type { FaucetClaim, FaucetStatus } from "./types";

/** What the one-time SOL means for this wallet. "none": no status yet, or a gateway without the SOL drop. */
export type SolOffer =
  | { state: "available"; lamports: number }
  | { state: "received"; lamports: number }
  | { state: "unavailable"; note: string | null }
  | { state: "none" };

export function solOffer(s: FaucetStatus | null | undefined): SolOffer {
  const sol = s?.sol;
  if (!sol) return { state: "none" };
  if (sol.available && sol.amount > 0) return { state: "available", lamports: sol.amount };
  if (sol.received) return { state: "received", lamports: sol.amount };
  return { state: "unavailable", note: sol.note?.trim() || null };
}

/** Lamports as SOL with no trailing zeros: 30_000_000 → "0.03". */
export function solText(lamports: number): string {
  return (lamports / 1e9).toLocaleString("en-US", { maximumFractionDigits: 9 });
}

/** pUSDC base units per claim as "100 pUSDC". */
export function cashText(base: number): string {
  return `${usd(base, 6, 0)} ${CASH}`;
}

/** The claim button: "Get 100 pUSDC + 0.03 SOL" while the SOL is on offer, else "Get 100 pUSDC". */
export function claimLabel(cashBase: number, offer: SolOffer): string {
  return offer.state === "available" ? `Get ${cashText(cashBase)} + ${solText(offer.lamports)} SOL` : `Get ${cashText(cashBase)}`;
}

/** What devnet SOL pays for here, with the program's real numbers. */
export const SOL_USES =
  "a market locks about 0.017 SOL of rent while it runs, an open order about 0.0063 SOL until its batch clears, and each transaction costs 0.000005 SOL";

/** Why the one-time SOL is enough to start. */
export function solCovers(lamports: number): string {
  return `The ${solText(lamports)} SOL covers creating a market and placing orders on devnet: ${SOL_USES}.`;
}

/** The toast after a claim: what arrived, and why no SOL came when it didn't. */
export function claimToast(res: FaucetClaim, cashBase: number, offered: SolOffer): { title: string; body: string } {
  const cash = cashText(cashBase);
  const sent = res.sol_sent ?? 0;
  if (sent > 0) return { title: `${cash} and ${solText(sent)} SOL sent`, body: "Devnet only. Neither has any value." };
  const note = res.sol_note?.trim();
  if (note) return { title: `${cash} sent`, body: `No SOL with it: ${note}` };
  if (offered.state === "available") return { title: `${cash} sent`, body: "No SOL came with it this time. Get devnet SOL at faucet.solana.com." };
  return { title: `${cash} sent`, body: "Devnet only. It has no value." };
}
