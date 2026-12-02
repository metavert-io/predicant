/** Every write the app can make, described as data. Both sources turn these into transactions. */
import type { EventSpec } from "./eventspec";
import type { MarketView } from "./types";

export interface CreateParams {
  b: bigint;
  initialPriceBps: number;
  feeBps: number;
  batchSlots: number;
  challengeSlots: number;
  keeperBounty: bigint;
  maxVault: bigint;
}

export type Action =
  | { type: "order"; owner: string; market: MarketView; batchId: number; side: "yes" | "no"; action: "buy" | "sell"; shares: bigint; limit: bigint; slippageBps: number }
  | { type: "claim"; payer: string; market: MarketView; batchId: number; index: number; owner: string; side: "yes" | "no" }
  | { type: "sets"; owner: string; market: MarketView; amount: bigint; mint: boolean }
  | { type: "observe"; observer: string; market: MarketView }
  | { type: "settle"; settler: string; market: MarketView }
  | { type: "redeem"; owner: string; market: MarketView; yes: bigint; no: bigint }
  | { type: "bond"; poster: string; market: MarketView; round: number; choice: "yes" | "no" | "invalid"; amount: bigint }
  | { type: "commit"; voter: string; market: MarketView; commitment: Uint8Array; stake: bigint; choice: "yes" | "no" | "invalid" }
  | { type: "reveal"; voter: string; market: MarketView; choice: "yes" | "no" | "invalid"; salt: Uint8Array }
  | { type: "claimBond"; payer: string; market: MarketView; round: number; owner: string }
  | { type: "claimVote"; payer: string; market: MarketView; owner: string }
  | { type: "create"; creator: string; spec: EventSpec; params: CreateParams; collateralMint: string };

/** What the action does, in words, for the wallet step and the activity line. */
export function describe(a: Action): string {
  switch (a.type) {
    case "order":
      return `${a.action === "buy" ? "Buy" : "Sell"} ${Number(a.shares) / 1e6} ${a.side.toUpperCase()} shares in batch #${a.batchId}`;
    case "claim":
      return `Deliver order ${a.index + 1} of batch #${a.batchId}`;
    case "sets":
      return a.mint ? `Turn ${Number(a.amount) / 1e6} USDC into YES + NO pairs` : `Turn ${Number(a.amount) / 1e6} YES + NO pairs back into USDC`;
    case "observe":
      return "Post the deciding reading";
    case "settle":
      return "Settle the market";
    case "redeem":
      return "Redeem outcome tokens for USDC";
    case "bond":
      return a.round === 0 ? `Propose ${a.choice.toUpperCase()}` : `Dispute with ${a.choice.toUpperCase()}`;
    case "commit":
      return "Commit a sealed vote";
    case "reveal":
      return "Reveal your vote";
    case "claimBond":
      return "Collect a bond payout";
    case "claimVote":
      return "Collect a vote payout";
    case "create":
      return "Create and fund the market";
  }
}

export const OUTCOME_NUM = { yes: 1, no: 2, invalid: 3 } as const;
