/**
 * Selling pays the market's placement fee (`order_fee`) from the wallet's
 * collateral, like every order: a wallet that spent all its pUSDC on shares
 * (or never had a pUSDC account) can't sell until it has that much. Pure, so
 * the order ticket's note and its error wording are tested on their own.
 */
import { CASH } from "./cash";
import { NOT_ENOUGH_BALANCE, NOT_ENOUGH_CASH } from "./send";

/**
 * True when a sell can't pay the placement fee: the wallet's collateral
 * (null: not read yet, so nothing is claimed) is below the market's fee. A
 * missing token account reads as 0.
 */
export function sellNeedsFee(orderFee: number | bigint, cash: number | null): boolean {
  const fee = Number(orderFee);
  return fee > 0 && cash !== null && cash < fee;
}

/** A fee in whole units with as many decimals as it needs (at least two): 10_000 → "0.01", 5_000 → "0.005". */
export function feeText(base: number | bigint, decimals = 6): string {
  return (Number(base) / 10 ** decimals).toLocaleString("en-US", { minimumFractionDigits: 2, maximumFractionDigits: decimals });
}

/** The note's sentence: what selling needs and what this wallet has. */
export function sellFeeNote(orderFee: number | bigint, cash: number, unit = CASH, decimals = 6): string {
  const has = cash > 0 ? `only ${feeText(cash, decimals)} ${unit}` : `no ${unit}`;
  return `Selling needs a small order fee of ${feeText(orderFee, decimals)} ${unit}, paid from your wallet whether the order fills or not. This wallet has ${has}.`;
}

/** The same, for a sell that failed because the fee wasn't there (the balance changed after the page read it). */
export function sellFeeFailure(orderFee: number | bigint, unit = CASH, decimals = 6): string {
  return `Selling needs a small order fee of ${feeText(orderFee, decimals)} ${unit} from your wallet, and it doesn't have that much. Nothing was sold and your shares are still yours. Get some ${unit}, then sell again.`;
}

/**
 * Whether a failed sell's message is the fee it couldn't pay: the token
 * program's "insufficient funds" (as `friendlyErrorText` words it), a pUSDC
 * account that doesn't exist yet (the program's AccountNotInitialized), or the
 * gateway's own refusal to build such a sell. The combined "SOL or pUSDC"
 * wording is taken as the fee only when the wallet has SOL (`hasSol`).
 */
export function isSellFeeError(message: string, hasSol: boolean): boolean {
  if (message.includes(NOT_ENOUGH_CASH)) return true;
  if (message.includes(NOT_ENOUGH_BALANCE)) return hasSol;
  return /expected this account to be already initialized|AccountNotInitialized|sell pays the market's placement fee/i.test(message);
}

/**
 * A faucet refusal in plain words. The faucet's own reasons ("one claim per
 * wallet per hour: this wallet can claim again in 42 minutes") are already
 * plain: they get a lead-in and a capital letter.
 */
export function faucetRefusal(message: string): string {
  const why = message.trim().replace(/\.$/, "");
  if (!why) return "The faucet couldn't send right now. Try again in a minute.";
  const said = why.charAt(0).toUpperCase() + why.slice(1);
  if (/per hour|per wallet|claim again|try again in|allowance|too many/i.test(why)) return `The faucet won't send to this wallet yet. ${said}.`;
  return `The faucet couldn't send: ${why}.`;
}
