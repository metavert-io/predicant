//! The badge catalog: ids, names, how each is proven and which have tiers.
//! Shared by the program (names and metadata links) and by clients.

/// How a badge is proven.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Proof {
    /// The claim passes Predicant's own accounts; the program reads them.
    OnChain,
    /// The claim carries a voucher signed by the attester, computed from
    /// Predicant's events.
    Attested,
}

pub const CALLED_IT: u8 = 1;
pub const MARKET_MAKER: u8 = 2;
pub const WITNESS: u8 = 3;
pub const FIRST_PREDICTION: u8 = 4;
pub const REGULAR: u8 = 5;
pub const HIGH_ROLLER: u8 = 6;
pub const LONG_SHOT: u8 = 7;
pub const SURE_THING: u8 = 8;
pub const HAT_TRICK: u8 = 9;
pub const POLYMATH: u8 = 10;
pub const EARLY_BIRD: u8 = 11;
pub const CONTRARIAN: u8 = 12;
pub const KEEPER: u8 = 13;
pub const SETTLER: u8 = 14;

/// Tiers: badges without tiers use `NONE`.
pub const NONE: u8 = 0;
pub const BRONZE: u8 = 1;
pub const SILVER: u8 = 2;
pub const GOLD: u8 = 3;

pub struct Badge {
    pub id: u8,
    /// File name on the site (`/badges/<slug>.png`) and in metadata links.
    pub slug: &'static str,
    pub name: &'static str,
    pub proof: Proof,
    /// Bronze, silver and gold are separate badges (one mint each).
    pub tiered: bool,
}

pub const BADGES: [Badge; 14] = [
    Badge { id: CALLED_IT, slug: "called-it", name: "Called It", proof: Proof::OnChain, tiered: false },
    Badge { id: MARKET_MAKER, slug: "market-maker", name: "Market Maker", proof: Proof::OnChain, tiered: false },
    Badge { id: WITNESS, slug: "witness", name: "Witness", proof: Proof::OnChain, tiered: false },
    Badge { id: FIRST_PREDICTION, slug: "first-prediction", name: "First Prediction", proof: Proof::Attested, tiered: false },
    Badge { id: REGULAR, slug: "regular", name: "Regular", proof: Proof::Attested, tiered: true },
    Badge { id: HIGH_ROLLER, slug: "high-roller", name: "High Roller", proof: Proof::Attested, tiered: true },
    Badge { id: LONG_SHOT, slug: "long-shot", name: "Long Shot", proof: Proof::Attested, tiered: false },
    Badge { id: SURE_THING, slug: "sure-thing", name: "Sure Thing", proof: Proof::Attested, tiered: false },
    Badge { id: HAT_TRICK, slug: "hat-trick", name: "Hat Trick", proof: Proof::Attested, tiered: false },
    Badge { id: POLYMATH, slug: "polymath", name: "Polymath", proof: Proof::Attested, tiered: false },
    Badge { id: EARLY_BIRD, slug: "early-bird", name: "Early Bird", proof: Proof::Attested, tiered: false },
    Badge { id: CONTRARIAN, slug: "contrarian", name: "Contrarian", proof: Proof::Attested, tiered: false },
    Badge { id: KEEPER, slug: "keeper", name: "Keeper", proof: Proof::Attested, tiered: false },
    Badge { id: SETTLER, slug: "settler", name: "Settler", proof: Proof::Attested, tiered: false },
];

pub fn badge(id: u8) -> Option<&'static Badge> {
    BADGES.iter().find(|b| b.id == id)
}

pub fn by_slug(slug: &str) -> Option<&'static Badge> {
    BADGES.iter().find(|b| b.slug == slug)
}

pub fn tier_name(tier: u8) -> Option<&'static str> {
    match tier {
        NONE => Some("none"),
        BRONZE => Some("bronze"),
        SILVER => Some("silver"),
        GOLD => Some("gold"),
        _ => None,
    }
}

pub fn tier_by_name(name: &str) -> Option<u8> {
    match name {
        "none" | "" => Some(NONE),
        "bronze" => Some(BRONZE),
        "silver" => Some(SILVER),
        "gold" => Some(GOLD),
        _ => None,
    }
}

/// Whether `tier` is valid for badge `b`: tiered badges need bronze, silver or
/// gold; the others only `NONE`.
pub fn tier_ok(b: &Badge, tier: u8) -> bool {
    if b.tiered { (BRONZE..=GOLD).contains(&tier) } else { tier == NONE }
}

/// Where the site serves each badge's image and metadata JSON.
pub const METADATA_BASE: &str = "https://predicant.metavert.io/badges/";
pub const SYMBOL: &str = "PBADGE";

/// The file stem for a badge and tier: `regular-silver`, `called-it`.
pub fn stem(b: &Badge, tier: u8) -> String {
    match (b.tiered, tier_name(tier)) {
        (true, Some(t)) => format!("{}-{}", b.slug, t),
        _ => b.slug.to_string(),
    }
}

/// The token's name: "Regular (Silver)", "Called It".
pub fn display_name(b: &Badge, tier: u8) -> String {
    let t = match tier {
        BRONZE => " (Bronze)",
        SILVER => " (Silver)",
        GOLD => " (Gold)",
        _ => "",
    };
    format!("Predicant {}{}", b.name, t)
}

pub fn metadata_uri(b: &Badge, tier: u8) -> String {
    format!("{METADATA_BASE}{}.json", stem(b, tier))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_slugs_are_unique_and_tiers_check() {
        for (i, a) in BADGES.iter().enumerate() {
            for b in &BADGES[i + 1..] {
                assert_ne!(a.id, b.id);
                assert_ne!(a.slug, b.slug);
            }
        }
        let regular = badge(REGULAR).unwrap();
        assert!(tier_ok(regular, GOLD) && !tier_ok(regular, NONE));
        let called = badge(CALLED_IT).unwrap();
        assert!(tier_ok(called, NONE) && !tier_ok(called, BRONZE));
        assert_eq!(metadata_uri(regular, SILVER), "https://predicant.metavert.io/badges/regular-silver.json");
        assert_eq!(display_name(called, NONE), "Predicant Called It");
    }
}
