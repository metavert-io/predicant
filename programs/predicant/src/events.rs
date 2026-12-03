use anchor_lang::prelude::*;

#[event]
#[derive(Debug, Clone)]
pub struct MarketCreated {
    pub market: Pubkey,
    pub event_id: [u8; 32],
    pub creator: Pubkey,
    pub close_ts: i64,
    pub b: u64,
    pub subsidy: u64,
    pub initial_price_bps: u16,
}

#[event]
#[derive(Debug, Clone)]
pub struct OrderPlaced {
    pub market: Pubkey,
    pub batch: Pubkey,
    pub batch_id: u64,
    pub index: u8,
    pub owner: Pubkey,
    pub side: u8,
    pub is_buy: bool,
    pub shares: u64,
    pub limit: u64,
    pub close_slot: u64,
}

#[event]
#[derive(Debug, Clone)]
pub struct BatchCleared {
    pub market: Pubkey,
    pub batch: Pubkey,
    pub batch_id: u64,
    pub filled: u8,
    pub excluded: u8,
    pub net_yes: i128,
    pub net_no: i128,
    pub price_yes_e12: u64,
    pub price_no_e12: u64,
    pub marginal_yes_e12: u64,
    pub volume: u64,
    pub fees: u64,
    pub keeper: Pubkey,
    pub keeper_reward: u64,
}

#[event]
#[derive(Debug, Clone)]
pub struct OrderClaimed {
    pub market: Pubkey,
    pub batch_id: u64,
    pub index: u8,
    pub owner: Pubkey,
    /// order_state::FILLED or EXCLUDED before this claim.
    pub state: u8,
    pub side: u8,
    pub is_buy: bool,
    pub shares: u64,
    /// Collateral the order paid (buy) or received before fee (sell); 0 if left out.
    pub filled_amount: u64,
    /// Collateral sent to the owner by this claim (refund or proceeds).
    pub paid_out: u64,
    pub fee: u64,
}

#[event]
#[derive(Debug, Clone)]
pub struct Observed {
    pub market: Pubkey,
    pub value: i128,
    pub publish_time: i64,
    pub by: Pubkey,
    pub challenge_end_slot: u64,
    pub replaced: bool,
}

/// One of a price market's three readings (close, +30 s, +60 s) was posted.
#[event]
#[derive(Debug, Clone)]
pub struct PriceReadingPosted {
    pub market: Pubkey,
    pub slot_index: u8,
    pub price: i64,
    pub publish_time: i64,
    pub canonical: bool,
    pub by: Pubkey,
    pub end_slot: u64,
    pub replaced: bool,
}

#[event]
#[derive(Debug, Clone)]
pub struct Settled {
    pub market: Pubkey,
    pub outcome: u8,
    pub value: i128,
    pub settled_by: Pubkey,
    pub bounty_to: Pubkey,
    pub bounty: u64,
}

#[event]
#[derive(Debug, Clone)]
pub struct Redeemed {
    pub market: Pubkey,
    pub owner: Pubkey,
    pub yes: u64,
    pub no: u64,
    pub paid: u64,
}

#[event]
#[derive(Debug, Clone)]
pub struct SetsMinted {
    pub market: Pubkey,
    pub owner: Pubkey,
    pub amount: u64,
    pub minted: bool,
}

#[event]
#[derive(Debug, Clone)]
pub struct WitnessRegistered {
    pub witness: Pubkey,
    pub address: [u8; 20],
    pub operator: Pubkey,
    pub stake: u64,
}

#[event]
#[derive(Debug, Clone)]
pub struct WitnessSlashed {
    pub witness: Pubkey,
    pub address: [u8; 20],
    pub reporter: Pubkey,
    pub reward: u64,
    pub burned: u64,
}

#[event]
#[derive(Debug, Clone)]
pub struct WebProven {
    pub market: Pubkey,
    /// Which listed source this evidence read.
    pub source: u8,
    pub url: String,
    pub fetched_at: i64,
    pub content_sha256: [u8; 32],
    pub extracted: String,
    pub signers: Vec<[u8; 20]>,
    pub by: Pubkey,
    /// Enough sources have now shown the claim; the challenge window started.
    pub complete: bool,
}

#[event]
#[derive(Debug, Clone)]
pub struct SourceReported {
    pub source: Pubkey,
    pub host: String,
    pub witness: [u8; 20],
    pub result: u8,
    pub fetched_at: i64,
}

#[event]
#[derive(Debug, Clone)]
pub struct SourceDisagreement {
    pub source: Pubkey,
    pub host: String,
    pub witness_a: [u8; 20],
    pub witness_b: [u8; 20],
}

#[event]
#[derive(Debug, Clone)]
pub struct SourceRetraction {
    pub source: Pubkey,
    pub host: String,
    pub market: Pubkey,
    pub witness: [u8; 20],
}

#[event]
#[derive(Debug, Clone)]
pub struct WebChallenged {
    pub market: Pubkey,
    pub challenger: Pubkey,
}

#[event]
#[derive(Debug, Clone)]
pub struct WitnessPaid {
    pub market: Pubkey,
    pub address: [u8; 20],
    pub result: u8,
    pub amount: u64,
}

#[event]
#[derive(Debug, Clone)]
pub struct VolumeChecked {
    pub market: Pubkey,
    pub mint: Pubkey,
    pub checked_ts: i64,
}

#[event]
#[derive(Debug, Clone)]
pub struct OpenPriceRecorded {
    pub market: Pubkey,
    pub price: i64,
    pub publish_time: i64,
}

/// A market's creator attached its tags (once; they can't change).
#[event]
#[derive(Debug, Clone)]
pub struct MarketTagged {
    pub market: Pubkey,
    pub tags: Vec<String>,
}
