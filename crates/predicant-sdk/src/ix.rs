//! Instruction builders for every Predicant instruction.

use anchor_lang::prelude::{AccountMeta, Pubkey};
use anchor_lang::solana_program::instruction::Instruction;
use anchor_lang::solana_program::system_program;
use anchor_lang::{InstructionData, ToAccountMetas};
use predicant::{accounts as acc, instruction as data};

use crate::pda;
use crate::{EventSpec, Market, MarketParams, ATA_PROGRAM, PROGRAM_ID, TOKEN_2022_PROGRAM};

pub const INSTRUCTIONS_SYSVAR: Pubkey = Pubkey::from_str_const("Sysvar1nstructions1111111111111111111111111");

fn ix(accounts: Vec<AccountMeta>, data: Vec<u8>) -> Instruction {
    Instruction { program_id: PROGRAM_ID, accounts, data }
}

/// Addresses of an existing market, read from its account.
#[derive(Clone, Copy, Debug)]
pub struct MarketKeys {
    pub market: Pubkey,
    pub collateral_mint: Pubkey,
    pub collateral_program: Pubkey,
    pub yes_mint: Pubkey,
    pub no_mint: Pubkey,
    pub creator: Pubkey,
    /// The market's placement fee. Sells pass the owner's collateral account
    /// only when it is non-zero (the fee is paid from it).
    pub order_fee: u64,
}

impl MarketKeys {
    pub fn from_market(market: Pubkey, m: &Market) -> MarketKeys {
        MarketKeys {
            market,
            collateral_mint: m.collateral_mint,
            collateral_program: m.collateral_program,
            yes_mint: m.yes_mint,
            no_mint: m.no_mint,
            creator: m.creator,
            order_fee: m.order_fee,
        }
    }
    pub fn outcome_mint(&self, side: u8) -> Pubkey {
        if side == crate::side::YES {
            self.yes_mint
        } else {
            self.no_mint
        }
    }
    pub fn escrow_outcome(&self, side: u8) -> Pubkey {
        if side == crate::side::YES {
            pda::escrow_yes(&self.market)
        } else {
            pda::escrow_no(&self.market)
        }
    }
    pub fn collateral_ata(&self, owner: &Pubkey) -> Pubkey {
        pda::ata(owner, &self.collateral_mint, &self.collateral_program)
    }
}

/// create_market + open_market. Returns (market address, instructions).
pub fn create_and_open(
    creator: &Pubkey,
    spec: &EventSpec,
    params: &MarketParams,
    collateral_mint: &Pubkey,
    collateral_program: &Pubkey,
) -> (Pubkey, Vec<Instruction>) {
    let event_id = spec.event_id();
    let market = pda::market(&event_id, creator);
    let yes_mint = pda::yes_mint(&market);
    let no_mint = pda::no_mint(&market);
    let create = ix(
        acc::CreateMarket {
            creator: *creator,
            market,
            collateral_mint: *collateral_mint,
            yes_mint,
            no_mint,
            collateral_program: *collateral_program,
            outcome_program: TOKEN_2022_PROGRAM,
            system_program: system_program::ID,
        }
        .to_account_metas(None),
        data::CreateMarket { event_id, spec: spec.clone(), params: params.clone() }.data(),
    );
    let mut create = create;
    // Web-proof markets check that every listed witness is registered, and
    // record the market's obligation on each (so the accounts are writable).
    if let crate::Rule::WebProof { witnesses, .. } = &spec.rule {
        for w in witnesses {
            create.accounts.push(AccountMeta::new(pda::witness(w), false));
        }
    }
    let open = ix(
        acc::OpenMarket {
            creator: *creator,
            market,
            collateral_mint: *collateral_mint,
            yes_mint,
            no_mint,
            vault: pda::vault(&market),
            fee_vault: pda::fee_vault(&market),
            escrow: pda::escrow(&market),
            escrow_yes: pda::escrow_yes(&market),
            escrow_no: pda::escrow_no(&market),
            creator_collateral: pda::ata(creator, collateral_mint, collateral_program),
            collateral_program: *collateral_program,
            outcome_program: TOKEN_2022_PROGRAM,
            system_program: system_program::ID,
        }
        .to_account_metas(None),
        data::OpenMarket {}.data(),
    );
    let mut open = open;
    open.accounts.extend(open_stake_accounts(&spec.rule));
    (market, vec![create, open])
}

/// The SOL/USD price account (Pyth's sponsored shard-0 account, the same on
/// devnet and mainnet) that values a web market's witness stake at opening.
pub fn sol_usd_account() -> Pubkey {
    crate::feeds::by_symbol("SOL/USD").expect("SOL/USD feed").account()
}

/// The remaining accounts open_market takes for a web-proof market: the
/// SOL/USD price account, then each listed witness in order, read-only (the
/// market's money is capped at 20× its cheapest quorum's stake). None for
/// other kinds.
pub fn open_stake_accounts(rule: &crate::Rule) -> Vec<AccountMeta> {
    match rule {
        crate::Rule::WebProof { witnesses, .. } => std::iter::once(AccountMeta::new_readonly(sol_usd_account(), false))
            .chain(witnesses.iter().map(|w| AccountMeta::new_readonly(pda::witness(w), false)))
            .collect(),
        _ => vec![],
    }
}

/// Place an order in batch `batch_id` (the open batch, or the next one).
pub fn place_order(
    k: &MarketKeys,
    owner: &Pubkey,
    batch_id: u64,
    side: u8,
    is_buy: bool,
    shares: u64,
    limit: u64,
) -> Instruction {
    let (owner_collateral, outcome_mint, owner_outcome, escrow_outcome) = if is_buy {
        (Some(k.collateral_ata(owner)), None, None, None)
    } else {
        let mint = k.outcome_mint(side);
        // Sells pass the collateral account only when there is a placement fee
        // to pay from it (a seller may have no collateral account at all).
        let owner_collateral = if k.order_fee > 0 { Some(k.collateral_ata(owner)) } else { None };
        (owner_collateral, Some(mint), Some(pda::outcome_ata(owner, &mint)), Some(k.escrow_outcome(side)))
    };
    ix(
        acc::PlaceOrder {
            owner: *owner,
            market: k.market,
            batch: pda::batch(&k.market, batch_id),
            collateral_mint: k.collateral_mint,
            vault: pda::vault(&k.market),
            escrow: pda::escrow(&k.market),
            owner_collateral,
            outcome_mint,
            owner_outcome,
            escrow_outcome,
            collateral_program: k.collateral_program,
            outcome_program: TOKEN_2022_PROGRAM,
            system_program: system_program::ID,
        }
        .to_account_metas(None),
        data::PlaceOrder { batch_id, side, is_buy, shares, limit }.data(),
    )
}

pub fn clear_batch(k: &MarketKeys, keeper: &Pubkey, batch_id: u64) -> Instruction {
    ix(
        acc::ClearBatch {
            keeper: *keeper,
            market: k.market,
            batch: pda::batch(&k.market, batch_id),
            collateral_mint: k.collateral_mint,
            yes_mint: k.yes_mint,
            no_mint: k.no_mint,
            vault: pda::vault(&k.market),
            fee_vault: pda::fee_vault(&k.market),
            escrow: pda::escrow(&k.market),
            escrow_yes: pda::escrow_yes(&k.market),
            escrow_no: pda::escrow_no(&k.market),
            keeper_collateral: k.collateral_ata(keeper),
            collateral_program: k.collateral_program,
            outcome_program: TOKEN_2022_PROGRAM,
        }
        .to_account_metas(None),
        data::ClearBatch {}.data(),
    )
}

pub fn claim_order(k: &MarketKeys, payer: &Pubkey, batch_id: u64, index: u8, owner: &Pubkey, side: u8) -> Instruction {
    let outcome_mint = k.outcome_mint(side);
    ix(
        acc::ClaimOrder {
            payer: *payer,
            market: k.market,
            batch: pda::batch(&k.market, batch_id),
            owner: *owner,
            collateral_mint: k.collateral_mint,
            outcome_mint,
            owner_collateral: k.collateral_ata(owner),
            owner_outcome: pda::outcome_ata(owner, &outcome_mint),
            escrow: pda::escrow(&k.market),
            escrow_outcome: k.escrow_outcome(side),
            collateral_program: k.collateral_program,
            outcome_program: TOKEN_2022_PROGRAM,
            associated_token_program: ATA_PROGRAM,
            system_program: system_program::ID,
        }
        .to_account_metas(None),
        data::ClaimOrder { index }.data(),
    )
}

pub fn close_batch(k: &MarketKeys, batch_id: u64, opened_by: &Pubkey) -> Instruction {
    ix(
        acc::CloseBatch { opened_by: *opened_by, batch: pda::batch(&k.market, batch_id) }.to_account_metas(None),
        data::CloseBatch {}.data(),
    )
}

pub fn sets(k: &MarketKeys, owner: &Pubkey, amount: u64, mint: bool) -> Instruction {
    ix(
        acc::Sets {
            owner: *owner,
            market: k.market,
            collateral_mint: k.collateral_mint,
            yes_mint: k.yes_mint,
            no_mint: k.no_mint,
            vault: pda::vault(&k.market),
            owner_collateral: k.collateral_ata(owner),
            owner_yes: pda::outcome_ata(owner, &k.yes_mint),
            owner_no: pda::outcome_ata(owner, &k.no_mint),
            collateral_program: k.collateral_program,
            outcome_program: TOKEN_2022_PROGRAM,
            associated_token_program: ATA_PROGRAM,
            system_program: system_program::ID,
        }
        .to_account_metas(None),
        data::Sets { amount, mint }.data(),
    )
}

/// Post a Pyth update as one of a price market's readings (`slot_index` 0, 1
/// or 2: close, +30 s, +60 s). The first one also creates the readings account,
/// paid by `observer`.
pub fn observe_pyth(market: &Pubkey, observer: &Pubkey, price_update: &Pubkey, slot_index: u8) -> Instruction {
    ix(
        acc::ObservePyth {
            observer: *observer,
            market: *market,
            readings: pda::price_readings(market),
            price_update: *price_update,
            system_program: system_program::ID,
        }
        .to_account_metas(None),
        data::ObservePyth { slot_index }.data(),
    )
}

pub fn observe_account(market: &Pubkey, observer: &Pubkey, target: &Pubkey) -> Instruction {
    ix(
        acc::ObserveAccount { observer: *observer, market: *market, target: *target, instructions: INSTRUCTIONS_SYSVAR }
            .to_account_metas(None),
        data::ObserveAccount {}.data(),
    )
}

/// `bounty_owner` is the observer whose reading decides the market, or the
/// settler when the market settles INVALID for lack of a reading.
pub fn settle(k: &MarketKeys, settler: &Pubkey, bounty_owner: &Pubkey) -> Instruction {
    ix(
        acc::Settle {
            settler: *settler,
            market: k.market,
            collateral_mint: k.collateral_mint,
            escrow: pda::escrow(&k.market),
            bounty_to: k.collateral_ata(bounty_owner),
            collateral_program: k.collateral_program,
            web_record: None,
            price_readings: None,
        }
        .to_account_metas(None),
        data::Settle {}.data(),
    )
}

/// Settle a price market that has readings posted: on their median once all
/// three are final, or INVALID if one is still missing after the deadline.
/// `bounty_owner`: see `readings::settle_state`.
pub fn settle_price(k: &MarketKeys, settler: &Pubkey, bounty_owner: &Pubkey) -> Instruction {
    ix(
        acc::Settle {
            settler: *settler,
            market: k.market,
            collateral_mint: k.collateral_mint,
            escrow: pda::escrow(&k.market),
            bounty_to: k.collateral_ata(bounty_owner),
            collateral_program: k.collateral_program,
            web_record: None,
            price_readings: Some(pda::price_readings(&k.market)),
        }
        .to_account_metas(None),
        data::Settle {}.data(),
    )
}

/// Settle a web-proof market that has a posted claim (bonds settle from its record).
/// `bounty_owner`: see `web_settlement_preview`.
pub fn settle_web(k: &MarketKeys, settler: &Pubkey, bounty_owner: &Pubkey) -> Instruction {
    ix(
        acc::Settle {
            settler: *settler,
            market: k.market,
            collateral_mint: k.collateral_mint,
            escrow: pda::escrow(&k.market),
            bounty_to: k.collateral_ata(bounty_owner),
            collateral_program: k.collateral_program,
            web_record: Some(pda::web_proof(&k.market)),
            price_readings: None,
        }
        .to_account_metas(None),
        data::Settle {}.data(),
    )
}

pub fn redeem(k: &MarketKeys, owner: &Pubkey, yes: u64, no: u64) -> Instruction {
    ix(
        acc::Redeem {
            owner: *owner,
            market: k.market,
            collateral_mint: k.collateral_mint,
            yes_mint: k.yes_mint,
            no_mint: k.no_mint,
            vault: pda::vault(&k.market),
            owner_collateral: k.collateral_ata(owner),
            owner_yes: (yes > 0).then(|| pda::outcome_ata(owner, &k.yes_mint)),
            owner_no: (no > 0).then(|| pda::outcome_ata(owner, &k.no_mint)),
            collateral_program: k.collateral_program,
            outcome_program: TOKEN_2022_PROGRAM,
        }
        .to_account_metas(None),
        data::Redeem { yes, no }.data(),
    )
}

pub fn creator_withdraw(k: &MarketKeys) -> Instruction {
    ix(
        acc::CreatorWithdraw {
            creator: k.creator,
            market: k.market,
            collateral_mint: k.collateral_mint,
            yes_mint: k.yes_mint,
            no_mint: k.no_mint,
            vault: pda::vault(&k.market),
            fee_vault: pda::fee_vault(&k.market),
            escrow: pda::escrow(&k.market),
            creator_collateral: k.collateral_ata(&k.creator),
            collateral_program: k.collateral_program,
        }
        .to_account_metas(None),
        data::CreatorWithdraw {}.data(),
    )
}

/// Create an associated token account if it does not exist (idempotent).
pub fn create_ata_idempotent(payer: &Pubkey, owner: &Pubkey, mint: &Pubkey, token_program: &Pubkey) -> Instruction {
    Instruction {
        program_id: ATA_PROGRAM,
        accounts: vec![
            AccountMeta::new(*payer, true),
            AccountMeta::new(pda::ata(owner, mint, token_program), false),
            AccountMeta::new_readonly(*owner, false),
            AccountMeta::new_readonly(*mint, false),
            AccountMeta::new_readonly(system_program::ID, false),
            AccountMeta::new_readonly(*token_program, false),
        ],
        data: vec![1],
    }
}

/// The compute-unit limit for one order transaction (the collateral account,
/// idempotent, and place_order): what the costliest order measured in LiteSVM
/// uses, times 1.5 plus 50,000 for instructions a wallet adds before signing
/// (tests/lifecycle.rs orders_fit_the_gateways_compute_limit). Wallets such as
/// Phantom set their priority fee in proportion to the limit, so asking for
/// 1,000,000 made an order cost many times the base fee.
///
/// The cost depends on the wallet's keys (finding each account's address takes
/// more tries for some keys than others): over 25 runs with random keys the
/// costliest order used 82,898 to 103,898 units. 250,000 covers orders up to
/// about 133,000 units with that room; 200,000 left the worst of them short.
pub const ORDER_COMPUTE_UNITS: u32 = 250_000;

/// Request a compute-unit limit (ComputeBudget SetComputeUnitLimit).
pub fn compute_limit(units: u32) -> Instruction {
    let mut d = vec![2u8];
    d.extend_from_slice(&units.to_le_bytes());
    Instruction {
        program_id: Pubkey::from_str_const("ComputeBudget111111111111111111111111111111"),
        accounts: vec![],
        data: d,
    }
}

// ---------------------------------------------------------------- witnesses and web proofs

/// `max_obligation_secs`: the furthest ahead a new market may tie up this
/// witness's stake (0 = the default, 60 days).
#[allow(clippy::too_many_arguments)]
pub fn register_witness(
    operator: &Pubkey,
    address: [u8; 20],
    proof: [u8; 65],
    name: &str,
    endpoint: &str,
    stake: u64,
    max_obligation_secs: u32,
) -> Instruction {
    ix(
        acc::RegisterWitness { operator: *operator, witness: pda::witness(&address), system_program: system_program::ID }
            .to_account_metas(None),
        data::RegisterWitness { address, proof, name: name.into(), endpoint: endpoint.into(), stake, max_obligation_secs }
            .data(),
    )
}

fn manage(operator: &Pubkey, address: &[u8; 20]) -> Vec<AccountMeta> {
    acc::ManageWitness { operator: *operator, witness: pda::witness(address), system_program: system_program::ID }
        .to_account_metas(None)
}

pub fn add_stake(operator: &Pubkey, address: &[u8; 20], amount: u64) -> Instruction {
    ix(manage(operator, address), data::AddStake { amount }.data())
}

pub fn update_witness(operator: &Pubkey, address: &[u8; 20], name: &str, endpoint: &str, max_obligation_secs: u32) -> Instruction {
    ix(
        manage(operator, address),
        data::UpdateWitness { name: name.into(), endpoint: endpoint.into(), max_obligation_secs }.data(),
    )
}

pub fn request_unbond(operator: &Pubkey, address: &[u8; 20]) -> Instruction {
    ix(manage(operator, address), data::RequestUnbond {}.data())
}

pub fn withdraw_stake(operator: &Pubkey, address: &[u8; 20]) -> Instruction {
    ix(manage(operator, address), data::WithdrawStake {}.data())
}


pub const INCINERATOR: Pubkey = Pubkey::from_str_const("1nc1nerator11111111111111111111111111111111");

pub fn slash_witness(
    reporter: &Pubkey,
    address: &[u8; 20],
    a: crate::WebStatement,
    sig_a: [u8; 65],
    b: crate::WebStatement,
    sig_b: [u8; 65],
) -> Instruction {
    ix(
        acc::SlashWitness { reporter: *reporter, witness: pda::witness(address), incinerator: INCINERATOR }
            .to_account_metas(None),
        data::SlashWitness { a, sig_a, b, sig_b }.data(),
    )
}

fn witness_metas(metas: &mut Vec<AccountMeta>, signers: &[[u8; 20]]) {
    for s in signers {
        metas.push(AccountMeta::new(pda::witness(s), false));
    }
}

/// Post n − f witnesses' sightings as evidence for a web-proof market's
/// outcome (`claim`: `web_result::HOLDS` for YES, `DOES_NOT_HOLD` for NO).
/// `signers` are the witness addresses in the same order as `sightings`.
pub fn observe_web(
    k: &MarketKeys,
    url: &str,
    source_index: u8,
    observer: &Pubkey,
    claim: u8,
    sightings: Vec<predicant::state::Sighting>,
    signers: &[[u8; 20]],
) -> Instruction {
    let (source, host_hash) = source_of(url);
    let mut metas = acc::ObserveWeb {
        observer: *observer,
        market: k.market,
        record: pda::web_proof(&k.market),
        source,
        system_program: system_program::ID,
    }
    .to_account_metas(None);
    witness_metas(&mut metas, signers);
    ix(metas, data::ObserveWeb { host_hash, source: source_index, claim, sightings }.data())
}

/// Challenge a posted claim with f + 1 opposite sightings of listed source
/// `source_index` (see `predicant::instructions::web::challenge_window` for
/// which readings count): the market will settle INVALID. The challenger pays
/// for the source's record if no market has used its host yet.
pub fn contradict_web(
    k: &MarketKeys,
    url: &str,
    source_index: u8,
    challenger: &Pubkey,
    sightings: Vec<predicant::state::Sighting>,
    signers: &[[u8; 20]],
) -> Instruction {
    let (source, host_hash) = source_of(url);
    let mut metas = acc::ContradictWeb {
        challenger: *challenger,
        market: k.market,
        record: pda::web_proof(&k.market),
        source,
        system_program: system_program::ID,
    }
    .to_account_metas(None);
    witness_metas(&mut metas, signers);
    ix(metas, data::ContradictWeb { host_hash, source: source_index, sightings }.data())
}

/// Pay a listed witness its fee for one timely signed reading (any result),
/// to its operator's collateral account. Anyone may submit it.
pub fn pay_witness(
    k: &MarketKeys,
    submitter: &Pubkey,
    address: [u8; 20],
    operator: &Pubkey,
    result: u8,
    sighting: predicant::state::Sighting,
    source_index: u8,
) -> Instruction {
    ix(
        acc::PayWitness {
            submitter: *submitter,
            market: k.market,
            witness: pda::witness(&address),
            receipt: pda::witness_pay_receipt(&k.market, &address),
            collateral_mint: k.collateral_mint,
            escrow: pda::escrow(&k.market),
            operator_collateral: k.collateral_ata(operator),
            collateral_program: k.collateral_program,
            system_program: system_program::ID,
        }
        .to_account_metas(None),
        data::PayWitness { address, result, sighting, source: source_index }.data(),
    )
}

fn source_of(url: &str) -> (Pubkey, [u8; 32]) {
    let host = predicant::state::url_host(url).expect("https URL");
    (pda::web_source(&host), predicant::state::host_hash(&host))
}

/// After a final-result market settled YES, f + 1 of its witnesses show that
/// listed source `source_index` (one that supplied the evidence) no longer
/// shows what settled it. `signers` in sighting order.
pub fn report_retraction(
    reporter: &Pubkey,
    market: &Pubkey,
    url: &str,
    source_index: u8,
    sightings: Vec<predicant::state::Sighting>,
    signers: &[[u8; 20]],
) -> Instruction {
    let (source, host_hash) = source_of(url);
    let mut metas = acc::ReportRetraction {
        reporter: *reporter,
        market: *market,
        record: pda::web_proof(market),
        source,
        receipt: pda::retraction_receipt(market, source_index),
        system_program: system_program::ID,
    }
    .to_account_metas(None);
    witness_metas(&mut metas, signers);
    ix(metas, data::ReportRetraction { host_hash, source_index, sightings }.data())
}


/// Price markets: post n − f witness readings showing the token's daily
/// volume meets the minimum (before opening). `signers` in sighting order.
pub fn check_volume(market: &Pubkey, submitter: &Pubkey, source: u8, sightings: Vec<predicant::state::Sighting>, signers: &[[u8; 20]]) -> Instruction {
    let mut metas = acc::CheckVolume { submitter: *submitter, market: *market }.to_account_metas(None);
    witness_metas(&mut metas, signers);
    ix(metas, data::CheckVolume { source, sightings }.data())
}

/// Price markets: record a fresh verified Pyth reading as the opening price,
/// with n − f witness readings of the token's price that agree with it.
pub fn record_open_price(
    market: &Pubkey,
    submitter: &Pubkey,
    price_update: &Pubkey,
    source: u8,
    sightings: Vec<predicant::state::Sighting>,
    signers: &[[u8; 20]],
) -> Instruction {
    let mut metas = acc::RecordOpenPrice { submitter: *submitter, market: *market, price_update: *price_update }.to_account_metas(None);
    witness_metas(&mut metas, signers);
    ix(metas, data::RecordOpenPrice { source, sightings }.data())
}

/// The market's creator attaches 1–3 tags, once. The program lowercases them
/// and refuses anything `crate::normalize_tags` refuses. `payer` pays the tags
/// account's rent and may be the creator. Can follow `create_and_open` in the
/// same transaction.
pub fn tag_market<S: AsRef<str>>(payer: &Pubkey, creator: &Pubkey, market: &Pubkey, tags: &[S]) -> Instruction {
    ix(
        acc::TagMarket {
            payer: *payer,
            creator: *creator,
            market: *market,
            tags: pda::market_tags(market),
            system_program: system_program::ID,
        }
        .to_account_metas(None),
        data::TagMarket { tags: tags.iter().map(|t| t.as_ref().to_string()).collect() }.data(),
    )
}

/// Stop trading before close (`trading_end_ts`, created < it <= close; 0 = at
/// close). The creator signs, and only before the market opens, so it goes
/// between `create_market` and `open_market` (e.g. `ixs.insert(1, …)` after
/// `create_and_open`).
pub fn set_trading_end(creator: &Pubkey, market: &Pubkey, trading_end_ts: i64) -> Instruction {
    ix(
        acc::SetTradingEnd { creator: *creator, market: *market }.to_account_metas(None),
        data::SetTradingEnd { trading_end_ts }.data(),
    )
}
