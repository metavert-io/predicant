use anchor_lang::prelude::*;

/// Comparison used by every machine-checkable rule: `observed <cmp> threshold`.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug, InitSpace)]
pub enum Cmp {
    Gte,
    Gt,
    Lte,
    Lt,
}

impl Cmp {
    pub fn holds(&self, observed: i128, threshold: i128) -> bool {
        match self {
            Cmp::Gte => observed >= threshold,
            Cmp::Gt => observed > threshold,
            Cmp::Lte => observed <= threshold,
            Cmp::Lt => observed < threshold,
        }
    }
}

/// How a market's outcome is decided. Fixed when the market is created and
/// part of its event id, so it can never change after anyone has traded.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, PartialEq, Eq, Debug, InitSpace)]
pub enum Rule {
    /// YES if the Pyth price (verified by the Pyth receiver program) at the first
    /// update published at or after close satisfies `price <cmp> threshold`.
    /// `threshold` is in the feed's own exponent. Readings whose confidence
    /// interval is wider than `max_conf_bps` of the price are refused. If no
    /// acceptable reading is published within `max_delay_secs` after close, the
    /// market settles INVALID and every token redeems for half.
    PythPrice {
        feed_id: [u8; 32],
        cmp: Cmp,
        threshold: i64,
        expo: i32,
        max_conf_bps: u16,
        max_delay_secs: u32,
    },
    /// YES if the SPL mint's total supply, read on-chain at or after close, satisfies the comparison.
    TokenSupply { mint: Pubkey, cmp: Cmp, threshold: u64 },
    /// YES if the token account's balance, read on-chain at or after close, satisfies the comparison.
    TokenBalance { account: Pubkey, cmp: Cmp, threshold: u64 },
    /// A question in words, settled by bonded proposals, escalating disputes and,
    /// if disputes continue, a staked commit–reveal vote.
    Question {
        #[max_len(280)]
        text: String,
        #[max_len(96)]
        source: String,
        proposal_bond: u64,
    },
}

/// The part of a market that defines *what is being predicted*. Its hash is the
/// event id: two markets on the same event share it, whoever created them.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, PartialEq, Eq, Debug)]
pub struct EventSpec {
    pub version: u8,
    pub rule: Rule,
    pub close_ts: i64,
}

impl EventSpec {
    pub fn event_id(&self) -> [u8; 32] {
        let bytes = anchor_lang::prelude::borsh::to_vec(self).expect("serialize");
        solana_sha256_hasher::hash(&bytes).to_bytes()
    }
}

/// Market parameters chosen by the creator (not part of the event id).
#[derive(AnchorSerialize, AnchorDeserialize, Clone, PartialEq, Eq, Debug)]
pub struct MarketParams {
    /// LMSR liquidity parameter in collateral base units.
    pub b: u64,
    /// Opening YES price in basis points (100..=9900).
    pub initial_price_bps: u16,
    /// Trading fee in basis points on the collateral moved (0..=200).
    pub fee_bps: u16,
    /// Slots each batch collects orders for before it can be cleared (1..=150).
    pub batch_slots: u16,
    /// Slots after an observation during which an earlier reading can replace it.
    pub challenge_slots: u32,
    /// Paid to whoever posts the deciding observation, at settlement.
    pub keeper_bounty: u64,
    /// For Question markets: the most collateral the vault may hold (security budget).
    pub max_vault: u64,
}

pub mod status {
    pub const TRADING: u8 = 0;
    pub const OBSERVED: u8 = 1;
    pub const PROPOSED: u8 = 2;
    pub const VOTING: u8 = 3;
    pub const SETTLED: u8 = 4;
}

pub mod outcome {
    pub const NONE: u8 = 0;
    pub const YES: u8 = 1;
    pub const NO: u8 = 2;
    pub const INVALID: u8 = 3;
}

#[account]
#[derive(InitSpace)]
pub struct Market {
    pub version: u8,
    pub bump: u8,
    pub event_id: [u8; 32],
    pub creator: Pubkey,
    pub rule: Rule,
    pub close_ts: i64,
    pub created_ts: i64,
    pub created_slot: u64,

    pub opened: bool,
    pub collateral_mint: Pubkey,
    pub collateral_decimals: u8,
    pub collateral_program: Pubkey,
    pub yes_mint: Pubkey,
    pub no_mint: Pubkey,

    // LMSR state (q includes the virtual opening offset)
    pub b: u64,
    pub q_yes: i128,
    pub q_no: i128,
    pub subsidy: u64,
    pub initial_price_bps: u16,
    /// Shares owed to cleared buyers that have not been minted to them yet.
    pub pending_yes: u64,
    pub pending_no: u64,

    pub fee_bps: u16,
    pub batch_slots: u16,
    pub challenge_slots: u32,
    pub keeper_bounty: u64,
    pub max_vault: u64,
    /// Collateral in the escrow account that belongs to nobody's order
    /// (bounty, bonds, vote stakes). Order escrow is tracked per batch.
    pub escrow_reserved: u64,
    /// Buy limits escrowed in batches that have not been cleared yet.
    pub escrowed_buys: u64,

    // Batches
    pub next_batch_id: u64,
    pub open_batch_close_slot: u64,
    pub open_batch_live: bool,
    pub next_to_clear: u64,

    // Resolution
    pub status: u8,
    pub outcome: u8,
    pub has_observation: bool,
    pub obs_value: i128,
    pub obs_publish_time: i64,
    pub obs_slot: u64,
    pub obs_by: Pubkey,
    pub challenge_end_slot: u64,
    pub settled_slot: u64,

    // Question markets
    pub dispute_round: u8,
    pub proposed_outcome: u8,
    pub current_bond: u64,
    pub vote_commit_end_slot: u64,
    pub vote_reveal_end_slot: u64,
    pub votes: [u64; 4],
    pub total_stake: u64,
    /// Bonds posted on each outcome (indexed by outcome::*).
    pub bond_totals: [u64; 4],
    /// The vote ended in a tie for first place: every stake and bond is returned.
    pub tied: bool,

    // Stats
    pub volume: u64,
    pub trades: u64,
}

impl Market {
    pub const SEED: &'static [u8] = b"market";

    pub fn signer_seeds<'a>(&'a self, bump: &'a [u8; 1]) -> [&'a [u8]; 4] {
        [Self::SEED, self.event_id.as_ref(), self.creator.as_ref(), bump]
    }

    pub fn lmsr(&self) -> crate::lmsr::State {
        crate::lmsr::State { q_yes: self.q_yes, q_no: self.q_no, b: self.b }
    }
}

pub mod side {
    pub const YES: u8 = 1;
    pub const NO: u8 = 2;
}

pub mod order_state {
    pub const PENDING: u8 = 0;
    pub const FILLED: u8 = 1;
    pub const EXCLUDED: u8 = 2;
    pub const CLAIMED: u8 = 3;
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug, InitSpace)]
pub struct Order {
    pub owner: Pubkey,
    /// side::YES or side::NO
    pub side: u8,
    pub is_buy: bool,
    pub shares: u64,
    /// Buy: the most collateral this order may spend, fee included (this amount is escrowed).
    /// Sell: the least collateral this order must receive, after the fee.
    pub limit: u64,
    pub state: u8,
    /// After clearing: collateral paid (buy) or received before fee (sell).
    pub amount: u64,
    pub fee: u64,
}

pub const MAX_ORDERS: usize = 32;

pub mod batch_status {
    pub const OPEN: u8 = 0;
    pub const CLEARED: u8 = 1;
}

#[account]
#[derive(InitSpace)]
pub struct Batch {
    pub market: Pubkey,
    pub id: u64,
    pub bump: u8,
    pub opened_by: Pubkey,
    pub open_slot: u64,
    pub close_slot: u64,
    pub status: u8,
    pub cleared_slot: u64,
    pub cleared_by: Pubkey,
    /// Price paid per YES / NO share in this batch, scaled by 1e12 (0 if the group was empty).
    pub price_yes_e12: u64,
    pub price_no_e12: u64,
    pub claimed: u8,
    #[max_len(32)]
    pub orders: Vec<Order>,
}

impl Batch {
    pub const SEED: &'static [u8] = b"batch";
}

/// A staked vote on a Question market (commit, then reveal).
#[account]
#[derive(InitSpace)]
pub struct Vote {
    pub market: Pubkey,
    pub voter: Pubkey,
    pub bump: u8,
    pub stake: u64,
    pub commitment: [u8; 32],
    pub revealed: bool,
    pub choice: u8,
    pub claimed: bool,
    /// YES and NO tokens the voter's wallet held in this market when committing
    /// (disclosed so conflicts of interest are visible).
    pub yes_held: u64,
    pub no_held: u64,
}

impl Vote {
    pub const SEED: &'static [u8] = b"vote";
}

/// A bond posted by a proposer or disputer on a Question market.
#[account]
#[derive(InitSpace)]
pub struct Bond {
    pub market: Pubkey,
    pub poster: Pubkey,
    pub bump: u8,
    pub round: u8,
    pub outcome: u8,
    pub amount: u64,
    pub claimed: bool,
    /// Where the evidence for this outcome can be read (e.g. an archived web page).
    #[max_len(200)]
    pub evidence_uri: String,
    /// SHA-256 of the evidence content, so a later change to the page shows.
    pub evidence_hash: [u8; 32],
}

impl Bond {
    pub const SEED: &'static [u8] = b"bond";
}
