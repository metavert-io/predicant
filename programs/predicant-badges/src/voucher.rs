//! Attested badges: the voucher the attester signs, the evidence it commits
//! to, and the ed25519 precompile instruction that carries the signature.
//!
//! The program never verifies ed25519 itself. The runtime's ed25519 precompile
//! does, in an instruction placed just before the claim; the claim reads that
//! instruction back through the instructions sysvar and checks it signs
//! exactly this voucher with the configured attester key.

use anchor_lang::prelude::Pubkey;

pub const DOMAIN: &[u8] = b"predicant-badge-voucher-v1";
pub const EVIDENCE_DOMAIN: &[u8] = b"predicant-badge-evidence-v1";

/// Solana's ed25519 signature-verification precompile.
pub const ED25519_PROGRAM: Pubkey = anchor_lang::pubkey!("Ed25519SigVerify111111111111111111111111111");

/// The longest a voucher may be valid for, from the moment it is used.
pub const MAX_VOUCHER_SECS: i64 = 3_600;

/// The exact bytes the attester signs: domain, this program's id (so a
/// voucher can't be used by another deployment), badge, tier, wallet, the
/// evidence hash and the expiry (unix seconds).
pub fn message(program: &Pubkey, badge: u8, tier: u8, wallet: &Pubkey, evidence: &[u8; 32], expiry: i64) -> Vec<u8> {
    let mut m = Vec::with_capacity(DOMAIN.len() + 32 + 2 + 32 + 32 + 8);
    m.extend_from_slice(DOMAIN);
    m.extend_from_slice(program.as_ref());
    m.push(badge);
    m.push(tier);
    m.extend_from_slice(wallet.as_ref());
    m.extend_from_slice(evidence);
    m.extend_from_slice(&expiry.to_le_bytes());
    m
}

/// What a voucher's evidence hash commits to: the badge, the wallet and the
/// transaction signatures (base58, in the order the attester lists them) the
/// badge rests on. Anyone can recompute it from the signatures the gateway
/// publishes with the voucher and compare it with the claim's receipt.
pub fn evidence_hash(badge: u8, tier: u8, wallet: &Pubkey, signatures: &[String]) -> [u8; 32] {
    let mut parts: Vec<&[u8]> = vec![EVIDENCE_DOMAIN, std::slice::from_ref(&badge), std::slice::from_ref(&tier), wallet.as_ref()];
    for s in signatures {
        parts.push(s.as_bytes());
        parts.push(b"\n");
    }
    solana_sha256_hasher::hashv(&parts).to_bytes()
}

// Layout of the precompile's data for one signature, everything in this same
// instruction (the offsets' instruction indexes are u16::MAX).
const HEADER: usize = 2;
const OFFSETS: usize = 14;
const PUBKEY_AT: usize = HEADER + OFFSETS;
const SIG_AT: usize = PUBKEY_AT + 32;
const MSG_AT: usize = SIG_AT + 64;
const THIS_INSTRUCTION: u16 = u16::MAX;

/// The ed25519 precompile instruction data for one signature over `message`.
pub fn ed25519_data(pubkey: &[u8; 32], signature: &[u8; 64], message: &[u8]) -> Vec<u8> {
    let mut d = Vec::with_capacity(MSG_AT + message.len());
    d.push(1); // one signature
    d.push(0); // padding
    for v in [SIG_AT as u16, THIS_INSTRUCTION, PUBKEY_AT as u16, THIS_INSTRUCTION, MSG_AT as u16, message.len() as u16, THIS_INSTRUCTION] {
        d.extend_from_slice(&v.to_le_bytes());
    }
    d.extend_from_slice(pubkey);
    d.extend_from_slice(signature);
    d.extend_from_slice(message);
    d
}

/// From ed25519 precompile instruction data: the one public key and message it
/// verified. Refuses more than one signature and any offset that points into
/// another instruction (where a different, unverified payload could sit).
pub fn parse_ed25519(data: &[u8]) -> Option<([u8; 32], &[u8])> {
    if data.len() < HEADER + OFFSETS || data[0] != 1 {
        return None;
    }
    let u = |i: usize| u16::from_le_bytes([data[HEADER + 2 * i], data[HEADER + 2 * i + 1]]);
    let (sig_off, sig_ix, pk_off, pk_ix, msg_off, msg_len, msg_ix) = (u(0), u(1), u(2), u(3), u(4), u(5), u(6));
    if sig_ix != THIS_INSTRUCTION || pk_ix != THIS_INSTRUCTION || msg_ix != THIS_INSTRUCTION {
        return None;
    }
    let (sig_off, pk_off, msg_off, msg_len) = (sig_off as usize, pk_off as usize, msg_off as usize, msg_len as usize);
    if sig_off.checked_add(64)? > data.len() || pk_off.checked_add(32)? > data.len() || msg_off.checked_add(msg_len)? > data.len() {
        return None;
    }
    let pk: [u8; 32] = data[pk_off..pk_off + 32].try_into().ok()?;
    Some((pk, &data[msg_off..msg_off + msg_len]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_round_trips_and_foreign_offsets_are_refused() {
        let pk = [7u8; 32];
        let msg = message(&Pubkey::new_from_array([1; 32]), 4, 0, &Pubkey::new_from_array([2; 32]), &[3; 32], 99);
        let d = ed25519_data(&pk, &[9; 64], &msg);
        let (p, m) = parse_ed25519(&d).unwrap();
        assert_eq!(p, pk);
        assert_eq!(m, &msg[..]);
        // The message pointing at another instruction.
        let mut bad = d.clone();
        bad[HEADER + 12..HEADER + 14].copy_from_slice(&0u16.to_le_bytes());
        assert!(parse_ed25519(&bad).is_none());
        // Two signatures.
        let mut two = d.clone();
        two[0] = 2;
        assert!(parse_ed25519(&two).is_none());
        // Out of range.
        let mut oob = d;
        oob[HEADER + 10..HEADER + 12].copy_from_slice(&5000u16.to_le_bytes());
        assert!(parse_ed25519(&oob).is_none());
    }

    #[test]
    fn evidence_hash_depends_on_every_part() {
        let w = Pubkey::new_from_array([2; 32]);
        let a = evidence_hash(5, 1, &w, &["sigA".into(), "sigB".into()]);
        assert_ne!(a, evidence_hash(5, 2, &w, &["sigA".into(), "sigB".into()]));
        assert_ne!(a, evidence_hash(5, 1, &w, &["sigB".into(), "sigA".into()]));
        assert_ne!(a, evidence_hash(5, 1, &Pubkey::new_from_array([3; 32]), &["sigA".into(), "sigB".into()]));
        // No ambiguity from concatenation.
        assert_ne!(evidence_hash(5, 1, &w, &["ab".into(), "c".into()]), evidence_hash(5, 1, &w, &["a".into(), "bc".into()]));
    }
}
