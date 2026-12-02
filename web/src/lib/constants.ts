import { PublicKey } from "@solana/web3.js";

export const PROGRAM_ID = new PublicKey("9eStGuv98oXBk3oLQv3SAJ5JacNh5ET5NVLAWtWUBhjy");
export const TOKEN_PROGRAM = new PublicKey("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
export const TOKEN_2022_PROGRAM = new PublicKey("TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb");
export const ATA_PROGRAM = new PublicKey("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");
export const SYSTEM_PROGRAM = new PublicKey("11111111111111111111111111111111");
export const PYTH_RECEIVER = new PublicKey("rec5EKMGg6MxZYaMdyBfgwp4d5rB9T1VQH5pJv5LtFJ");

/** Account discriminators (sha256("account:<Name>")[..8]), as in the IDL. */
export const DISCRIMINATORS = {
  market: [219, 190, 213, 55, 0, 227, 198, 154],
  batch: [156, 194, 70, 44, 22, 88, 137, 44],
  witness: [104, 26, 157, 218, 145, 21, 83, 28],
  webSource: [219, 12, 190, 186, 92, 111, 46, 19],
  webProofRecord: [191, 78, 134, 59, 157, 171, 103, 214],
} as const;

/** sha256("account:PriceUpdateV2")[..8] */
export const PRICE_UPDATE_V2_DISCRIMINATOR = [34, 241, 35, 99, 157, 126, 244, 205];

/** Legacy transaction size limit (bytes on the wire). */
export const TX_LIMIT = 1232;

/** trade::PRE_CLOSE_HALT_SECS: new orders stop this many seconds before close. */
export const PRE_CLOSE_HALT_SECS = 15;
/** create_market::MIN_BATCH_SLOTS: batches collect for at least this many slots. */
export const MIN_BATCH_SLOTS = 5;
export const MAX_BATCH_SLOTS = 150;

/** Approximate slot time on Solana, used only to turn slot counts into seconds for display. */
export const SLOT_MS = 400;

export const STATUS = { trading: 0, observed: 1, proposed: 2, voting: 3, settled: 4 } as const;
export const OUTCOME = { none: 0, yes: 1, no: 2, invalid: 3 } as const;
export const SIDE = { yes: 1, no: 2 } as const;
export const ORDER_STATE = { pending: 0, filled: 1, excluded: 2, claimed: 3 } as const;

export interface FeedInfo {
  symbol: string;
  feedIdHex: string;
  /** Sponsored price-feed account maintained by Pyth. */
  account: string;
  expo: number;
  /** Whether Pyth keeps this account updated on devnet. */
  liveOnDevnet: boolean;
  /** The token on Solana a price market on this feed names (feeds.rs: wrapped SOL, Coinbase's cbBTC, Wormhole ETH). */
  mint: string;
  /** The token's name, for people. */
  token: string;
}

/** Same table as crates/predicant-sdk/src/feeds.rs. On devnet Pyth keeps SOL/USD and BTC/USD fresh; ETH/USD's account is stale. */
export const FEEDS: FeedInfo[] = [
  {
    symbol: "SOL/USD",
    feedIdHex: "ef0d8b6fda2ceba41da15d4095d1da392a0d2f8ed0c6c7bc0f4cfac8c280b56d",
    account: "7UVimffxr9ow1uXYxsr4LHAcV58mLzhmwaeKvJ1pjLiE",
    expo: -8,
    liveOnDevnet: true,
    mint: "So11111111111111111111111111111111111111112",
    token: "Wrapped SOL",
  },
  {
    symbol: "BTC/USD",
    feedIdHex: "e62df6c8b4a85fe1a67db44dc12de5db330f7ac66b72dc658afedf0f4a415b43",
    account: "4cSM2e6rvbGQUFiJbqytoVMi5GgghSMr8LwVrT9VPSPo",
    expo: -8,
    liveOnDevnet: true,
    mint: "cbbtcf3aa214zXHbiAZQwf4122FBYbraNdFqgw4iMij",
    token: "Coinbase Wrapped BTC (cbBTC)",
  },
  {
    symbol: "ETH/USD",
    feedIdHex: "ff61491a931112ddf1bd8147cd1b641375f79f5825126d665480874634fd0ace",
    account: "42amVS4KgzR9rA28tkVYqVXjq9Qa8dcZQMbH5EYFX6XC",
    expo: -8,
    liveOnDevnet: false,
    mint: "7vfCXTUXx5WJV5JADk17DUJ4ksgau7utNKj4b963voxs",
    token: "Wormhole ETH",
  },
];

export function feedById(hex: string): FeedInfo | undefined {
  return FEEDS.find((f) => f.feedIdHex === hex.toLowerCase());
}
