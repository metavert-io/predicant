//! Check a claim transaction someone else built (a gateway) before signing
//! it: only the expected instructions, for the badge and wallet asked for,
//! paid by that wallet. The web app has the same check in TypeScript
//! (web/src/lib/badges.ts).

use anchor_lang::prelude::Pubkey;
use anchor_lang::Discriminator;

use crate::voucher::ED25519_PROGRAM;

pub const COMPUTE_BUDGET: Pubkey = anchor_lang::pubkey!("ComputeBudget111111111111111111111111111111");
/// The most a claim may bid per compute unit (micro-lamports).
pub const MAX_CU_PRICE: u64 = 100_000;
pub const MAX_CU_LIMIT: u32 = 1_400_000;

/// A decoded legacy transaction: its signature count and message.
#[derive(Debug)]
pub struct Decoded {
    pub num_signatures: usize,
    pub message: Vec<u8>,
    pub num_required_signatures: u8,
    pub keys: Vec<Pubkey>,
    pub instructions: Vec<(Pubkey, Vec<u8>, Vec<u8>)>,
}

fn short_vec(b: &[u8], at: &mut usize) -> Option<usize> {
    let mut v = 0usize;
    for i in 0..3 {
        let x = *b.get(*at)? as usize;
        *at += 1;
        v |= (x & 0x7f) << (7 * i);
        if x & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

fn take<'a>(b: &'a [u8], at: &mut usize, n: usize) -> Option<&'a [u8]> {
    let s = b.get(*at..at.checked_add(n)?)?;
    *at += n;
    Some(s)
}

/// Decode wire bytes (signatures + legacy message). Versioned messages are refused.
pub fn decode(wire: &[u8]) -> Result<Decoded, String> {
    let bad = || "not a transaction this app can read".to_string();
    let mut at = 0;
    let n = short_vec(wire, &mut at).ok_or_else(bad)?;
    take(wire, &mut at, n * 64).ok_or_else(bad)?;
    let message = wire[at..].to_vec();
    let m = &message;
    let mut i = 0;
    let header = take(m, &mut i, 3).ok_or_else(bad)?;
    if header[0] & 0x80 != 0 {
        return Err("versioned transactions aren't expected here".into());
    }
    let nk = short_vec(m, &mut i).ok_or_else(bad)?;
    let mut keys = Vec::with_capacity(nk);
    for _ in 0..nk {
        keys.push(Pubkey::new_from_array(take(m, &mut i, 32).ok_or_else(bad)?.try_into().unwrap()));
    }
    take(m, &mut i, 32).ok_or_else(bad)?; // blockhash
    let ni = short_vec(m, &mut i).ok_or_else(bad)?;
    let mut instructions = vec![];
    for _ in 0..ni {
        let p = *take(m, &mut i, 1).ok_or_else(bad)?.first().unwrap() as usize;
        let na = short_vec(m, &mut i).ok_or_else(bad)?;
        let accts = take(m, &mut i, na).ok_or_else(bad)?.to_vec();
        let nd = short_vec(m, &mut i).ok_or_else(bad)?;
        let data = take(m, &mut i, nd).ok_or_else(bad)?.to_vec();
        let program = *keys.get(p).ok_or_else(bad)?;
        if accts.iter().any(|a| *a as usize >= keys.len()) {
            return Err(bad());
        }
        instructions.push((program, accts, data));
    }
    if i != m.len() {
        return Err(bad());
    }
    Ok(Decoded { num_signatures: n, num_required_signatures: header[0], keys, instructions, message })
}

/// Refuse anything but: compute-budget limit/price (capped), at most one
/// ed25519 check (attested claims only), the wallet's own badge ATA creation,
/// and exactly one badges-program claim for `badge`/`tier` by `owner`, who
/// alone signs and pays.
pub fn check_claim(wire: &[u8], owner: &Pubkey, badge: u8, tier: u8) -> Result<Decoded, String> {
    let d = decode(wire)?;
    if d.num_required_signatures != 1 || d.num_signatures != 1 {
        return Err("the transaction asks for more signers than your wallet".into());
    }
    if d.keys.first() != Some(owner) {
        return Err("the fee payer isn't your wallet".into());
    }
    let mut claims = 0;
    let mut ed = 0;
    let mut attested = false;
    for (program, accts, data) in &d.instructions {
        let acct = |i: usize| accts.get(i).map(|a| d.keys[*a as usize]);
        if *program == COMPUTE_BUDGET {
            match data.first() {
                Some(2) if data.len() == 5 => {
                    let units = u32::from_le_bytes(data[1..5].try_into().unwrap());
                    if units > MAX_CU_LIMIT {
                        return Err("the compute limit is too high".into());
                    }
                }
                Some(3) if data.len() == 9 => {
                    if u64::from_le_bytes(data[1..9].try_into().unwrap()) > MAX_CU_PRICE {
                        return Err("the priority fee is too high".into());
                    }
                }
                _ => return Err("an unexpected compute-budget instruction".into()),
            }
        } else if *program == ED25519_PROGRAM {
            ed += 1;
        } else if *program == anchor_spl::associated_token::ID {
            // Create (0 or empty) / create idempotent (1) of the wallet's own badge account.
            let mint = crate::client::mint(badge, tier, owner);
            let ok = matches!(data.first(), None | Some(0) | Some(1)) && acct(0) == Some(*owner) && acct(2) == Some(*owner) && acct(3) == Some(mint);
            if !ok {
                return Err("an unexpected token-account instruction".into());
            }
        } else if *program == crate::ID {
            claims += 1;
            let disc = data.get(..8).ok_or("a malformed claim")?;
            if disc == crate::instruction::ClaimAttested::DISCRIMINATOR {
                attested = true;
            } else if disc != crate::instruction::ClaimOnchain::DISCRIMINATOR {
                return Err("a badge instruction that isn't a claim".into());
            }
            if data.get(8) != Some(&badge) || data.get(9) != Some(&tier) {
                return Err("the claim is for a different badge".into());
            }
            if acct(0) != Some(*owner) {
                return Err("the claim is for a different wallet".into());
            }
        } else {
            return Err(format!("an unexpected instruction for program {program}"));
        }
    }
    if claims != 1 {
        return Err("the transaction must hold exactly one claim".into());
    }
    if ed > usize::from(attested) {
        return Err("an unexpected signature check".into());
    }
    if attested && ed != 1 {
        return Err("the voucher's signature check is missing".into());
    }
    Ok(d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{catalog, client};
    use anchor_lang::solana_program::instruction::Instruction;

    // A legacy message, serialized by hand (no solana-message dependency here).
    fn wire(ixs: &[Instruction], payer: &Pubkey) -> Vec<u8> {
        let mut signers = vec![*payer];
        let mut ro_unsigned: Vec<Pubkey> = vec![];
        let mut w_unsigned: Vec<Pubkey> = vec![];
        for ix in ixs {
            for a in &ix.accounts {
                if a.is_signer && !signers.contains(&a.pubkey) {
                    signers.push(a.pubkey);
                }
            }
        }
        for ix in ixs {
            for a in &ix.accounts {
                if signers.contains(&a.pubkey) {
                    continue;
                }
                if a.is_writable {
                    ro_unsigned.retain(|k| *k != a.pubkey);
                    if !w_unsigned.contains(&a.pubkey) {
                        w_unsigned.push(a.pubkey);
                    }
                } else if !w_unsigned.contains(&a.pubkey) && !ro_unsigned.contains(&a.pubkey) {
                    ro_unsigned.push(a.pubkey);
                }
            }
            if !signers.contains(&ix.program_id) && !w_unsigned.contains(&ix.program_id) && !ro_unsigned.contains(&ix.program_id) {
                ro_unsigned.push(ix.program_id);
            }
        }
        let keys: Vec<Pubkey> = signers.iter().chain(w_unsigned.iter()).chain(ro_unsigned.iter()).copied().collect();
        let idx = |k: &Pubkey| keys.iter().position(|x| x == k).unwrap() as u8;
        let mut m = vec![signers.len() as u8, 0, ro_unsigned.len() as u8, keys.len() as u8];
        for k in &keys {
            m.extend_from_slice(k.as_ref());
        }
        m.extend_from_slice(&[0u8; 32]);
        m.push(ixs.len() as u8);
        for ix in ixs {
            m.push(idx(&ix.program_id));
            m.push(ix.accounts.len() as u8);
            for a in &ix.accounts {
                m.push(idx(&a.pubkey));
            }
            assert!(ix.data.len() < 128);
            m.push(ix.data.len() as u8);
            m.extend_from_slice(&ix.data);
        }
        let mut w = vec![signers.len() as u8];
        w.extend(std::iter::repeat_n(0u8, 64 * signers.len()));
        w.extend(m);
        w
    }

    fn limit(units: u32) -> Instruction {
        let mut d = vec![2u8];
        d.extend_from_slice(&units.to_le_bytes());
        Instruction { program_id: COMPUTE_BUDGET, accounts: vec![], data: d }
    }

    #[test]
    fn accepts_a_plain_claim_and_refuses_tampering() {
        let me = Pubkey::new_unique();
        let other = Pubkey::new_unique();
        let market = Pubkey::new_unique();
        let good = [limit(300_000), client::claim_onchain(&me, catalog::MARKET_MAKER, &[market])];
        assert!(check_claim(&wire(&good, &me), &me, catalog::MARKET_MAKER, 0).is_ok());
        // Another badge, another wallet, another payer.
        assert!(check_claim(&wire(&good, &me), &me, catalog::CALLED_IT, 0).is_err());
        assert!(check_claim(&wire(&good, &me), &other, catalog::MARKET_MAKER, 0).is_err());
        let theirs = [limit(300_000), client::claim_onchain(&other, catalog::MARKET_MAKER, &[market])];
        assert!(check_claim(&wire(&theirs, &me), &me, catalog::MARKET_MAKER, 0).is_err());
        // A transfer slipped in.
        let mut t = good.to_vec();
        let mut data = vec![2, 0, 0, 0];
        data.extend_from_slice(&1_000_000_000u64.to_le_bytes());
        t.push(Instruction {
            program_id: anchor_lang::system_program::ID,
            accounts: vec![
                anchor_lang::solana_program::instruction::AccountMeta::new(me, true),
                anchor_lang::solana_program::instruction::AccountMeta::new(other, false),
            ],
            data,
        });
        assert!(check_claim(&wire(&t, &me), &me, catalog::MARKET_MAKER, 0).unwrap_err().contains("unexpected instruction"));
        // A priority fee that would drain the wallet.
        let mut p = good.to_vec();
        let mut d = vec![3u8];
        d.extend_from_slice(&u64::MAX.to_le_bytes());
        p.insert(0, Instruction { program_id: COMPUTE_BUDGET, accounts: vec![], data: d });
        assert!(check_claim(&wire(&p, &me), &me, catalog::MARKET_MAKER, 0).is_err());
        // Two claims, or an ed25519 check with an on-chain claim.
        let two = [client::claim_onchain(&me, catalog::MARKET_MAKER, &[market]), client::claim_onchain(&me, catalog::WITNESS, &[market])];
        assert!(check_claim(&wire(&two, &me), &me, catalog::MARKET_MAKER, 0).is_err());
        let ed = [client::ed25519_instruction(&other, &[0; 64], b"x"), client::claim_onchain(&me, catalog::MARKET_MAKER, &[market])];
        assert!(check_claim(&wire(&ed, &me), &me, catalog::MARKET_MAKER, 0).is_err());
    }

    #[test]
    fn decode_refuses_junk() {
        assert!(decode(&[]).is_err());
        assert!(decode(&[1, 0, 0]).is_err());
        let me = Pubkey::new_unique();
        let mut w = wire(&[limit(1)], &me);
        w.push(0);
        assert!(decode(&w).is_err(), "trailing bytes");
    }
}
