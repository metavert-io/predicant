//! Plain-language warnings about a market's design, computed from its decoded
//! state, its rule and (when given) the registry records of its witnesses.
//!
//! A warning never changes what the program does: the protocol is open and
//! anyone can create or trade any market. Warnings are what an interface shows
//! people before they trade, and what the reference frontend's market-selection
//! policy (docs/MARKET-POLICY.md) uses to decide what it lists by default.
//!
//! The same logic is ported to TypeScript in `web/src/lib/warnings.ts`; the
//! test vectors in `web/src/lib/warning-vectors.json` are written by this
//! module's tests and checked by both sides.

use anchor_lang::prelude::Pubkey;
use serde::Serialize;
use serde_json::{json, Value};

use crate::{feeds, Market, MarketParams, Rule, WebCheck, WebMode, Witness};

/// How much a warning matters. Ordered: `Serious` sorts first in a list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Worth knowing; normal for this kind of market.
    Info,
    /// A real weakness to weigh before trading.
    Caution,
    /// Someone could decide, void or stall the outcome, or the market can't work as a forecast.
    Serious,
}

impl Severity {
    pub fn name(self) -> &'static str {
        match self {
            Severity::Info => "info",
            Severity::Caution => "caution",
            Severity::Serious => "serious",
        }
    }
    fn rank(self) -> u8 {
        match self {
            Severity::Serious => 0,
            Severity::Caution => 1,
            Severity::Info => 2,
        }
    }
}

/// One warning: a stable code, how much it matters, and the text people read.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Warning {
    pub code: &'static str,
    pub severity: Severity,
    pub text: String,
}

/// Every warning code, in the order they are checked (docs/MARKET-POLICY.md explains each).
pub const CODES: &[&str] = &[
    "retired_question",
    "controllable_outcome",
    "single_witness",
    "no_fault_tolerance",
    "one_controller_decides",
    "one_controller_can_void",
    "creator_runs_witness",
    "witness_slashed",
    "witness_unregistered",
    "small_witness_stake",
    "single_source",
    "any_one_source",
    "text_check",
    "short_match_text",
    "before_deadline",
    "no_observe_after",
    "short_challenge_window",
    "short_grace",
    "unknown_feed",
    "wide_confidence",
    "late_reading_allowed",
    "volume_check_no_tolerance",
    "price_single_moment",
    "high_fee",
    "collateral_not_stablecoin",
    "collateral_freezable",
    "thin_liquidity",
];

/// A web market's challenge window shorter than this (~10 minutes at 200 ms slots) gets a warning.
pub const SHORT_CHALLENGE_SLOTS: u32 = 3_000;
/// Grace shorter than this (one hour) gets a warning.
pub const SHORT_GRACE_SECS: u32 = 3_600;
/// Pyth markets accepting a confidence interval wider than this (1% of the price).
pub const WIDE_CONF_BPS: u16 = 100;
/// Pyth markets whose deciding reading may be published this long after close.
pub const LATE_READING_SECS: u32 = 300;
/// Text checks looking for fewer characters than this.
pub const SHORT_TEXT_CHARS: usize = 4;
/// Trading fee rates at or above this.
pub const HIGH_FEE_BPS: u16 = 500;
/// Liquidity (LMSR b) below this many whole collateral units.
pub const THIN_LIQUIDITY_UNITS: u64 = 10;

/// What a warning check looks at: the parts of a market (or of one about to be created) that matter.
#[derive(Clone)]
pub struct Subject<'a> {
    pub creator: Pubkey,
    pub rule: &'a Rule,
    pub challenge_slots: u32,
    pub fee_bps: u16,
    pub b: u64,
    pub collateral_decimals: u8,
    /// The collateral token (default = unknown: the stablecoin check is skipped).
    pub collateral_mint: Pubkey,
    /// The creator's funded subsidy (0 for a market not created yet).
    pub subsidy: u64,
}

impl<'a> Subject<'a> {
    pub fn of_market(m: &'a Market) -> Self {
        Subject {
            creator: m.creator,
            rule: &m.rule,
            challenge_slots: m.challenge_slots,
            fee_bps: m.fee_bps,
            b: m.b,
            collateral_decimals: m.collateral_decimals,
            collateral_mint: m.collateral_mint,
            subsidy: m.subsidy,
        }
    }

    /// A market about to be created (before anything is sent).
    pub fn of_new(creator: Pubkey, rule: &'a Rule, params: &MarketParams, collateral_decimals: u8) -> Self {
        Subject {
            creator,
            rule,
            challenge_slots: params.challenge_slots,
            fee_bps: params.fee_bps,
            b: params.b,
            collateral_decimals,
            collateral_mint: Pubkey::default(),
            subsidy: 0,
        }
    }

    /// The collateral token, so the stablecoin check can run.
    pub fn with_collateral(mut self, mint: Pubkey) -> Self {
        self.collateral_mint = mint;
        self
    }
}

/// Dollar stablecoins markets are normally settled in: USDC and USDT on
/// mainnet, Circle's devnet USDC, and Predicant's devnet test USDC.
pub const STABLECOINS: &[&str] = &[
    "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
    "Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB",
    "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU",
    "RD11Y2hL8rJNQVz4FcY7vcvJu2WPQQ4Q7hiJixJHKcv",
];

/// Outside facts that sharpen the warnings. Everything is optional: without
/// witness records, the checks that need them are skipped (see `basis`).
#[derive(Clone, Copy, Default)]
pub struct Context<'a> {
    /// Registry records of witnesses (any order, any superset of the listed ones).
    pub witnesses: Option<&'a [Witness]>,
    /// Collateral now in the market's vault (base units).
    pub vault_balance: Option<u64>,
    /// Price of 1 SOL in whole collateral units (USD for a dollar stablecoin). Enables the stake comparison.
    pub sol_price: Option<f64>,
    /// Whether the collateral mint has a freeze authority (see `mint_freeze_authority`); None = not read.
    pub collateral_freeze_authority: Option<bool>,
}

/// Whether a token mint account (classic SPL Token layout, which Token-2022
/// shares for its first 82 bytes) has a freeze authority: the COption tag at
/// bytes 46..50. None when the data is too short to be a mint.
pub fn mint_freeze_authority(data: &[u8]) -> Option<bool> {
    let tag = u32::from_le_bytes(data.get(46..50)?.try_into().ok()?);
    (data.len() >= 82).then_some(tag == 1)
}

/// Text of the `collateral_freezable` warning.
pub const FREEZABLE_TEXT: &str = "The token this market is settled in has an issuer who can freeze accounts holding it. If they froze this market's accounts, payouts would stop until they unfroze them.";

impl Context<'_> {
    /// Which optional inputs were available, so a reader knows what was checked.
    pub fn basis(&self) -> Value {
        json!({"witness_records": self.witnesses.is_some(), "stake_value": self.witnesses.is_some() && self.sol_price.is_some()})
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The host of a witness's endpoint URL, lowercased ("" when there is none).
pub fn endpoint_host(endpoint: &str) -> String {
    let rest = endpoint.split_once("://").map(|(_, r)| r).unwrap_or(endpoint);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit('@').next().unwrap_or("");
    authority.split(':').next().unwrap_or("").to_ascii_lowercase()
}

/// Sizes of the groups of listed witnesses that share an operator or an
/// endpoint server (transitively), for the witnesses that have records.
fn controller_groups(listed: &[[u8; 20]], records: &[Witness]) -> Vec<Vec<usize>> {
    let found: Vec<(usize, &Witness)> = listed
        .iter()
        .enumerate()
        .filter_map(|(i, a)| records.iter().find(|w| &w.address == a).map(|w| (i, w)))
        .collect();
    // Union-find over the found witnesses.
    let mut parent: Vec<usize> = (0..found.len()).collect();
    fn root(p: &mut [usize], mut x: usize) -> usize {
        while p[x] != x {
            p[x] = p[p[x]];
            x = p[x];
        }
        x
    }
    for a in 0..found.len() {
        for b in (a + 1)..found.len() {
            let (wa, wb) = (found[a].1, found[b].1);
            let ha = endpoint_host(&wa.endpoint);
            let same_server = !ha.is_empty() && ha == endpoint_host(&wb.endpoint);
            if wa.operator == wb.operator || same_server {
                let (ra, rb) = (root(&mut parent, a), root(&mut parent, b));
                if ra != rb {
                    parent[rb] = ra;
                }
            }
        }
    }
    let mut groups: Vec<Vec<usize>> = vec![];
    let mut roots: Vec<usize> = vec![];
    for (i, (listed_index, _)) in found.iter().enumerate() {
        let r = root(&mut parent, i);
        match roots.iter().position(|x| *x == r) {
            Some(g) => groups[g].push(*listed_index),
            None => {
                roots.push(r);
                groups.push(vec![*listed_index]);
            }
        }
    }
    groups
}

/// Warnings for an existing market.
pub fn market_warnings(m: &Market, ctx: &Context) -> Vec<Warning> {
    warnings(&Subject::of_market(m), ctx)
}

/// Warnings for a market (or one about to be created), most serious first.
pub fn warnings(s: &Subject, ctx: &Context) -> Vec<Warning> {
    let mut out: Vec<Warning> = vec![];
    let mut add = |code: &'static str, severity: Severity, text: String| out.push(Warning { code, severity, text });

    match s.rule {
        Rule::Question { .. } => add(
            "retired_question",
            Severity::Serious,
            "This kind of market is retired. Nothing decides it: after it closes it settles INVALID and every token pays half.".into(),
        ),
        Rule::TokenBalance { .. } => add(
            "controllable_outcome",
            Severity::Serious,
            "Whoever owns the watched account can move tokens in or out just before the reading, so they can choose the outcome.".into(),
        ),
        Rule::TokenSupply { .. } => add(
            "controllable_outcome",
            Severity::Serious,
            "Whoever controls this token can mint or burn it just before the reading, so they can choose the outcome.".into(),
        ),
        Rule::WebProof { sources, sources_needed, witnesses, threshold, grace_secs, mode, observe_after, .. } => {
            if sources.len() == 1 {
                add(
                    "single_source",
                    Severity::Info,
                    "It reads one source. If that source publishes something wrong, the witnesses will report it faithfully; a market that lists more sources can catch it.".into(),
                );
            } else if *sources_needed == 1 {
                add(
                    "any_one_source",
                    Severity::Info,
                    format!("Any one of its {} sources can show the result (another stands in if one is down); a listed source showing the opposite voids it.", sources.len()),
                );
            }
            let n = witnesses.len();
            let k = *threshold as usize;
            let f = crate::fault_tolerance(n, *threshold);
            if n == 1 {
                add(
                    "single_witness",
                    Severity::Serious,
                    "One witness decides this market alone. If it is wrong, offline or dishonest, nothing can stop it.".into(),
                );
            } else if f == 0 {
                add(
                    "no_fault_tolerance",
                    Severity::Serious,
                    format!(
                        "All {n} listed witnesses have to sign, so there is no room for a faulty one: any single witness can stall the market or void it (INVALID: nobody wins)."
                    ),
                );
            }
            if let Some(records) = ctx.witnesses {
                if n > 1 {
                    let biggest = controller_groups(witnesses, records).into_iter().map(|g| g.len()).max().unwrap_or(0);
                    if biggest >= k {
                        add(
                            "one_controller_decides",
                            Severity::Serious,
                            format!("{biggest} of the {n} witnesses share one operator or one server, enough to settle this market on their own."),
                        );
                    } else if f > 0 && biggest > f {
                        add(
                            "one_controller_can_void",
                            Severity::Caution,
                            format!(
                                "{biggest} of the {n} witnesses share one operator or one server. That is enough to void the market (INVALID: nobody wins) or stall it, though not to choose the outcome."
                            ),
                        );
                    }
                }
                let by_creator = witnesses
                    .iter()
                    .filter(|a| records.iter().any(|w| &w.address == *a && w.operator == s.creator))
                    .count();
                if by_creator > 0 {
                    let (sev, tail) = if by_creator >= k {
                        (Severity::Serious, " That is enough to settle it on their own.")
                    } else {
                        (Severity::Caution, " A creator who also trades has a reason to sign a convenient result.")
                    };
                    add("creator_runs_witness", sev, format!("The market's creator runs {by_creator} of its {n} witnesses.{tail}"));
                }
                let slashed = witnesses.iter().filter(|a| records.iter().any(|w| &w.address == *a && w.slashed)).count();
                if slashed > 0 {
                    add(
                        "witness_slashed",
                        Severity::Serious,
                        format!(
                            "{} caught signing contradictory readings. Those readings no longer count, which leaves fewer witnesses to settle the market.",
                            if slashed == 1 { "A listed witness was".to_string() } else { format!("{slashed} listed witnesses were") }
                        ),
                    );
                }
                let missing = witnesses.iter().filter(|a| !records.iter().any(|w| &w.address == *a)).count();
                if missing > 0 {
                    add(
                        "witness_unregistered",
                        Severity::Caution,
                        format!(
                            "{} no longer registered, so fewer witnesses can sign for this market.",
                            if missing == 1 { "A listed witness is".to_string() } else { format!("{missing} listed witnesses are") }
                        ),
                    );
                }
                if let Some(price) = ctx.sol_price {
                    // The stake of the k smallest-staked listed witnesses: the cheapest set that can settle it.
                    let mut stakes: Vec<u64> = witnesses
                        .iter()
                        .map(|a| records.iter().find(|w| &w.address == a).map(|w| w.stake).unwrap_or(0))
                        .collect();
                    stakes.sort_unstable();
                    let needed: u64 = stakes.iter().take(k).sum();
                    let stake_value = needed as f64 / 1e9 * price;
                    let exposure = ctx.vault_balance.unwrap_or(0).max(s.subsidy) as f64 / 10f64.powi(s.collateral_decimals as i32);
                    if stake_value < exposure {
                        add(
                            "small_witness_stake",
                            Severity::Caution,
                            "The witnesses needed to settle this market have staked less than the market holds. Stake is only lost for signing contradictory readings, so treat it as a small deterrent, not insurance.".into(),
                        );
                    }
                }
            }
            if let Some(WebCheck::TextContains { text, marker, .. }) =
                sources.iter().map(|s| &s.check).find(|c| matches!(c, WebCheck::TextContains { .. }))
            {
                add(
                    "text_check",
                    Severity::Caution,
                    "It is decided by looking for words on a web page. Wording and layout change more often than data feeds, so a real result can be missed or misread.".into(),
                );
                if text.chars().count() < SHORT_TEXT_CHARS {
                    add(
                        "short_match_text",
                        Severity::Caution,
                        format!("The text it looks for (\"{text}\") is very short, so it could appear on the page by accident."),
                    );
                }
                if *mode == WebMode::FinalResult && *observe_after == 0 {
                    add(
                        "no_observe_after",
                        Severity::Caution,
                        format!("Readings count from the moment the market opened, so it relies on \"{marker}\" appearing on the page only once the result is final."),
                    );
                }
            } else if *mode == WebMode::FinalResult && *observe_after == 0 {
                add(
                    "no_observe_after",
                    Severity::Info,
                    "Readings count from the moment the market opened; it relies on the page's own \"final\" flag to tell a finished result from an unfinished one.".into(),
                );
            }
            if *mode == WebMode::BeforeDeadline {
                add(
                    "before_deadline",
                    Severity::Caution,
                    "It settles YES if the page shows the result at any moment before close, even briefly. A page that is edited, wrong for a while or changed back can still settle it YES, and a YES claim can't be challenged.".into(),
                );
            }
            if s.challenge_slots < SHORT_CHALLENGE_SLOTS {
                let minutes = (s.challenge_slots / 300) as usize;
                add(
                    "short_challenge_window",
                    Severity::Caution,
                    format!(
                        "After evidence is posted there {} to contradict it, so witnesses who disagree have to act fast.",
                        if minutes == 0 { "is less than a minute".to_string() } else { format!("are only about {}", plural(minutes, "minute", "minutes")) }
                    ),
                );
            }
            if *grace_secs < SHORT_GRACE_SECS {
                add(
                    "short_grace",
                    Severity::Info,
                    format!(
                        "If the page can't be read for {} after close, the market settles INVALID and nobody wins.",
                        crate::render::fmt_duration(*grace_secs as i64)
                    ),
                );
            }
        }
        Rule::PythPrice { feed_id, max_conf_bps, max_delay_secs, witnesses, threshold, .. } => {
            let n = witnesses.len();
            let f = crate::fault_tolerance(n, *threshold);
            if f == 0 && n > 0 {
                add(
                    "volume_check_no_tolerance",
                    Severity::Caution,
                    format!(
                        "The check that this token trades at least ${}M a day relied on {} with no room for a faulty one.",
                        predicant::instructions::price::MIN_DAILY_VOLUME_USD / 1_000_000,
                        if n == 1 { "one witness".to_string() } else { format!("all {n} witnesses") }
                    ),
                );
            }
            if feeds::by_id(feed_id).is_none() {
                add(
                    "unknown_feed",
                    Severity::Caution,
                    "It uses a price feed this app doesn't recognise. Check what it tracks and how widely that asset trades before relying on it.".into(),
                );
            }
            if *max_conf_bps > WIDE_CONF_BPS {
                add(
                    "wide_confidence",
                    Severity::Caution,
                    format!(
                        "It accepts a price reading whose uncertainty is as wide as {}.{:02}% of the price, so a fuzzy reading can decide a close call.",
                        max_conf_bps / 100,
                        max_conf_bps % 100
                    ),
                );
            }
            if *max_delay_secs > LATE_READING_SECS {
                add(
                    "late_reading_allowed",
                    Severity::Caution,
                    format!(
                        "The deciding price can be one published up to {} after close, not the price at the close itself.",
                        crate::render::fmt_duration(*max_delay_secs as i64)
                    ),
                );
            }
            add(
                "price_single_moment",
                Severity::Info,
                "It is decided by one price reading at close. Heavy trading in the underlying asset around that moment can move it.".into(),
            );
        }
    }

    if s.collateral_mint != Pubkey::default() && !STABLECOINS.contains(&s.collateral_mint.to_string().as_str()) {
        add(
            "collateral_not_stablecoin",
            Severity::Caution,
            "It is settled in a token this app doesn't know as a dollar stablecoin, so payouts can gain or lose value on their own.".into(),
        );
    }
    if ctx.collateral_freeze_authority == Some(true) {
        add("collateral_freezable", Severity::Info, FREEZABLE_TEXT.into());
    }
    if s.fee_bps >= HIGH_FEE_BPS {
        add("high_fee", Severity::Info, "Trading fees in this market are on the high side.".into());
    }
    let unit = 10u64.saturating_pow(s.collateral_decimals as u32);
    if s.b < THIN_LIQUIDITY_UNITS.saturating_mul(unit) {
        add("thin_liquidity", Severity::Info, "Liquidity is thin, so even small orders move the price a lot.".into());
    }

    out.sort_by_key(|w| w.severity.rank());
    out
}

/// Warnings as JSON: `[{code, severity, text}]`.
pub fn warnings_json(ws: &[Warning]) -> Value {
    json!(ws.iter().map(|w| json!({"code": w.code, "severity": w.severity.name(), "text": w.text})).collect::<Vec<_>>())
}

/// The most serious level among the warnings (None when there are none).
pub fn worst(ws: &[Warning]) -> Option<Severity> {
    ws.iter().map(|w| w.severity).min_by_key(|s| s.rank())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cmp, JsonGuard, JsonSelect, JsonTest};
    use anchor_lang::{AnchorDeserialize, Space};

    const SOL_FEED: &str = "ef0d8b6fda2ceba41da15d4095d1da392a0d2f8ed0c6c7bc0f4cfac8c280b56d";

    fn pk(b: u8) -> Pubkey {
        Pubkey::new_from_array([b; 32])
    }

    fn market(rule: Rule) -> Market {
        let zeros = vec![0u8; Market::INIT_SPACE + 64];
        let mut m = Market::deserialize(&mut &zeros[..]).expect("zeroed market");
        m.version = 1;
        m.creator = pk(9);
        m.rule = rule;
        m.close_ts = 1_799_000_000;
        m.created_ts = 1_798_900_000;
        m.opened = true;
        m.collateral_decimals = 6;
        m.b = 100_000_000;
        m.subsidy = 69_314_718;
        m.initial_price_bps = 5_000;
        m.fee_bps = 200;
        m.batch_slots = 10;
        m.challenge_slots = 150;
        m.collateral_mint = STABLECOINS[3].parse().unwrap();
        m.yes_mint = pk(5);
        m.no_mint = pk(6);
        m.max_vault = u64::MAX;
        m
    }

    fn witness(addr: u8, operator: u8, host: &str, stake: u64) -> Witness {
        Witness {
            address: [addr; 20],
            operator: pk(operator),
            bump: 255,
            name: format!("w{addr}"),
            endpoint: format!("https://{host}/witness/{addr}"),
            stake,
            registered_slot: 1,
            unbond_at_slot: 0,
            slashed: false,
            attestations: 0,
            last_attested_slot: 0,
            obligations_until: 0,
            max_obligation_secs: 86_400 * 60,
        }
    }

    fn json_check() -> WebCheck {
        WebCheck::Json {
            guard: Some(JsonGuard { select: JsonSelect::Pointer { pointer: "/status".into() }, value: "\"Final\"".into() }),
            select: JsonSelect::Pointer { pointer: "/winner".into() },
            test: JsonTest::Equals { value: "\"BOS\"".into() },
        }
    }

    fn web(n: u8, k: u8, check: WebCheck, mode: WebMode, observe_after: i64) -> Rule {
        Rule::WebProof {
            sources: vec![
                crate::SourceSpec { url: "https://statsapi.example.org/game/1".into(), check: check.clone() },
                crate::SourceSpec { url: "https://scores.example.net/game/1".into(), check },
            ],
            sources_needed: 2,
            witnesses: (1..=n).map(|i| [i; 20]).collect(),
            threshold: k,
            max_age_secs: 300,
            grace_secs: 86_400,
            mode,
            observe_after,
        }
    }

    fn codes(ws: &[Warning]) -> Vec<&'static str> {
        ws.iter().map(|w| w.code).collect()
    }

    fn pyth(max_conf_bps: u16, max_delay_secs: u32, feed: &str) -> Rule {
        let mut feed_id = [0u8; 32];
        feed_id.copy_from_slice(&hex::decode(feed).unwrap());
        Rule::PythPrice {
            feed_id,
            expo: -8,
            mint: crate::feeds::by_symbol("SOL/USD").unwrap().mint(),
            test: crate::PriceTest::Level { cmp: Cmp::Gte, level: 8_000_000_000 },
            max_conf_bps,
            max_delay_secs,
            witnesses: vec![[1; 20], [2; 20], [3; 20], [4; 20]],
            threshold: 3,
        }
    }

    /// A well-built web market: 4 independent witnesses, JSON with a guard and a start time, long windows.
    fn good_web() -> Market {
        let mut m = market(web(4, 3, json_check(), WebMode::FinalResult, 1_799_000_500));
        m.challenge_slots = 3_000;
        m
    }

    fn independent() -> Vec<Witness> {
        (1..=4).map(|i| witness(i, 20 + i, &format!("w{i}.example.net"), 5_000_000_000)).collect()
    }

    #[test]
    fn a_well_built_web_market_has_no_warnings() {
        let m = good_web();
        let ws = independent();
        let ctx = Context { witnesses: Some(&ws), vault_balance: Some(50_000_000), sol_price: Some(150.0), collateral_freeze_authority: None };
        assert!(market_warnings(&m, &ctx).is_empty(), "{:?}", market_warnings(&m, &ctx));
    }

    #[test]
    fn panels_without_fault_tolerance() {
        let m = market(web(1, 1, json_check(), WebMode::FinalResult, 1));
        assert_eq!(codes(&market_warnings(&m, &Context::default()))[0], "single_witness");
        let m = market(web(3, 3, json_check(), WebMode::FinalResult, 1));
        let w = market_warnings(&m, &Context::default());
        assert_eq!(w[0].code, "no_fault_tolerance");
        assert_eq!(w[0].severity, Severity::Serious);
        assert!(w[0].text.contains("All 3 listed witnesses"));
    }

    #[test]
    fn shared_operators_and_servers() {
        let m = good_web();
        // One operator runs three of four: enough to settle (k = 3).
        let mut ws = independent();
        for w in ws.iter_mut().take(3) {
            w.operator = pk(40);
        }
        let got = market_warnings(&m, &Context { witnesses: Some(&ws), ..Default::default() });
        assert_eq!(codes(&got), vec!["one_controller_decides"]);
        assert!(got[0].text.starts_with("3 of the 4"));
        // Two on one server (different operators): enough to void (f = 1), not to decide.
        let mut ws = independent();
        ws[1].endpoint = "https://W1.example.net:443/witness/2".into();
        let got = market_warnings(&m, &Context { witnesses: Some(&ws), ..Default::default() });
        assert_eq!(codes(&got), vec!["one_controller_can_void"]);
        assert_eq!(got[0].severity, Severity::Caution);
        // Sharing is transitive: operator links 1–2, server links 2–3.
        let mut ws = independent();
        ws[1].operator = ws[0].operator;
        ws[2].endpoint = ws[1].endpoint.replace("/2", "/3");
        assert_eq!(codes(&market_warnings(&m, &Context { witnesses: Some(&ws), ..Default::default() })), vec!["one_controller_decides"]);
    }

    #[test]
    fn creator_slashed_missing_and_stake() {
        let m = good_web();
        let mut ws = independent();
        ws[0].operator = m.creator;
        ws[1].slashed = true;
        ws.remove(3);
        let ctx = Context { witnesses: Some(&ws), vault_balance: Some(10_000_000_000), sol_price: Some(100.0), collateral_freeze_authority: None };
        let got = market_warnings(&m, &ctx);
        assert_eq!(codes(&got), vec!["witness_slashed", "creator_runs_witness", "witness_unregistered", "small_witness_stake"]);
        assert_eq!(got[1].severity, Severity::Caution);
        assert!(got[0].text.starts_with("A listed witness was caught"));
        // Stake worth more than the vault: no stake warning.
        let ctx = Context { witnesses: Some(&ws), vault_balance: Some(10_000_000), sol_price: Some(100.0), collateral_freeze_authority: None };
        assert!(!codes(&market_warnings(&m, &ctx)).contains(&"small_witness_stake"));
        // No price: the comparison is skipped.
        let ctx = Context { witnesses: Some(&ws), vault_balance: Some(10_000_000_000), sol_price: None, collateral_freeze_authority: None };
        assert!(!codes(&market_warnings(&m, &ctx)).contains(&"small_witness_stake"));
    }

    #[test]
    fn fragile_and_mutable_sources() {
        let text = WebCheck::TextContains { text: "W".into(), marker: "Box score".into(), visible: true, case_insensitive: true };
        let mut m = market(web(4, 3, text, WebMode::BeforeDeadline, 0));
        m.challenge_slots = 600;
        let got = market_warnings(&m, &Context::default());
        assert_eq!(codes(&got), vec!["text_check", "short_match_text", "before_deadline", "short_challenge_window"]);
        assert!(got[3].text.contains("about 2 minutes"));
        let text = WebCheck::TextContains { text: "Final score".into(), marker: "FINAL".into(), visible: true, case_insensitive: false };
        let m = market(web(4, 3, text, WebMode::FinalResult, 0));
        let got = market_warnings(&m, &Context::default());
        assert_eq!(codes(&got), vec!["text_check", "no_observe_after", "short_challenge_window"]);
        assert!(got[1].text.contains("\"FINAL\""));
        let m = market(web(4, 3, json_check(), WebMode::FinalResult, 0));
        let got = market_warnings(&m, &Context::default());
        assert_eq!(got.last().unwrap().code, "no_observe_after");
        assert_eq!(got.last().unwrap().severity, Severity::Info);
    }

    #[test]
    fn price_markets() {
        let mut m = market(pyth(250, 3_600, SOL_FEED));
        m.fee_bps = 600;
        m.b = 5_000_000;
        let got = market_warnings(&m, &Context::default());
        assert_eq!(codes(&got), vec!["wide_confidence", "late_reading_allowed", "price_single_moment", "high_fee", "thin_liquidity"]);
        assert!(got[0].text.contains("2.50%"));
        assert!(got[1].text.contains("1 hour"));
        let m = market(pyth(100, 60, &"ab".repeat(32)));
        assert_eq!(codes(&market_warnings(&m, &Context::default())), vec!["unknown_feed", "price_single_moment"]);
    }

    #[test]
    fn controllable_and_retired_kinds() {
        let m = market(Rule::TokenBalance { account: pk(3), cmp: Cmp::Gte, threshold: 1 });
        assert_eq!(market_warnings(&m, &Context::default())[0].code, "controllable_outcome");
        let m = market(Rule::TokenSupply { mint: pk(3), cmp: Cmp::Gte, threshold: 1 });
        assert_eq!(market_warnings(&m, &Context::default())[0].severity, Severity::Serious);
        let m = market(Rule::Question { text: "Will it rain?".into(), source: "".into(), proposal_bond: 0 });
        assert_eq!(market_warnings(&m, &Context::default())[0].code, "retired_question");
    }

    #[test]
    fn every_code_is_listed_and_the_view_carries_them() {
        let m = market(web(3, 3, json_check(), WebMode::BeforeDeadline, 0));
        let v = crate::view::market_view(&pk(1), &m, Some(0), None, 1);
        assert_eq!(v["warnings"][0]["code"], "no_fault_tolerance");
        assert_eq!(v["warnings"][0]["severity"], "serious");
        assert_eq!(v["warnings_basis"]["witness_records"], false);
        for w in market_warnings(&m, &Context::default()) {
            assert!(CODES.contains(&w.code));
        }
        assert_eq!(endpoint_host("https://user@Host.Example:8443/x?y"), "host.example");
        assert_eq!(endpoint_host(""), "");
    }

    // ------------------------------------------------------------ vectors shared with web/src/lib/warnings.ts

    fn witness_json(w: &Witness) -> Value {
        json!({
            "address": crate::witness::address_hex(&w.address),
            "operator": w.operator.to_string(),
            "name": w.name,
            "endpoint": w.endpoint,
            "stake": w.stake,
            "slashed": w.slashed,
            "unbond_at_slot": w.unbond_at_slot,
            "active": w.active(),
        })
    }

    fn vector(name: &str, m: &Market, records: Option<&[Witness]>, vault: Option<u64>, sol_price: Option<f64>) -> Value {
        vector_frozen(name, m, records, vault, sol_price, None)
    }

    fn vector_frozen(name: &str, m: &Market, records: Option<&[Witness]>, vault: Option<u64>, sol_price: Option<f64>, freeze: Option<bool>) -> Value {
        let ctx = Context { witnesses: records, vault_balance: vault, sol_price, collateral_freeze_authority: freeze };
        let mut view = crate::view::market_view_with(&pk(1), m, vault, None, 1, &ctx);
        if let Some(o) = view.as_object_mut() {
            o.remove("warnings");
            o.remove("warnings_basis");
        }
        json!({
            "name": name,
            "market": view,
            "witnesses": records.map(|r| r.iter().map(witness_json).collect::<Vec<_>>()),
            "sol_price": sol_price,
            "expected": warnings_json(&market_warnings(m, &ctx)),
        })
    }

    fn vectors() -> Value {
        let mut out = vec![];
        let ws = independent();
        out.push(vector("good web market", &good_web(), Some(&ws), Some(50_000_000), Some(150.0)));
        let mut shared = independent();
        for w in shared.iter_mut() {
            w.operator = pk(40);
            w.endpoint = format!("https://witness.example.net/witness/{}", w.address[0]);
        }
        shared[0].operator = pk(9); // the creator
        shared[2].slashed = true;
        out.push(vector_frozen("devnet-style shared operator", &good_web(), Some(&shared), Some(900_000_000), Some(150.0), Some(true)));
        let mut pair = independent();
        pair[1].endpoint = "https://W1.example.net:443/witness/2".into();
        pair.remove(3);
        out.push(vector("two on one server, one unregistered", &good_web(), Some(&pair), Some(10_000_000_000), Some(80.5)));
        let text = WebCheck::TextContains { text: "W".into(), marker: "Box score".into(), visible: true, case_insensitive: true };
        let mut m = market(web(3, 3, text, WebMode::BeforeDeadline, 0));
        m.challenge_slots = 600;
        if let Rule::WebProof { grace_secs, .. } = &mut m.rule {
            *grace_secs = 1_800;
        }
        out.push(vector("fragile text, before deadline, no records", &m, None, Some(0), None));
        let text = WebCheck::TextContains { text: "Final score".into(), marker: "FINAL".into(), visible: true, case_insensitive: false };
        out.push(vector("final text without a start time", &market(web(1, 1, text, WebMode::FinalResult, 0)), Some(&ws[..1]), None, None));
        let mut m = market(web(4, 3, json_check(), WebMode::FinalResult, 0));
        m.challenge_slots = 100;
        out.push(vector("json from creation, sub-minute window", &m, Some(&ws), Some(0), Some(150.0)));
        let mut m = market(pyth(250, 3_600, SOL_FEED));
        m.fee_bps = 600;
        m.b = 5_000_000;
        out.push(vector("loose price market", &m, None, Some(1_000_000), None));
        out.push(vector("unknown feed", &market(pyth(100, 60, &"ab".repeat(32))), None, None, None));
        out.push(vector_frozen("plain price market", &market(pyth(50, 120, SOL_FEED)), None, None, None, Some(false)));
        out.push(vector("token balance", &market(Rule::TokenBalance { account: pk(3), cmp: Cmp::Gte, threshold: 1 }), None, None, None));
        out.push(vector("token supply", &market(Rule::TokenSupply { mint: pk(3), cmp: Cmp::Gt, threshold: 1 }), None, None, None));
        out.push(vector("retired question", &market(Rule::Question { text: "Will it rain?".into(), source: "".into(), proposal_bond: 0 }), None, None, None));
        json!({"codes": CODES, "vectors": out})
    }

    /// `PREDICANT_WRITE_VECTORS=1 cargo test -p predicant-sdk --lib warnings` rewrites the file.
    #[test]
    fn web_vectors_match() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../web/src/lib/warning-vectors.json");
        let want = vectors();
        if std::env::var("PREDICANT_WRITE_VECTORS").is_ok() {
            std::fs::write(path, serde_json::to_string_pretty(&want).unwrap() + "\n").unwrap();
            return;
        }
        let have: Value = serde_json::from_str(&std::fs::read_to_string(path).expect("warning-vectors.json")).unwrap();
        assert_eq!(have, want, "web/src/lib/warning-vectors.json is out of date: rerun with PREDICANT_WRITE_VECTORS=1");
    }

    #[test]
    fn collateral_that_isnt_a_stablecoin_is_flagged() {
        let mut m = good_web();
        assert!(!codes(&market_warnings(&m, &Context::default())).contains(&"collateral_not_stablecoin"));
        m.collateral_mint = pk(7);
        assert!(codes(&market_warnings(&m, &Context::default())).contains(&"collateral_not_stablecoin"));
    }

    #[test]
    fn collateral_with_a_freeze_authority_is_noted() {
        let m = good_web();
        let with = |f: Option<bool>| codes(&market_warnings(&m, &Context { collateral_freeze_authority: f, ..Default::default() }));
        assert!(with(Some(true)).contains(&"collateral_freezable"));
        assert!(!with(Some(false)).contains(&"collateral_freezable"));
        assert!(!with(None).contains(&"collateral_freezable"), "unknown: skipped");
        let w = market_warnings(&m, &Context { collateral_freeze_authority: Some(true), ..Default::default() });
        let w = w.iter().find(|w| w.code == "collateral_freezable").unwrap();
        assert_eq!(w.severity, Severity::Info);
        assert_eq!(w.text, FREEZABLE_TEXT);
    }

    #[test]
    fn a_mints_freeze_authority_is_read_from_its_coption() {
        let mut mint = vec![0u8; 82];
        assert_eq!(mint_freeze_authority(&mint), Some(false));
        mint[46] = 1;
        mint[50..82].copy_from_slice(&[7u8; 32]);
        assert_eq!(mint_freeze_authority(&mint), Some(true));
        // Token-2022 mints share the first 82 bytes.
        let mut t22 = mint.clone();
        t22.resize(170, 0);
        assert_eq!(mint_freeze_authority(&t22), Some(true));
        assert_eq!(mint_freeze_authority(&mint[..81]), None);
        assert_eq!(mint_freeze_authority(&[]), None);
    }

    #[test]
    fn one_source_or_any_one_of_several_is_noted() {
        let mut m = good_web();
        if let Rule::WebProof { sources_needed, .. } = &mut m.rule {
            *sources_needed = 1;
        }
        assert!(codes(&market_warnings(&m, &Context::default())).contains(&"any_one_source"));
        if let Rule::WebProof { sources, .. } = &mut m.rule {
            sources.truncate(1);
        }
        assert!(codes(&market_warnings(&m, &Context::default())).contains(&"single_source"));
    }
}
