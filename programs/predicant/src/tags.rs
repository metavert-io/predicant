//! Market tags: short, case-insensitive words a market's creator attaches once
//! (`nba`, `playoffs`, `sol-price`). Pure functions, shared with clients so a
//! wallet, the CLI and the web app normalize exactly as the program does.
//!
//! A tag is ASCII. A–Z become a–z; what is left must be `[a-z0-9-]`, 1–24
//! bytes, with no hyphen at either end and no two hyphens in a row. A market
//! takes 1–3 distinct tags.

/// The most tags a market can carry.
pub const MAX_TAGS: usize = 3;
/// The longest tag, in bytes (= characters: tags are ASCII).
pub const MAX_TAG_LEN: usize = 24;

/// Why a list of tags was refused. Each maps to one program error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TagError {
    /// Fewer than 1 or more than `MAX_TAGS` tags.
    Count,
    /// A tag is empty or longer than `MAX_TAG_LEN` bytes.
    Length,
    /// A tag has a character outside A–Z, a–z, 0–9 and `-`.
    Character,
    /// A tag starts or ends with a hyphen, or has two in a row.
    Hyphen,
    /// Two tags are the same after lowercasing.
    Duplicate,
}

impl TagError {
    /// A short stable code (`count`, `length`, `character`, `hyphen`,
    /// `duplicate`) for clients and the cross-language test vectors.
    pub fn code(self) -> &'static str {
        match self {
            TagError::Count => "count",
            TagError::Length => "length",
            TagError::Character => "character",
            TagError::Hyphen => "hyphen",
            TagError::Duplicate => "duplicate",
        }
    }
}

/// Normalize one tag: lowercase A–Z, then check it. Nothing is trimmed.
pub fn normalize_tag(raw: &str) -> Result<String, TagError> {
    let b = raw.as_bytes();
    if b.is_empty() || b.len() > MAX_TAG_LEN {
        return Err(TagError::Length);
    }
    let mut out = Vec::with_capacity(b.len());
    for &c in b {
        let c = c.to_ascii_lowercase();
        if !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-') {
            return Err(TagError::Character);
        }
        if c == b'-' && out.last() == Some(&b'-') {
            return Err(TagError::Hyphen);
        }
        out.push(c);
    }
    if out[0] == b'-' || out[out.len() - 1] == b'-' {
        return Err(TagError::Hyphen);
    }
    // Only ASCII bytes were pushed.
    Ok(String::from_utf8(out).unwrap_or_default())
}

/// Normalize a market's tags (1–3, distinct after lowercasing), keeping their order.
pub fn normalize_tags<S: AsRef<str>>(raw: &[S]) -> Result<Vec<String>, TagError> {
    if raw.is_empty() || raw.len() > MAX_TAGS {
        return Err(TagError::Count);
    }
    let mut out: Vec<String> = Vec::with_capacity(raw.len());
    for t in raw {
        let n = normalize_tag(t.as_ref())?;
        if out.contains(&n) {
            return Err(TagError::Duplicate);
        }
        out.push(n);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lowercases_ascii_letters() {
        assert_eq!(normalize_tag("NBA").unwrap(), "nba");
        assert_eq!(normalize_tag("Sol-Price-2027").unwrap(), "sol-price-2027");
        assert_eq!(normalize_tag("a").unwrap(), "a");
        assert_eq!(normalize_tag("0").unwrap(), "0");
        assert_eq!(normalize_tag(&"x".repeat(24)).unwrap(), "x".repeat(24));
    }

    #[test]
    fn refuses_bad_lengths() {
        assert_eq!(normalize_tag(""), Err(TagError::Length));
        assert_eq!(normalize_tag(&"x".repeat(25)), Err(TagError::Length));
        // 13 two-byte characters are 26 bytes: refused for length before characters.
        assert_eq!(normalize_tag(&"é".repeat(13)), Err(TagError::Length));
    }

    #[test]
    fn refuses_bad_characters() {
        for bad in ["nba playoffs", "nba_playoffs", "café", "nba!", " nba", "nba\n", "a.b", "ＮＢＡ", "İ", "ß"] {
            assert_eq!(normalize_tag(bad), Err(TagError::Character), "{bad:?}");
        }
    }

    #[test]
    fn refuses_bad_hyphens() {
        for bad in ["-nba", "nba-", "nba--finals", "-", "--", "a---b"] {
            assert_eq!(normalize_tag(bad), Err(TagError::Hyphen), "{bad:?}");
        }
        assert_eq!(normalize_tag("a-b-c").unwrap(), "a-b-c");
    }

    #[test]
    fn a_list_takes_one_to_three_distinct_tags() {
        assert_eq!(normalize_tags::<&str>(&[]), Err(TagError::Count));
        assert_eq!(normalize_tags(&["a", "b", "c", "d"]), Err(TagError::Count));
        assert_eq!(normalize_tags(&["NBA", "nba"]), Err(TagError::Duplicate));
        assert_eq!(normalize_tags(&["nba", "x y"]), Err(TagError::Character));
        assert_eq!(normalize_tags(&["Playoffs", "NBA"]).unwrap(), vec!["playoffs", "nba"]);
    }

    #[test]
    fn slots_round_trip() {
        let tags = normalize_tags(&["nba", "playoffs-2027"]).unwrap();
        let slots = crate::state::MarketTags::slots_from(&tags);
        let m = crate::state::MarketTags { market: Default::default(), tags: slots, bump: 255 };
        assert_eq!(m.tag_strings(), tags);
        assert_eq!(slots[2].len, 0);
        assert_eq!(slots[2].bytes, [0; MAX_TAG_LEN]);
    }

    #[test]
    fn layout_is_fixed_for_memcmp() {
        use anchor_lang::{AccountSerialize, Discriminator};
        use crate::state::MarketTags;
        assert_eq!(MarketTags::LEN, 116);
        assert_eq!([MarketTags::slot_offset(0), MarketTags::slot_offset(1), MarketTags::slot_offset(2)], [40, 65, 90]);
        let market = anchor_lang::prelude::Pubkey::new_from_array([7; 32]);
        let tags = normalize_tags(&["NBA", "playoffs", "x"]).unwrap();
        let m = MarketTags { market, tags: MarketTags::slots_from(&tags), bump: 254 };
        let mut data = Vec::new();
        m.try_serialize(&mut data).unwrap();
        assert_eq!(data.len(), MarketTags::LEN);
        assert_eq!(&data[..8], MarketTags::DISCRIMINATOR);
        assert_eq!(&data[8..40], market.as_ref());
        for (i, t) in tags.iter().enumerate() {
            let o = MarketTags::slot_offset(i);
            let want = MarketTags::memcmp_bytes(t);
            assert_eq!(&data[o..o + want.len()], &want[..]);
        }
        assert_eq!(data[115], 254);
    }
}
