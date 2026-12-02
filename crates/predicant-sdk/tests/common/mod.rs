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
}

impl H {
    pub fn new() -> H {
        let mut svm = LiteSVM::new();
        let path = format!("{}/../deploy/predicant.so", env!("CARGO_TARGET_TMPDIR"));
        let bytes = std::fs::read(&path).expect("run `anchor build` first");
        svm.add_program(PROGRAM_ID, &bytes).unwrap();
        let mint_authority = Keypair::new();
        svm.airdrop(&mint_authority.pubkey(), 100 * SOL).unwrap();
        let mut h = H { svm, mint_authority, usdc: Pubkey::default() };
        h.set_time(NOW);
        h.warp(1_000);
        h.usdc = h.create_mint(6);
        h
    }

    pub fn set_time(&mut self, ts: i64) {
        let mut clock: Clock = self.svm.get_sysvar();
        clock.unix_timestamp = ts;
        self.svm.set_sysvar(&clock);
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
