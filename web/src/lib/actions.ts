/** Every write the app can make, described as data. Both sources turn these into transactions. */
import type { EventSpec } from "./eventspec";
import type { MarketView } from "./types";
import { CASH } from "./cash";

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
  /** Redeem several settled markets at once: REDEEM_PER_TX to a transaction, signed together. */
  | { type: "redeem_many"; owner: string; items: Array<{ market: MarketView; yes: bigint; no: bigint }> }
  /** `tags`: 1–3 normalized tags, added with a tag_market instruction (only when the deployed program takes them). */
  | { type: "create"; creator: string; spec: EventSpec; params: CreateParams; collateralMint: string; tags?: string[]; /** Stop trading before close (unix seconds); set before opening. */ tradingEndTs?: number }
  /** Price markets, step 2 of 4: witnesses show the token's 24-hour volume meets the minimum. Anyone may send it. */
  | { type: "check_volume"; submitter: string; market: MarketView }
  /** Price markets, step 3 of 4: a fresh Pyth price, with witness prices that agree, becomes the opening price. */
  | { type: "open_price"; submitter: string; market: MarketView }
  /** Open (fund) a created market; price markets: step 4 of 4. The creator signs. */
  | { type: "open"; creator: string; market: MarketView };

/** Redemptions in one transaction (each adds six accounts; three keep it well under the size limit). */
export const REDEEM_PER_TX = 3;

/** What the action does, in words, for the wallet step and the activity line. */
export function describe(a: Action): string {
  switch (a.type) {
    case "order":
      return `${a.action === "buy" ? "Buy" : "Sell"} ${Number(a.shares) / 1e6} ${a.side.toUpperCase()} shares in batch #${a.batchId}`;
    case "claim":
      return `Deliver order ${a.index + 1} of batch #${a.batchId}`;
    case "sets":
      return a.mint ? `Turn ${Number(a.amount) / 1e6} ${CASH} into YES + NO pairs` : `Turn ${Number(a.amount) / 1e6} YES + NO pairs back into ${CASH}`;
    case "observe":
      return "Post the deciding reading";
    case "settle":
      return "Settle the market";
    case "redeem":
      return `Redeem outcome tokens for ${CASH}`;
    case "redeem_many":
      return `Redeem ${a.items.length} settled market${a.items.length === 1 ? "" : "s"} for ${CASH}`;
    case "create":
      return a.spec.rule.kind === "pyth_price" ? "Create the price market (step 1 of 4)" : "Create and fund the market";
    case "check_volume":
      return "Post the witnesses' volume check (step 2 of 4)";
    case "open_price":
      return "Record the opening price (step 3 of 4)";
    case "open":
      return "Open and fund the market";
  }
}

