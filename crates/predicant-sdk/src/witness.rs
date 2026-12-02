//! Witness keys, signatures and the deterministic checks a witness applies.
//! The same code runs in the witness service, the CLI and the tests, so what a
//! witness signs is exactly what the program verifies.

use k256::ecdsa::{RecoveryId, Signature, SigningKey, VerifyingKey};
use sha3::{Digest, Keccak256};

use crate::{Cmp, WebCheck, WebStatement};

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

/// Outcome of applying a check to a response body: (holds, extracted value).
pub fn evaluate(check: &WebCheck, body: &[u8]) -> (bool, String) {
    match check {
        WebCheck::TextContains { text } => {
            let found = std::str::from_utf8(body).map(|b| b.contains(text.as_str())).unwrap_or(false);
            (found, if found { text.clone() } else { String::new() })
        }
        WebCheck::JsonEquals { pointer, value } => {
            let (Ok(doc), Ok(want)) = (serde_json::from_slice::<serde_json::Value>(body), serde_json::from_str::<serde_json::Value>(value)) else {
                return (false, String::new());
            };
            match doc.pointer(pointer) {
                Some(found) => (found == &want, truncate(&found.to_string())),
                None => (false, String::new()),
            }
        }
        WebCheck::JsonNumber { pointer, cmp, value, decimals } => {
            let Ok(doc) = serde_json::from_slice::<serde_json::Value>(body) else { return (false, String::new()) };
            let Some(found) = doc.pointer(pointer) else { return (false, String::new()) };
            // Numbers or numeric strings, read exactly as fixed-point (no floats).
            let text = match found {
                serde_json::Value::Number(n) => n.to_string(),
                serde_json::Value::String(s) => s.trim().to_string(),
                _ => return (false, truncate(&found.to_string())),
            };
            match fixed_point(&text, *decimals) {
                Some(v) => (cmp_holds(*cmp, v, *value as i128), truncate(&text)),
                None => (false, truncate(&text)),
            }
        }
    }
}

fn cmp_holds(c: Cmp, a: i128, b: i128) -> bool {
    match c {
        Cmp::Gte => a >= b,
        Cmp::Gt => a > b,
        Cmp::Lte => a <= b,
        Cmp::Lt => a < b,
        Cmp::Eq => a == b,
        Cmp::Ne => a != b,
    }
}

/// "12.5" with 2 decimals → 1250. Refuses exponents and more digits than `decimals`.
pub fn fixed_point(s: &str, decimals: u8) -> Option<i128> {
    let (neg, digits) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    if digits.is_empty() || digits.contains(['e', 'E', '+']) {
        return None;
    }
    let (int, frac) = digits.split_once('.').unwrap_or((digits, ""));
    if int.is_empty() || !int.bytes().all(|b| b.is_ascii_digit()) || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let frac = frac.trim_end_matches('0');
    if frac.len() > decimals as usize {
        return None;
    }
    let mut v: i128 = int.parse().ok()?;
    for _ in 0..decimals {
        v = v.checked_mul(10)?;
    }
    let mut f: i128 = if frac.is_empty() { 0 } else { frac.parse().ok()? };
    for _ in frac.len()..decimals as usize {
        f = f.checked_mul(10)?;
    }
    let v = v.checked_add(f)?;
    Some(if neg { -v } else { v })
}

fn truncate(s: &str) -> String {
    s.chars().take(96).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_checks_are_exact() {
        let body = br#"{"status":"announced","winners":[{"team":"A","score":"12.50"}],"count":3}"#;
        let eq = WebCheck::JsonEquals { pointer: "/status".into(), value: "\"announced\"".into() };
        assert_eq!(evaluate(&eq, body), (true, "\"announced\"".into()));
        let wrong = WebCheck::JsonEquals { pointer: "/status".into(), value: "\"pending\"".into() };
        assert!(!evaluate(&wrong, body).0);
        let n = WebCheck::JsonNumber { pointer: "/winners/0/score".into(), cmp: Cmp::Gte, value: 1250, decimals: 2 };
        assert!(evaluate(&n, body).0);
        let c = WebCheck::JsonNumber { pointer: "/count".into(), cmp: Cmp::Gt, value: 3, decimals: 0 };
        assert!(!evaluate(&c, body).0);
        let e = WebCheck::JsonNumber { pointer: "/count".into(), cmp: Cmp::Eq, value: 3, decimals: 0 };
        assert!(evaluate(&e, body).0);
        let ne = WebCheck::JsonNumber { pointer: "/winners/0/score".into(), cmp: Cmp::Ne, value: 1250, decimals: 2 };
        assert!(!evaluate(&ne, body).0);
        assert_eq!(fixed_point("1e3", 0), None);
        assert_eq!(fixed_point("-0.5", 1), Some(-5));
        assert_eq!(fixed_point("1.234", 2), None);
        let text = WebCheck::TextContains { text: "Winners".into() };
        assert!(!evaluate(&text, body).0, "text checks are case-sensitive");
    }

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
