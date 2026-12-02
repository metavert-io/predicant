//! Well-known Pyth price feeds and their sponsored on-chain accounts (shard 0).
//! The program never trusts this table: it checks the feed id written by the
//! Pyth receiver. The table only turns ids into names and finds accounts.

use anchor_lang::prelude::Pubkey;
use std::str::FromStr;

pub struct Feed {
    pub symbol: &'static str,
    pub feed_id_hex: &'static str,
    /// Sponsored price-feed account maintained by Pyth (same on devnet and mainnet).
    pub account: &'static str,
    pub expo: i32,
    /// The token on Solana a price market on this feed names (mainnet mint,
    /// read by the volume check): wrapped SOL, Coinbase's cbBTC, Wormhole ETH.
    pub mint: &'static str,
}

pub const FEEDS: &[Feed] = &[
    Feed {
        symbol: "SOL/USD",
        feed_id_hex: "ef0d8b6fda2ceba41da15d4095d1da392a0d2f8ed0c6c7bc0f4cfac8c280b56d",
        account: "7UVimffxr9ow1uXYxsr4LHAcV58mLzhmwaeKvJ1pjLiE",
        expo: -8,
        mint: "So11111111111111111111111111111111111111112",
    },
    Feed {
        symbol: "BTC/USD",
        feed_id_hex: "e62df6c8b4a85fe1a67db44dc12de5db330f7ac66b72dc658afedf0f4a415b43",
        account: "4cSM2e6rvbGQUFiJbqytoVMi5GgghSMr8LwVrT9VPSPo",
        expo: -8,
        mint: "cbbtcf3aa214zXHbiAZQwf4122FBYbraNdFqgw4iMij",
    },
    Feed {
        symbol: "ETH/USD",
        feed_id_hex: "ff61491a931112ddf1bd8147cd1b641375f79f5825126d665480874634fd0ace",
        account: "42amVS4KgzR9rA28tkVYqVXjq9Qa8dcZQMbH5EYFX6XC",
        expo: -8,
        mint: "7vfCXTUXx5WJV5JADk17DUJ4ksgau7utNKj4b963voxs",
    },
];

pub fn by_symbol(symbol: &str) -> Option<&'static Feed> {
    FEEDS.iter().find(|f| f.symbol.eq_ignore_ascii_case(symbol))
}

pub fn by_id(feed_id: &[u8; 32]) -> Option<&'static Feed> {
    let h = hex::encode(feed_id);
    FEEDS.iter().find(|f| f.feed_id_hex == h)
}

impl Feed {
    pub fn id(&self) -> [u8; 32] {
        let mut out = [0u8; 32];
        out.copy_from_slice(&hex::decode(self.feed_id_hex).expect("hex"));
        out
    }
    pub fn mint(&self) -> Pubkey {
        Pubkey::from_str(self.mint).expect("pubkey")
    }
    pub fn account(&self) -> Pubkey {
        Pubkey::from_str(self.account).expect("pubkey")
    }
}
