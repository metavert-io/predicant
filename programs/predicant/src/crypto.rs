//! Witness signatures: secp256k1 ECDSA over a keccak-256 digest, the signer
//! identified by its Ethereum-style 20-byte address (any Ethereum tool or HSM
//! can hold a witness key). Verified with Solana's secp256k1_recover syscall.

use anchor_lang::prelude::*;

use crate::errors::PredicantError;

/// secp256k1 group order n, big-endian, and n / 2 (signatures with s > n/2 are refused).
const HALF_N: [u8; 32] = [
    0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0x5d, 0x57, 0x6e, 0x73, 0x57, 0xa4, 0x50, 0x1d, 0xdf, 0xe9, 0x2f, 0x46, 0x68, 0x1b, 0x20, 0xa0,
];

pub fn keccak(parts: &[&[u8]]) -> [u8; 32] {
    solana_keccak_hasher::hashv(parts).to_bytes()
}

/// Address of the key that produced `sig` (r ‖ s ‖ v, v ∈ {0, 1, 27, 28}) over `digest`.
pub fn recover_address(digest: &[u8; 32], sig: &[u8; 65]) -> Result<[u8; 20]> {
    let v = match sig[64] {
        0 | 27 => 0u8,
        1 | 28 => 1u8,
        _ => return err!(PredicantError::BadSignature),
    };
    // Refuse malleable signatures (high s): one key, one valid signature per message.
    require!(sig[32..64] <= HALF_N[..], PredicantError::BadSignature);
    let pk = solana_secp256k1_recover::secp256k1_recover(digest, v, &sig[..64])
        .map_err(|_| error!(PredicantError::BadSignature))?;
    let h = keccak(&[&pk.to_bytes()]);
    let mut addr = [0u8; 20];
    addr.copy_from_slice(&h[12..]);
    Ok(addr)
}
