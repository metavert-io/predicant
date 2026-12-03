//! Every Predicant address, derived locally.

use anchor_lang::prelude::Pubkey;

use crate::{ATA_PROGRAM, PROGRAM_ID, TOKEN_2022_PROGRAM};

pub fn market(event_id: &[u8; 32], creator: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[b"market", event_id, creator.as_ref()], &PROGRAM_ID).0
}

fn by_market(seed: &[u8], market: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[seed, market.as_ref()], &PROGRAM_ID).0
}

pub fn yes_mint(market: &Pubkey) -> Pubkey {
    by_market(b"yes", market)
}
pub fn no_mint(market: &Pubkey) -> Pubkey {
    by_market(b"no", market)
}
pub fn vault(market: &Pubkey) -> Pubkey {
    by_market(b"vault", market)
}
pub fn fee_vault(market: &Pubkey) -> Pubkey {
    by_market(b"fees", market)
}
pub fn escrow(market: &Pubkey) -> Pubkey {
    by_market(b"escrow", market)
}
pub fn escrow_yes(market: &Pubkey) -> Pubkey {
    by_market(b"escrow_yes", market)
}
pub fn escrow_no(market: &Pubkey) -> Pubkey {
    by_market(b"escrow_no", market)
}

pub fn batch(market: &Pubkey, id: u64) -> Pubkey {
    Pubkey::find_program_address(&[b"batch", market.as_ref(), &id.to_le_bytes()], &PROGRAM_ID).0
}

pub fn ata(owner: &Pubkey, mint: &Pubkey, token_program: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[owner.as_ref(), token_program.as_ref(), mint.as_ref()], &ATA_PROGRAM).0
}

/// An owner's YES or NO token account (outcome tokens are Token-2022).
pub fn outcome_ata(owner: &Pubkey, outcome_mint: &Pubkey) -> Pubkey {
    ata(owner, outcome_mint, &TOKEN_2022_PROGRAM)
}

pub fn witness(address: &[u8; 20]) -> Pubkey {
    Pubkey::find_program_address(&[b"witness", address], &PROGRAM_ID).0
}

/// A price market's three Pyth readings.
pub fn price_readings(market: &Pubkey) -> Pubkey {
    by_market(b"readings", market)
}

/// A market's tags (set once by its creator; absent until then).
pub fn market_tags(market: &Pubkey) -> Pubkey {
    by_market(b"tags", market)
}

pub fn web_proof(market: &Pubkey) -> Pubkey {
    by_market(b"webproof", market)
}

/// A web source's integrity record: keyed by the SHA-256 of its lowercased host.
pub fn web_source(host: &str) -> Pubkey {
    let h = predicant::state::host_hash(&host.to_ascii_lowercase());
    Pubkey::find_program_address(&[b"source", &h], &PROGRAM_ID).0
}

pub fn receipt(key: &[u8; 32]) -> Pubkey {
    Pubkey::find_program_address(&[b"receipt", key], &PROGRAM_ID).0
}

/// One retraction counted per market and listed source.
pub fn retraction_receipt(market: &Pubkey, source_index: u8) -> Pubkey {
    Pubkey::find_program_address(&[b"receipt", b"retraction", market.as_ref(), &[source_index]], &PROGRAM_ID).0
}


/// Marks a witness as paid for a market.
pub fn witness_pay_receipt(market: &Pubkey, address: &[u8; 20]) -> Pubkey {
    Pubkey::find_program_address(&[b"receipt", b"witness-pay", market.as_ref(), address.as_ref()], &PROGRAM_ID).0
}
