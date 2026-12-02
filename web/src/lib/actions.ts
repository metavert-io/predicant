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
  /** Web-proof markets: paid once to each listed witness (n × witness_fee funded at opening); 0 otherwise. */
  witnessFee: bigint;
  /** Paid to whoever clears a batch with a fill, from `clearReserve` (clearReward ≤ clearReserve). */
  clearReward: bigint;
  clearReserve: bigint;
  /** Non-refundable fee every order pays when placed; burned when its batch clears. */
  orderFee: bigint;
}

/** What the creator deposits at opening: subsidy + keeper bounty + witness budget + clearing reserve. */
export function upfrontCost(subsidy: bigint, p: Pick<CreateParams, "keeperBounty" | "witnessFee" | "clearReserve">, witnesses: number): bigint {
  return subsidy + p.keeperBounty + p.witnessFee * BigInt(witnesses) + p.clearReserve;
}

export type Action =
  | { type: "order"; owner: string; market: MarketView; batchId: number; side: "yes" | "no"; action: "buy" | "sell"; shares: bigint; limit: bigint; slippageBps: number }
  | { type: "claim"; payer: string; market: MarketView; batchId: number; index: number; owner: string; side: "yes" | "no" }
  | { type: "sets"; owner: string; market: MarketView; amount: bigint; mint: boolean }
  | { type: "observe"; observer: string; market: MarketView }
  | { type: "settle"; settler: string; market: MarketView }
  | { type: "redeem"; owner: string; market: MarketView; yes: bigint; no: bigint }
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
    case "create":
      return "Create and fund the market";
  }
}

