//! Witness keys, signatures and the deterministic checks a witness applies.
//! The same code runs in the witness service, the CLI and the tests, so what a
//! witness signs is exactly what the program verifies.

use k256::ecdsa::{RecoveryId, Signature, SigningKey, VerifyingKey};
use sha3::{Digest, Keccak256};

use crate::WebStatement;

pub fn keccak(parts: &[&[u8]]) -> [u8; 32] {
    let mut h = Keccak256::new();
    for p in parts {
        h.update(p);
    }
    h.finalize().into()
}

/// Ethereum-style address of a secp256k1 public key.
pub fn address_of(key: &VerifyingKey) -> [u8; 20] {
    let point = key.to_encoded_point(false);
    let h = keccak(&[&point.as_bytes()[1..]]);
    let mut a = [0u8; 20];
    a.copy_from_slice(&h[12..]);
    a
}

pub fn address_hex(a: &[u8; 20]) -> String {
    format!("0x{}", hex::encode(a))
}

pub fn parse_address(s: &str) -> Result<[u8; 20], String> {
    let raw = hex::decode(s.trim().trim_start_matches("0x")).map_err(|e| format!("address hex: {e}"))?;
    raw.try_into().map_err(|_| "an address is 20 bytes (40 hex characters)".to_string())
}

/// Sign a 32-byte digest: r ‖ s ‖ v with low s and v ∈ {27, 28}.
pub fn sign_digest(key: &SigningKey, digest: &[u8; 32]) -> [u8; 65] {
    let (sig, recid): (Signature, RecoveryId) = key.sign_prehash_recoverable(digest).expect("sign");
    let (sig, recid) = match sig.normalize_s() {
        Some(low) => (low, RecoveryId::new(!recid.is_y_odd(), recid.is_x_reduced())),
        None => (sig, recid),
    };
    let mut out = [0u8; 65];
    out[..64].copy_from_slice(&sig.to_bytes());
    out[64] = 27 + recid.to_byte();
    out
}

pub fn statement_digest(s: &WebStatement) -> [u8; 32] {
    let bytes = anchor_lang::prelude::borsh::to_vec(s).expect("serialize");
    keccak(&[WebStatement::DOMAIN, &bytes])
}

pub fn sign_statement(key: &SigningKey, s: &WebStatement) -> [u8; 65] {
    sign_digest(key, &statement_digest(s))
}

/// Proof that the key's holder authorises `operator` to register it.
pub fn registration_proof(key: &SigningKey, operator: &anchor_lang::prelude::Pubkey) -> [u8; 65] {
    sign_digest(key, &keccak(&[predicant::state::Witness::REGISTER_DOMAIN, operator.as_ref()]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signatures_recover_to_the_address() {
        let key = SigningKey::from_slice(&[7u8; 32]).unwrap();
        let addr = address_of(key.verifying_key());
        let d = keccak(&[b"hello"]);
        let sig = sign_digest(&key, &d);
        let recid = RecoveryId::from_byte(sig[64] - 27).unwrap();
        let rec = VerifyingKey::recover_from_prehash(&d, &Signature::from_slice(&sig[..64]).unwrap(), recid).unwrap();
        assert_eq!(address_of(&rec), addr);
    }
}

/// The address that signed `digest` (r ‖ s ‖ v, v ∈ {0, 1, 27, 28}), with the
/// same rules as the program: low s only.
pub fn recover(digest: &[u8; 32], sig: &[u8; 65]) -> Option<[u8; 20]> {
    let signature = Signature::from_slice(&sig[..64]).ok()?;
    if signature.normalize_s().is_some() {
        return None; // high s
    }
    let v = match sig[64] {
        0 | 27 => 0,
        1 | 28 => 1,
        _ => return None,
    };
    let key = VerifyingKey::recover_from_prehash(digest, &signature, RecoveryId::from_byte(v)?).ok()?;
    Some(address_of(&key))
}
