import { config } from "./config";

/** Predicant's devnet test dollar: 6 decimals, minted only by the devnet faucet. */
export const PUSDC_MINT = "RD11Y2hL8rJNQVz4FcY7vcvJu2WPQQ4Q7hiJixJHKcv";

/** The collateral every market in this app is created in. */
export const CASH_MINT = config.collateralMint ?? PUSDC_MINT;

/** What the app calls its collateral: pUSDC off mainnet, USDC on mainnet. */
export const CASH = config.cluster === "mainnet-beta" ? "USDC" : "pUSDC";

/** The faucet exists off mainnet only. */
export const HAS_FAUCET = config.cluster !== "mainnet-beta";

/** Solana's own devnet SOL faucet. */
export const SOL_FAUCET_URL = "https://faucet.solana.com";

/**
 * How the app names a market's collateral: its own dollar by name, any other
 * token by a short address, so a market in some other token never reads as
 * pUSDC/USDC. `isCash` also says whether the wallet's CASH balance applies.
 */
export function collateralUnit(mint: string): { isCash: boolean; unit: string } {
  return mint === CASH_MINT ? { isCash: true, unit: CASH } : { isCash: false, unit: `${mint.slice(0, 4)}…${mint.slice(-4)} tokens` };
}
