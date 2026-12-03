//! LiteSVM harness: runs the compiled program with the real SPL Token,
//! Token-2022 and associated-token programs.
#![allow(dead_code)]

use anchor_lang::prelude::{AccountMeta, Clock, Pubkey};
use anchor_lang::solana_program::instruction::Instruction;
use anchor_lang::solana_program::system_program;
use litesvm::types::{FailedTransactionMetadata, TransactionMetadata};
use litesvm::LiteSVM;
use predicant::pyth::{encode_price_update, PriceReading, RECEIVER_PROGRAM};
use predicant_sdk::{decode_batch, decode_market, ix, pda, Batch, Market, PROGRAM_ID, TOKEN_PROGRAM};
use solana_account::Account;
use solana_keypair::Keypair;
use solana_message::{Message, VersionedMessage};
use solana_signer::Signer;
use solana_transaction::versioned::VersionedTransaction;

pub const NOW: i64 = 1_800_000_000;
pub const SOL: u64 = 1_000_000_000;
pub const USDC: u64 = 1_000_000;

pub type TxResult = Result<TransactionMetadata, FailedTransactionMetadata>;

pub struct H {
    pub svm: LiteSVM,
    pub mint_authority: Keypair,
    pub usdc: Pubkey,
    /// SOL/USD (10⁻⁸ USD) kept fresh at Pyth's sponsored account whenever the
    /// clock moves, so web markets can value their witnesses' stake at
    /// opening. None: leave the account alone.
    pub sol_usd: Option<i64>,
}

/// The SOL/USD price the harness keeps fresh by default: $150.
pub const SOL_USD_E8: i64 = 150 * 100_000_000;

impl H {
    pub fn new() -> H {
        let mut svm = LiteSVM::new();
        let path = format!("{}/../deploy/predicant.so", env!("CARGO_TARGET_TMPDIR"));
        let bytes = std::fs::read(&path).expect("run `anchor build` first");
        svm.add_program(PROGRAM_ID, &bytes).unwrap();
        let mint_authority = Keypair::new();
        svm.airdrop(&mint_authority.pubkey(), 100 * SOL).unwrap();
        let mut h = H { svm, mint_authority, usdc: Pubkey::default(), sol_usd: Some(SOL_USD_E8) };
        h.set_time(NOW);
        h.warp(1_000);
        h.usdc = h.create_mint(6);
        h
    }

    pub fn set_time(&mut self, ts: i64) {
        let mut clock: Clock = self.svm.get_sysvar();
        clock.unix_timestamp = ts;
        self.svm.set_sysvar(&clock);
        self.refresh_sol_usd();
    }

    /// Publish `sol_usd` at Pyth's SOL/USD account, as of now.
    pub fn refresh_sol_usd(&mut self) {
        if let Some(price) = self.sol_usd {
            let now = self.now();
            let feed_id = predicant_sdk::feeds::by_symbol("SOL/USD").unwrap().id();
            self.set_pyth(&ix::sol_usd_account(), PriceReading { feed_id, price, conf: (price / 2_000) as u64, expo: -8, publish_time: now, prev_publish_time: now - 1 });
        }
    }

    pub fn now(&self) -> i64 {
        let clock: Clock = self.svm.get_sysvar();
        clock.unix_timestamp
    }

    pub fn slot(&self) -> u64 {
        let clock: Clock = self.svm.get_sysvar();
        clock.slot
    }

    pub fn warp(&mut self, slots: u64) {
        let ts = self.now();
        let s = self.slot() + slots;
        self.svm.warp_to_slot(s);
        self.set_time(ts);
        self.svm.expire_blockhash();
    }

    pub fn send(&mut self, ixs: &[Instruction], payer: &Keypair, extra: &[&Keypair]) -> TxResult {
        let mut all = vec![ix::compute_limit(1_400_000)];
        all.extend_from_slice(ixs);
        let msg = Message::new_with_blockhash(&all, Some(&payer.pubkey()), &self.svm.latest_blockhash());
        let mut signers: Vec<&Keypair> = vec![payer];
        signers.extend_from_slice(extra);
        let tx = VersionedTransaction::try_new(VersionedMessage::Legacy(msg), &signers).unwrap();
        let r = self.svm.send_transaction(tx);
        self.svm.expire_blockhash();
        r
    }

    pub fn ok(&mut self, ixs: &[Instruction], payer: &Keypair, extra: &[&Keypair]) -> TransactionMetadata {
        match self.send(ixs, payer, extra) {
            Ok(m) => m,
            Err(e) => panic!("transaction failed: {:?}\nlogs:\n{}", e.err, e.meta.logs.join("\n")),
        }
    }

    pub fn fails_with(&mut self, ixs: &[Instruction], payer: &Keypair, extra: &[&Keypair], needle: &str) {
        match self.send(ixs, payer, extra) {
            Ok(_) => panic!("expected failure containing {needle:?}"),
            Err(e) => {
                let logs = e.meta.logs.join("\n");
                assert!(logs.contains(needle), "expected {needle:?} in logs:\n{logs}");
            }
        }
    }

    pub fn user(&mut self, usdc: u64) -> Keypair {
        let kp = Keypair::new();
        self.svm.airdrop(&kp.pubkey(), 10 * SOL).unwrap();
        let ata = pda::ata(&kp.pubkey(), &self.usdc, &TOKEN_PROGRAM);
        let auth = self.mint_authority.insecure_clone();
        let usdc_mint = self.usdc;
        let mut ixs = vec![ix::create_ata_idempotent(&auth.pubkey(), &kp.pubkey(), &usdc_mint, &TOKEN_PROGRAM)];
        if usdc > 0 {
            ixs.push(spl_mint_to(&usdc_mint, &ata, &auth.pubkey(), usdc));
        }
        self.ok(&ixs, &auth, &[]);
        kp
    }

    pub fn create_mint(&mut self, decimals: u8) -> Pubkey {
        let mint = Keypair::new();
        let auth = self.mint_authority.insecure_clone();
        let lamports = self.svm.minimum_balance_for_rent_exemption(82);
        let create = system_create_account(&auth.pubkey(), &mint.pubkey(), lamports, 82, &TOKEN_PROGRAM);
        let mut data = vec![20u8, decimals];
        data.extend_from_slice(auth.pubkey().as_ref());
        data.push(0);
        let init = Instruction {
            program_id: TOKEN_PROGRAM,
            accounts: vec![AccountMeta::new(mint.pubkey(), false)],
            data,
        };
        self.ok(&[create, init], &auth, &[&mint]);
        mint.pubkey()
    }

    pub fn token_balance(&self, account: &Pubkey) -> u64 {
        match self.svm.get_account(account) {
            Some(a) if a.data.len() >= 72 => u64::from_le_bytes(a.data[64..72].try_into().unwrap()),
            _ => 0,
        }
    }

    pub fn usdc_of(&self, owner: &Pubkey) -> u64 {
        self.token_balance(&pda::ata(owner, &self.usdc, &TOKEN_PROGRAM))
    }

    pub fn supply(&self, mint: &Pubkey) -> u64 {
        let a = self.svm.get_account(mint).unwrap();
        u64::from_le_bytes(a.data[36..44].try_into().unwrap())
    }

    pub fn market(&self, key: &Pubkey) -> Market {
        decode_market(&self.svm.get_account(key).unwrap().data).unwrap()
    }

    pub fn batch(&self, market: &Pubkey, id: u64) -> Batch {
        decode_batch(&self.svm.get_account(&pda::batch(market, id)).unwrap().data).unwrap()
    }

    /// Write a fully verified Pyth PriceUpdateV2 account owned by the receiver program.
    pub fn set_pyth(&mut self, key: &Pubkey, reading: PriceReading) {
        let data = encode_price_update(&Pubkey::new_unique(), &reading, self.slot());
        let lamports = self.svm.minimum_balance_for_rent_exemption(data.len());
        self.svm
            .set_account(*key, Account { lamports, data, owner: RECEIVER_PROGRAM, executable: false, rent_epoch: 0 })
            .unwrap();
    }
}

pub fn system_create_account(from: &Pubkey, to: &Pubkey, lamports: u64, space: u64, owner: &Pubkey) -> Instruction {
    let mut data = vec![0u8, 0, 0, 0];
    data.extend_from_slice(&lamports.to_le_bytes());
    data.extend_from_slice(&space.to_le_bytes());
    data.extend_from_slice(owner.as_ref());
    Instruction {
        program_id: system_program::ID,
        accounts: vec![AccountMeta::new(*from, true), AccountMeta::new(*to, true)],
        data,
    }
}

pub fn spl_mint_to(mint: &Pubkey, to: &Pubkey, authority: &Pubkey, amount: u64) -> Instruction {
    let mut data = vec![7u8];
    data.extend_from_slice(&amount.to_le_bytes());
    Instruction {
        program_id: TOKEN_PROGRAM,
        accounts: vec![
            AccountMeta::new(*mint, false),
            AccountMeta::new(*to, false),
            AccountMeta::new_readonly(*authority, true),
        ],
        data,
    }
}

// ---------------------------------------------------------------- price markets

/// The witness price-market tests list (registered on first use).
pub fn price_witness_key() -> k256::ecdsa::SigningKey {
    k256::ecdsa::SigningKey::from_slice(&[201u8; 32]).unwrap()
}

pub fn price_witness_addr() -> [u8; 20] {
    predicant_sdk::witness::address_of(price_witness_key().verifying_key())
}

/// A price rule on SOL/USD (wrapped SOL), listing the test witness.
pub fn sol_price_rule(test: predicant_sdk::PriceTest) -> predicant_sdk::Rule {
    let f = predicant_sdk::feeds::by_symbol("SOL/USD").unwrap();
    predicant_sdk::Rule::PythPrice {
        feed_id: f.id(),
        expo: -8,
        mint: f.mint(),
        test,
        max_conf_bps: 100,
        max_delay_secs: 120,
        witnesses: vec![price_witness_addr()],
        threshold: 1,
    }
}

/// A price as the source prints it ("72.12000000" for 7_212_000_000 at expo −8).
pub fn price_text(price_e8: i64) -> String {
    format!("{}.{:08}", price_e8 / 100_000_000, price_e8 % 100_000_000)
}

/// The test witness's signed reading of the program's fixed source for `mint`.
pub fn price_sighting(mint: &Pubkey, volume: bool, fetched_at: i64, extracted: &str, result: u8) -> predicant_sdk::Sighting {
    use predicant::instructions::price as p;
    let check = if volume { p::volume_check(mint, 0) } else { p::price_check(mint, 0) };
    let st = predicant_sdk::WebStatement {
        version: 2,
        url: p::market_data_url(mint, 0),
        check,
        fetched_at,
        http_status: 200,
        content_sha256: [9; 32],
        extracted: extracted.into(),
        result,
    };
    predicant_sdk::Sighting {
        fetched_at,
        http_status: 200,
        content_sha256: st.content_sha256,
        extracted: extracted.into(),
        signature: predicant_sdk::witness::sign_statement(&price_witness_key(), &st),
    }
}

impl H {
    /// Register the price-market test witness if it isn't yet.
    pub fn ensure_price_witness(&mut self) {
        let addr = price_witness_addr();
        if self.svm.get_account(&pda::witness(&addr)).is_some() {
            return;
        }
        let operator = self.user(0);
        let proof = predicant_sdk::witness::registration_proof(&price_witness_key(), &operator.pubkey());
        self.ok(&[ix::register_witness(&operator.pubkey(), addr, proof, "Price witness", "https://w.example/attest", 500_000_000, 0)], &operator, &[]);
    }

    /// Create a market and open it. Price markets go through the volume check
    /// and the opening price first (at `open_price`, SOL/USD by default).
    pub fn open_market(&mut self, creator: &Keypair, spec: &predicant_sdk::EventSpec, p: &predicant_sdk::MarketParams, open_price: i64) -> ix::MarketKeys {
        self.open_market_with(creator, spec, p, open_price, None)
    }

    /// `open_market`, with the creator's early end of trading set in the create step.
    pub fn open_market_with(
        &mut self,
        creator: &Keypair,
        spec: &predicant_sdk::EventSpec,
        p: &predicant_sdk::MarketParams,
        open_price: i64,
        trading_end_ts: Option<i64>,
    ) -> ix::MarketKeys {
        let usdc = self.usdc;
        let (market, mut ixs) = ix::create_and_open(&creator.pubkey(), spec, p, &usdc, &TOKEN_PROGRAM);
        if let Some(t) = trading_end_ts {
            ixs.insert(1, ix::set_trading_end(&creator.pubkey(), &market, t));
        }
        if let predicant_sdk::Rule::PythPrice { mint, feed_id, .. } = &spec.rule {
            let mint = *mint;
            let feed_id = *feed_id;
            let n = if trading_end_ts.is_some() { 2 } else { 1 };
            self.ok(&ixs[..n], creator, &[]);
            self.ensure_price_witness();
            let now = self.now();
            let w = [price_witness_addr()];
            let vol = price_sighting(&mint, true, now - 10, "294010286.63858014", predicant_sdk::web_result::HOLDS);
            self.ok(&[ix::check_volume(&market, &creator.pubkey(), 0, vec![vol], &w)], creator, &[]);
            let feed_account = Pubkey::new_unique();
            self.set_pyth(&feed_account, PriceReading { feed_id, price: open_price, conf: 1_000_000, expo: -8, publish_time: now - 5, prev_publish_time: now - 6 });
            let px = price_sighting(&mint, false, now - 20, &price_text(open_price), predicant_sdk::web_result::HOLDS);
            self.ok(&[ix::record_open_price(&market, &creator.pubkey(), &feed_account, 0, vec![px], &w)], creator, &[]);
            self.ok(&ixs[n..], creator, &[]);
        } else {
            self.ok(&ixs, creator, &[]);
        }
        let m = self.market(&market);
        ix::MarketKeys::from_market(market, &m)
    }
}
