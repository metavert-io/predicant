use anchor_lang::prelude::*;

/// One public source a web market reads: where, and what is checked there.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, PartialEq, Eq, Debug, InitSpace)]
pub struct SourceSpec {
    #[max_len(200)]
    pub url: String,
    pub check: WebCheck,
}

/// What a price market asks about the closing price.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug, InitSpace)]
pub enum PriceTest {
    /// `price <cmp> level`.
    Level { cmp: Cmp, level: i64 },
    /// The price moved from the market's opening price by at least `bps`
    /// (basis points; +500 = up 5% or more, −500 = down 5% or more).
    Move { bps: i32 },
    /// `low ≤ price < high`.
    Range { low: i64, high: i64 },
}

impl PriceTest {
    /// Whether a closing price `price` satisfies the test, given the opening price.
    pub fn holds(&self, price: i128, open: i128) -> bool {
        match *self {
            PriceTest::Level { cmp, level } => cmp.holds(price, level as i128),
            PriceTest::Move { bps } => {
                // price ≥ open·(1 + bps/10⁴) going up; ≤ going down (exact, no division).
                let lhs = price * 10_000;
                let rhs = open * (10_000 + bps as i128);
                if bps > 0 { lhs >= rhs } else { lhs <= rhs }
            }
            PriceTest::Range { low, high } => price >= low as i128 && price < high as i128,
        }
    }
}

/// Comparison used by every machine-checkable rule: `observed <cmp> threshold`.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug, InitSpace)]
pub enum Cmp {
    Gte,
    Gt,
    Lte,
    Lt,
    Eq,
    Ne,
}

impl Cmp {
    pub fn holds(&self, observed: i128, threshold: i128) -> bool {
        match self {
            Cmp::Gte => observed >= threshold,
            Cmp::Gt => observed > threshold,
            Cmp::Lte => observed <= threshold,
            Cmp::Lt => observed < threshold,
            Cmp::Eq => observed == threshold,
            Cmp::Ne => observed != threshold,
        }
    }
}

/// How a market's outcome is decided. Fixed when the market is created and
/// part of its event id, so it can never change after anyone has traded.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, PartialEq, Eq, Debug, InitSpace)]
pub enum Rule {
    /// A price market on a token that trades on Solana (`mint`), priced by a
    /// Pyth feed (verified by the Pyth receiver program). Decided by the first
    /// update published at or after close (`test`). Readings whose confidence
    /// interval is wider than `max_conf_bps` of the price are refused; with no
    /// acceptable reading within `max_delay_secs` after close the market
    /// settles INVALID (each token pays what the market said it was worth;
    /// see `invalid`).
    ///
    /// Before it opens, the listed witnesses (n ≥ 3f + 1; `threshold` = n − f
    /// readings) must show that the mint trades at least
    /// `price::MIN_DAILY_VOLUME_USD` a day and that its price agrees with the
    /// feed (`price::check_volume`, `price::record_open_price`). Prices are in
    /// the feed's exponent.
    PythPrice {
        feed_id: [u8; 32],
        expo: i32,
        mint: Pubkey,
        test: PriceTest,
        max_conf_bps: u16,
        max_delay_secs: u32,
        #[max_len(5)]
        witnesses: Vec<[u8; 20]>,
        threshold: u8,
    },
    /// YES if the SPL mint's total supply, read on-chain at or after close, satisfies the comparison.
    TokenSupply { mint: Pubkey, cmp: Cmp, threshold: u64 },
    /// YES if the token account's balance, read on-chain at or after close, satisfies the comparison.
    TokenBalance { account: Pubkey, cmp: Cmp, threshold: u64 },
    /// Retired: questions in words decided by votes. No new ones can be
    /// created; any that exist settle INVALID after close (every token pays half).
    Question {
        #[max_len(280)]
        text: String,
        #[max_len(96)]
        source: String,
        proposal_bond: u64,
    },
    /// YES if, before close, a statement that `threshold` of the listed
    /// registered witnesses signed shows that fetching `url` satisfied `check`
    /// (and was fetched at most `max_age_secs` before it was posted). NO at
    /// close otherwise. No votes, no judges: the witnesses are fixed up front.
    WebProof {
        /// The public sources the witnesses read, each with its own check
        /// (1–3). Who vouches that they are independent is the creator; the
        /// market shows all of them.
        #[max_len(3)]
        sources: Vec<SourceSpec>,
        /// How many listed sources must each show the claimed result (with
        /// n − f readings each): 1 = any one source (another can stand in when
        /// one is down), all = every source agrees. Any listed source showing
        /// the opposite (f + 1 readings in the challenge window; see
        /// `instructions::web::challenge_window`) voids the claim.
        sources_needed: u8,
        /// Ethereum-style secp256k1 addresses of registered witnesses.
        #[max_len(5)]
        witnesses: Vec<[u8; 20]>,
        threshold: u8,
        max_age_secs: u32,
        /// After close, how long readable evidence may still be posted before
        /// the market settles INVALID (e.g. the source was down).
        grace_secs: u32,
        /// What the check describes: a final record, or something that must
        /// happen before close.
        mode: WebMode,
        /// Readings fetched before this unix time never count (e.g. a game's
        /// scheduled end): a guard can't pass before the event could be final.
        /// 0 = from creation.
        observe_after: i64,
    },
}

/// How a web-proof market reads its source over time.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug, InitSpace)]
pub enum WebMode {
    /// The source publishes a final record (a game result, a dated release).
    /// Evidence either way counts whenever it is fetched, from creation until
    /// close + grace; the check's guard (JSON) or marker (text) must hold, so a
    /// page that isn't final yet is never evidence. The first evidence posted
    /// stops trading.
    FinalResult,
    /// YES if the check holds at some moment before close: YES evidence is
    /// fetched before close; NO evidence is fetched after close + max_age (so
    /// every YES reading had its chance) and before close + grace.
    BeforeDeadline,
}

/// What a witness checks in the fetched page. Deterministic: the same bytes
/// always give the same answer (check spec v1, implemented once in the SDK).
#[derive(AnchorSerialize, AnchorDeserialize, Clone, PartialEq, Eq, Debug, InitSpace)]
pub enum WebCheck {
    /// The response contains `text`. `visible`: match against the page as a
    /// reader sees it (scripts and styles removed, tags stripped, entities
    /// decoded, whitespace collapsed); otherwise against the raw body. Both are
    /// Unicode-NFC normalised. `case_insensitive`: compare after lowercasing.
    TextContains {
        #[max_len(96)]
        text: String,
        /// Text that must be on the page for it to count at all (e.g. the
        /// site's own heading), so an error or bot-check page is unreadable
        /// rather than "the text isn't there".
        #[max_len(64)]
        marker: String,
        visible: bool,
        case_insensitive: bool,
    },
    /// The body is strict JSON; `select` picks one value and `test` checks it.
    /// With a `guard`, the page only counts when the guard holds (e.g. the
    /// game's status is "Final"); otherwise it is unreadable, never NO.
    Json { guard: Option<JsonGuard>, select: JsonSelect, test: JsonTest },
}

/// A precondition for a JSON page to count as evidence.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, PartialEq, Eq, Debug, InitSpace)]
pub struct JsonGuard {
    pub select: JsonSelect,
    /// A JSON literal the selected value must equal.
    #[max_len(64)]
    pub value: String,
}

/// How a JSON check picks the value it tests.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, PartialEq, Eq, Debug, InitSpace)]
pub enum JsonSelect {
    /// The value at an RFC 6901 pointer, e.g. `/gameData/status/abstractGameState`.
    Pointer {
        #[max_len(96)]
        pointer: String,
    },
    /// In the array at `array`, the one item whose value at pointer `key`
    /// (relative to the item) equals `key_value` (a JSON literal); then the
    /// value at pointer `field` inside it (empty: the item itself).
    /// No match, or more than one, is MALFORMED. Immune to list reordering.
    Find {
        #[max_len(96)]
        array: String,
        #[max_len(64)]
        key: String,
        #[max_len(64)]
        key_value: String,
        #[max_len(96)]
        field: String,
    },
}

/// How a JSON check tests the value it picked.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, PartialEq, Eq, Debug, InitSpace)]
pub enum JsonTest {
    /// Equal to `value`, a JSON literal (`"Final"`, `true`, `3`, `null`).
    /// Numbers compare by exact decimal value.
    Equals {
        #[max_len(96)]
        value: String,
    },
    /// A number's whole part (rounded down), compared with `value`; any number
    /// of decimals. Used where a source prints more decimals than matter
    /// (a day's trading volume).
    Floor { cmp: Cmp, value: i64 },
    /// A number, read exactly as fixed point with `decimals` digits, compared with `value`.
    Number {
        cmp: Cmp,
        value: i64,
        decimals: u8,
        /// Also accept a JSON string holding a plain decimal ("12.50").
        allow_string: bool,
    },
}

/// What a witness found when it applied a check.
pub mod web_result {
    /// The check held.
    pub const HOLDS: u8 = 1;
    /// The page parsed and the check did not hold.
    pub const DOES_NOT_HOLD: u8 = 2;
    /// The page could not be read the way the check needs (not JSON, duplicate
    /// keys, pointer missing, wrong type, not a plain number...).
    pub const MALFORMED: u8 = 3;
    /// The fetch failed (error status, timeout, too large, not text).
    pub const FETCH_FAILED: u8 = 4;
}

/// What a witness signs: the exact request, what it found and when.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, PartialEq, Eq, Debug, InitSpace)]
pub struct WebStatement {
    pub version: u8,
    #[max_len(200)]
    pub url: String,
    pub check: WebCheck,
    /// Unix time the witness fetched the page.
    pub fetched_at: i64,
    pub http_status: u16,
    /// SHA-256 of the response body.
    pub content_sha256: [u8; 32],
    /// The value found (JSON checks) or the matched text (text checks).
    #[max_len(64)]
    pub extracted: String,
    /// One of `web_result::*`. Only HOLDS can settle a market YES.
    pub result: u8,
}

impl WebStatement {
    pub const DOMAIN: &'static [u8] = b"predicant-witness-statement-v2";
}

/// A registered witness: anyone can run one. Its record is public reputation.
#[account]
#[derive(InitSpace)]
pub struct Witness {
    pub address: [u8; 20],
    pub operator: Pubkey,
    pub bump: u8,
    #[max_len(48)]
    pub name: String,
    #[max_len(120)]
    pub endpoint: String,
    /// Lamports staked (held by this account on top of its rent).
    pub stake: u64,
    pub registered_slot: u64,
    /// Non-zero once the operator asked to withdraw: the witness can't be
    /// listed in new markets, and the stake unlocks at this slot (and not
    /// before `obligations_until`).
    pub unbond_at_slot: u64,
    pub slashed: bool,
    /// Readings it signed that were posted as evidence (claims and
    /// challenges), whatever the market's eventual outcome.
    pub attestations: u64,
    pub last_attested_slot: u64,
    /// The latest moment a market listing this witness may still need its
    /// evidence (close + grace + re-check). Its stake can't be withdrawn
    /// before then, and it keeps counting as a witness for those markets
    /// even while unbonding.
    pub obligations_until: i64,
    /// The furthest ahead (seconds from now) this witness's operator lets a
    /// new market tie up its stake. Markets that would need it longer can't
    /// list it: nobody can lock a witness's stake without its consent.
    pub max_obligation_secs: u32,
}

impl Witness {
    pub const SEED: &'static [u8] = b"witness";
    /// Default horizon when an operator doesn't choose one: 60 days.
    pub const DEFAULT_MAX_OBLIGATION_SECS: u32 = 60 * 86_400;
    pub const REGISTER_DOMAIN: &'static [u8] = b"predicant-witness-register-v1";
    /// Can be listed in a new market.
    pub fn active(&self) -> bool {
        !self.slashed && self.unbond_at_slot == 0
    }
    /// Its signatures count as evidence (for markets that listed it): not
    /// slashed and its stake still locked, even while unbonding.
    pub fn can_attest(&self) -> bool {
        !self.slashed && self.stake > 0
    }
}

/// One witness's own fetch, as submitted with evidence. With the market's URL
/// and check, it rebuilds the exact statement that witness signed. Each
/// witness reports the value it saw (a live number may differ between
/// fetches); only the result has to agree.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, PartialEq, Eq, Debug, InitSpace)]
pub struct Sighting {
    pub fetched_at: i64,
    pub http_status: u16,
    pub content_sha256: [u8; 32],
    #[max_len(64)]
    pub extracted: String,
    pub signature: [u8; 65],
}

/// One witness's part of a settled proof (stored without the signature bytes'
/// interpretation: anyone can re-verify them from the market's rule).
#[derive(AnchorSerialize, AnchorDeserialize, Clone, PartialEq, Eq, Debug, InitSpace)]
pub struct WitnessSighting {
    pub address: [u8; 20],
    pub sighting: Sighting,
}

/// How many Pyth readings settle a price market, and how far apart (seconds
/// after close) they are taken. The market settles on their median, so one
/// unusual print at close can't decide it alone.
pub const PRICE_READINGS: usize = 3;
pub const PRICE_SPACING_SECS: i64 = 30;

/// One reading time of a price market: the feed's first update at or after
/// `close_ts + i * PRICE_SPACING_SECS`.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Default, PartialEq, Debug, InitSpace)]
pub struct PriceAnchor {
    pub posted: bool,
    /// The update's previous publish time is before this reading time, so it is
    /// the feed's first update at or after it: no earlier one can replace it.
    pub canonical: bool,
    pub price: i64,
    pub publish_time: i64,
    /// Until this slot an earlier update may replace the reading; set once,
    /// when the first reading for this time is posted (never restarts), or to
    /// the posting slot for a canonical update.
    pub end_slot: u64,
    pub by: Pubkey,
}

/// A price market's readings, one per reading time (seeds: "readings", market).
#[account]
#[derive(InitSpace)]
pub struct PriceReadings {
    pub market: Pubkey,
    pub bump: u8,
    pub anchors: [PriceAnchor; PRICE_READINGS],
}

impl PriceReadings {
    pub const SEED: &'static [u8] = b"readings";

    pub fn all_posted(&self) -> bool {
        self.anchors.iter().all(|a| a.posted)
    }

    /// Every reading is posted and none can still be replaced.
    pub fn final_at(&self, slot: u64) -> bool {
        self.anchors.iter().all(|a| a.posted && (a.canonical || slot >= a.end_slot))
    }

    /// Index of the median reading (ties broken by reading time).
    pub fn median_index(&self) -> usize {
        let mut idx = [0usize, 1, 2];
        idx.sort_by_key(|&i| (self.anchors[i].price, i));
        idx[PRICE_READINGS / 2]
    }
}

/// The proof that settled a web-proof market, kept on-chain for anyone to check.
#[account]
#[derive(InitSpace)]
pub struct WebProofRecord {
    pub market: Pubkey,
    pub bump: u8,
    /// web_result::HOLDS (claims YES) or web_result::DOES_NOT_HOLD (claims NO).
    pub claim: u8,
    /// Evidence per source, in the order posted (each n − f readings of `claim`).
    #[max_len(3)]
    pub evidence: Vec<SourceEvidence>,
    /// Enough sources (`sources_needed`) have shown the claim; the challenge
    /// window runs from then.
    pub complete: bool,
    pub posted_by: Pubkey,
    pub posted_slot: u64,
    pub posted_ts: i64,
    /// f + 1 listed witnesses saw the opposite when it matters (see
    /// `web::challenge_window`): at least one honest witness disagrees, so the
    /// market settles INVALID. Nothing is forfeited.
    pub challenged: bool,
    pub challenger: Pubkey,
    pub challenged_ts: i64,
    /// Which listed source the challenge's readings came from.
    pub challenge_source: u8,
    #[max_len(5)]
    pub challenge_sightings: Vec<WitnessSighting>,
    /// Appended (older records read it as zero): when enough sources had shown
    /// the claim.
    pub completed_ts: i64,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, PartialEq, Debug, InitSpace)]
pub struct SourceEvidence {
    /// Index into the rule's `sources`.
    pub source: u8,
    #[max_len(4)]
    pub sightings: Vec<WitnessSighting>,
}

impl WebProofRecord {
    /// Earliest and latest fetch times across every posted source.
    pub fn fetched_span(&self) -> Option<(i64, i64)> {
        let all = self.evidence.iter().flat_map(|e| e.sightings.iter().map(|s| s.sighting.fetched_at));
        let v: Vec<i64> = all.collect();
        Some((*v.iter().min()?, *v.iter().max()?))
    }
}

impl WebProofRecord {
    pub const SEED: &'static [u8] = b"webproof";
}

/// Public integrity record of a web source (one per host), moved only by
/// witness-signed evidence.
#[account]
#[derive(InitSpace)]
pub struct WebSource {
    #[max_len(100)]
    pub host: String,
    pub bump: u8,
    /// Markets settled YES by proofs from this source.
    pub proofs: u64,
    /// Reported witness sightings, indexed by `web_result::*` (index 0 unused).
    pub sightings: [u64; 5],
    /// Claims on this source that f + 1 listed witnesses contradicted.
    pub disagreements: u64,
    /// After a market settled YES, a witness later found the value gone or changed.
    pub retractions: u64,
    pub first_seen_slot: u64,
    pub last_seen_slot: u64,
}

impl WebSource {
    pub const SEED: &'static [u8] = b"source";
}

/// Marks a piece of evidence as already counted (one account per statement).
#[account]
#[derive(InitSpace)]
pub struct Receipt {
    pub bump: u8,
}

impl Receipt {
    pub const SEED: &'static [u8] = b"receipt";
}

/// One tag slot: the tag's length, then its bytes zero-padded to 24. An
/// empty slot has length 0.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Default, PartialEq, Eq, Debug, InitSpace)]
pub struct TagSlot {
    pub len: u8,
    pub bytes: [u8; crate::tags::MAX_TAG_LEN],
}

/// A market's tags, set once by its creator (`tag_market`). Every slot sits at
/// a fixed offset, so anyone can find a tag's markets with a memcmp filter on
/// `[len, bytes…]` at `MarketTags::slot_offset(i)` for i = 0, 1, 2.
///
/// Layout (116 bytes): discriminator 0..8, market 8..40, slot i at 40 + 25·i
/// (length byte, then 24 bytes), bump at 115.
#[account]
#[derive(InitSpace)]
pub struct MarketTags {
    pub market: Pubkey,
    pub tags: [TagSlot; crate::tags::MAX_TAGS],
    pub bump: u8,
}

impl MarketTags {
    pub const SEED: &'static [u8] = b"tags";
    /// Byte offset of the market's address in the account.
    pub const MARKET_OFFSET: usize = 8;
    /// Byte offset of slot 0 (its length byte).
    pub const SLOTS_OFFSET: usize = 40;
    pub const SLOT_LEN: usize = 1 + crate::tags::MAX_TAG_LEN;
    /// Account size, discriminator included.
    pub const LEN: usize = 8 + Self::INIT_SPACE;

    /// Byte offset of slot `i`'s length byte; its tag bytes follow.
    pub const fn slot_offset(i: usize) -> usize {
        Self::SLOTS_OFFSET + i * Self::SLOT_LEN
    }

    /// The memcmp bytes that match `tag` (already normalized) in any slot.
    pub fn memcmp_bytes(tag: &str) -> Vec<u8> {
        let mut v = Vec::with_capacity(1 + tag.len());
        v.push(tag.len() as u8);
        v.extend_from_slice(tag.as_bytes());
        v
    }

    /// Normalized tags (at most `MAX_TAGS`) into slots, empty slots last.
    pub fn slots_from(tags: &[String]) -> [TagSlot; crate::tags::MAX_TAGS] {
        let mut slots = [TagSlot::default(); crate::tags::MAX_TAGS];
        for (slot, t) in slots.iter_mut().zip(tags) {
            let b = t.as_bytes();
            let n = b.len().min(crate::tags::MAX_TAG_LEN);
            slot.len = n as u8;
            slot.bytes[..n].copy_from_slice(&b[..n]);
        }
        slots
    }

    /// The tags as strings, in the creator's order (empty slots skipped).
    pub fn tag_strings(&self) -> Vec<String> {
        self.tags
            .iter()
            .filter(|s| s.len > 0)
            .map(|s| String::from_utf8_lossy(&s.bytes[..(s.len as usize).min(crate::tags::MAX_TAG_LEN)]).into_owned())
            .collect()
    }
}

/// Host of an https URL, lowercased: what a WebSource is keyed by.
/// The host of an https URL, lowercased. Refuses anything a URL parser could
/// read differently: credentials (`@`), backslashes, ports other than 443,
/// characters outside a plain host name, IP literals in brackets.
pub fn url_host(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.contains('@') || authority.contains('\\') || rest.contains('\\') {
        return None;
    }
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if port.is_some_and(|p| p != "443") {
        return None;
    }
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '.';
    if host.is_empty() || host.len() > 100 || !host.chars().all(plain) || !host.contains('.') {
        return None;
    }
    Some(host.to_ascii_lowercase())
}

#[cfg(test)]
mod url_tests {
    use super::url_host;

    #[test]
    fn hosts() {
        assert_eq!(url_host("https://statsapi.mlb.com/api?x=1").as_deref(), Some("statsapi.mlb.com"));
        assert_eq!(url_host("https://API.Weather.gov:443/x").as_deref(), Some("api.weather.gov"));
        for bad in ["https://user:pw@evil.com/", "https://good.com:pw@evil.com/", "https://evil.com\\@good.com/",
                    "https://good.com:8443/", "https://[::1]/", "https://localhost/", "http://good.com/", "https://g%6fod.com/"] {
            assert_eq!(url_host(bad), None, "{bad}");
        }
    }
}

pub fn host_hash(host: &str) -> [u8; 32] {
    solana_sha256_hasher::hash(host.as_bytes()).to_bytes()
}

/// The part of a market that defines *what is being predicted*. Its hash is the
/// event id: two markets on the same event share it, whoever created them.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, PartialEq, Eq, Debug)]
pub struct EventSpec {
    pub version: u8,
    pub rule: Rule,
    pub close_ts: i64,
}

impl EventSpec {
    pub fn event_id(&self) -> [u8; 32] {
        let bytes = anchor_lang::prelude::borsh::to_vec(self).expect("serialize");
        solana_sha256_hasher::hash(&bytes).to_bytes()
    }
}

/// Market parameters chosen by the creator (not part of the event id).
#[derive(AnchorSerialize, AnchorDeserialize, Clone, PartialEq, Eq, Debug)]
pub struct MarketParams {
    /// LMSR liquidity parameter in collateral base units.
    pub b: u64,
    /// Opening YES price in basis points (100..=9900).
    pub initial_price_bps: u16,
    /// Trading fee rate in basis points, prediction-market style: a fill of
    /// `shares` at price p pays rate × shares × p × (1 − p) (0..=700; 200 = 0.02).
    /// It goes to the market's liquidity provider (the creator, who funds the
    /// subsidy), less the keeper's share.
    pub fee_bps: u16,
    /// Slots each batch collects orders for before it can be cleared (5..=150).
    pub batch_slots: u16,
    /// Slots after an observation during which an earlier reading can replace it.
    pub challenge_slots: u32,
    /// Paid to whoever posts the deciding observation, at settlement.
    pub keeper_bounty: u64,
    /// The most collateral the vault may hold (a risk budget); 0 = no cap.
    pub max_vault: u64,
    /// Web-proof markets: paid once to each listed witness for a timely
    /// signed reading of any result (including failures), from a budget of
    /// n × witness_fee the creator funds at opening.
    pub witness_fee: u64,
    /// Paid to whoever clears a batch with at least one fill, from a reserve
    /// the creator funds at opening, until the reserve runs out.
    pub clear_reward: u64,
    pub clear_reserve: u64,
    /// Non-refundable fee every order pays when placed, burned at clearing,
    /// so filling a batch with orders that can't fill isn't free (for the
    /// creator either).
    pub order_fee: u64,
}

pub mod status {
    pub const TRADING: u8 = 0;
    pub const OBSERVED: u8 = 1;
    pub const PROPOSED: u8 = 2;
    pub const VOTING: u8 = 3;
    pub const SETTLED: u8 = 4;
}

pub mod outcome {
    pub const NONE: u8 = 0;
    pub const YES: u8 = 1;
    pub const NO: u8 = 2;
    pub const INVALID: u8 = 3;
}

#[account]
#[derive(InitSpace)]
pub struct Market {
    pub version: u8,
    pub bump: u8,
    pub event_id: [u8; 32],
    pub creator: Pubkey,
    pub rule: Rule,
    pub close_ts: i64,
    pub created_ts: i64,
    pub created_slot: u64,

    pub opened: bool,
    pub collateral_mint: Pubkey,
    pub collateral_decimals: u8,
    pub collateral_program: Pubkey,
    pub yes_mint: Pubkey,
    pub no_mint: Pubkey,

    // LMSR state (q includes the virtual opening offset)
    pub b: u64,
    pub q_yes: i128,
    pub q_no: i128,
    pub subsidy: u64,
    pub initial_price_bps: u16,
    /// Shares owed to cleared buyers that have not been minted to them yet.
    pub pending_yes: u64,
    pub pending_no: u64,

    pub fee_bps: u16,
    pub batch_slots: u16,
    pub challenge_slots: u32,
    pub keeper_bounty: u64,
    pub max_vault: u64,
    /// Collateral in the escrow account that belongs to nobody's order
    /// (bounty, bonds, vote stakes). Order escrow is tracked per batch.
    pub escrow_reserved: u64,
    /// Buy limits escrowed in batches that have not been cleared yet.
    pub escrowed_buys: u64,

    // Batches
    pub next_batch_id: u64,
    pub open_batch_close_slot: u64,
    pub open_batch_live: bool,
    pub next_to_clear: u64,

    // Resolution
    pub status: u8,
    pub outcome: u8,
    pub has_observation: bool,
    pub obs_value: i128,
    pub obs_publish_time: i64,
    pub obs_slot: u64,
    pub obs_by: Pubkey,
    pub challenge_end_slot: u64,
    pub settled_slot: u64,

    // Legacy fields from retired Question markets (unused; kept so existing
    // accounts keep their layout).
    pub dispute_round: u8,
    pub proposed_outcome: u8,
    pub current_bond: u64,
    pub vote_commit_end_slot: u64,
    pub vote_reveal_end_slot: u64,
    pub votes: [u64; 4],
    pub total_stake: u64,
    /// Bonds posted on each outcome (indexed by outcome::*).
    pub bond_totals: [u64; 4],
    /// The vote ended in a tie for first place: every stake and bond is returned.
    pub tied: bool,

    // Stats
    pub volume: u64,
    pub trades: u64,

    // Appended (older accounts read these as zero)
    pub witness_fee: u64,
    /// Witness payments not yet made.
    pub witness_budget: u64,
    pub clear_reward: u64,
    /// Clearing rewards not yet paid.
    pub clear_budget: u64,
    pub order_fee: u64,
    /// Web markets: the earliest fetch time among the posted evidence's
    /// readings. Orders placed at or after it are refunded.
    pub obs_first_fetched: i64,
    /// Price markets: when witnesses showed the mint's daily volume meets the
    /// minimum (0 = not yet).
    pub volume_checked_ts: i64,
    /// Price markets: the verified Pyth price recorded at opening (feed
    /// exponent) and its publish time (0 = not yet).
    pub open_price: i64,
    pub open_publish_time: i64,
    /// Version 2 markets: collateral the vault took in through the market's
    /// own instructions (opening subsidy, cleared batches, complete sets), so
    /// a transfer straight into the vault can't use up the vault cap.
    pub vault_tracked: u64,
    /// The YES price averaged over time up to the end of trading (parts per
    /// million; see `invalid`), and the moment it was last brought up to date.
    /// 0 = a market opened before the average existed: INVALID pays half.
    pub price_avg_ppm: u32,
    pub price_avg_ts: i64,
    /// Settled INVALID: what each YES token pays (parts per million; each NO
    /// token pays the rest). Read through `invalid_yes_ppm()`.
    pub invalid_yes_ppm: u32,
    /// When trading stops, if the creator set it earlier than close (0 = at
    /// close, as for every market before this field). Only trading moves:
    /// readings, evidence windows, grace periods and settlement stay keyed
    /// on `close_ts`. Set before opening (`set_trading_end`); see `trading_end`.
    pub trading_end_ts: i64,
    /// Web-proof markets: the combined stake (lamports) of the `threshold`
    /// lowest-staked listed witnesses that could attest when the market
    /// opened, the cheapest quorum to corrupt (0 for other markets and
    /// markets opened before the cap).
    pub quorum_stake: u64,
    /// The most collateral the market may hold because of that stake:
    /// `stake_cap::STAKE_CAP_MULTIPLE` × the quorum's stake in dollars, at
    /// $1 a collateral unit (0 = no stake cap). `max_vault` was clamped to it
    /// at opening. An honesty device, not insurance.
    pub stake_cap: u64,
}

impl Market {
    pub const SEED: &'static [u8] = b"market";

    pub fn signer_seeds<'a>(&'a self, bump: &'a [u8; 1]) -> [&'a [u8]; 4] {
        [Self::SEED, self.event_id.as_ref(), self.creator.as_ref(), bump]
    }

    /// What each YES token pays after INVALID, in parts per million (each NO
    /// token pays the rest): the time-averaged closing price, or half for
    /// markets that predate the average.
    pub fn invalid_yes_ppm(&self) -> u32 {
        if self.price_avg_ts == 0 { crate::invalid::HALF_PPM } else { self.invalid_yes_ppm.min(crate::invalid::PPM) }
    }

    /// Fold the price that held since the last update into the average, up to
    /// `now` or the end of trading (`trading_end`, which honours an early
    /// `trading_end_ts`), whichever is earlier: after trading stops the price
    /// can't move, so nothing later counts. Call before the price changes.
    /// Does nothing for markets that predate the average.
    pub fn update_price_avg(&mut self, now: i64) {
        if self.price_avg_ts == 0 {
            return;
        }
        // The average runs to min(now, trading_end): see invalid::fold.
        let spot = crate::invalid::spot_ppm(&self.lmsr());
        (self.price_avg_ppm, self.price_avg_ts) = crate::invalid::fold(self.price_avg_ppm, self.price_avg_ts, spot, now, self.trading_end());
    }

    pub fn lmsr(&self) -> crate::lmsr::State {
        crate::lmsr::State { q_yes: self.q_yes, q_no: self.q_no, b: self.b }
    }

    /// The market's trading fee rate (see `clearing::fee`), paid to its liquidity provider.
    pub fn fee_rate_bps(&self) -> u16 {
        self.fee_bps
    }

    /// The last moment an order can be placed (see `trading_end`).
    pub fn trading_end(&self) -> i64 {
        trading_end(self.close_ts, self.trading_end_ts, &self.rule, self.batch_slots)
    }

    /// The vault balance the vault cap counts: what the market's own
    /// instructions put in (version 2), not what anyone sent to the account.
    pub fn vault_counted(&self, vault_amount: u64) -> u64 {
        if self.version >= 2 { self.vault_tracked } else { vault_amount }
    }
}

/// Seconds before the end of trading when new orders stop, beyond the batch
/// length: a lagging cluster clock can't let anyone trade on a published result.
pub const PRE_CLOSE_HALT_SECS: i64 = 15;

/// Seconds a batch of `batch_slots` slots is assumed to take at most: 0.5 s a
/// slot, 2.5 times the nominal 200 ms.
pub fn batch_secs_bound(batch_slots: u16) -> i64 {
    (batch_slots as i64 + 1) / 2
}

/// When orders stop: early enough that the last batch has finished
/// collecting (see `batch_secs_bound`) before trading ends, so no batch
/// straddles it. Trading ends at close, at the creator's `trading_end_ts` if
/// set and earlier (a game's start, say: most of what a market maker loses
/// goes to traders who know more just before the result), or for a
/// final-result web market at `observe_after` if earlier: from then a final
/// result may already be published, so nobody may still be trading.
pub fn trading_end(close_ts: i64, trading_end_ts: i64, rule: &Rule, batch_slots: u16) -> i64 {
    let mut end = close_ts;
    if trading_end_ts > 0 {
        end = end.min(trading_end_ts);
    }
    if let Rule::WebProof { mode: WebMode::FinalResult, observe_after, .. } = rule {
        // 0: a market created before observe_after was required here.
        if *observe_after > 0 {
            end = end.min(*observe_after);
        }
    }
    end - PRE_CLOSE_HALT_SECS - batch_secs_bound(batch_slots)
}

pub mod side {
    pub const YES: u8 = 1;
    pub const NO: u8 = 2;
}

pub mod order_state {
    pub const PENDING: u8 = 0;
    pub const FILLED: u8 = 1;
    pub const EXCLUDED: u8 = 2;
    pub const CLAIMED: u8 = 3;
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug, InitSpace)]
pub struct Order {
    pub owner: Pubkey,
    /// side::YES or side::NO
    pub side: u8,
    pub is_buy: bool,
    pub shares: u64,
    /// Buy: the most collateral this order may spend, fee included (this amount is escrowed).
    /// Sell: the least collateral this order must receive, after the fee.
    pub limit: u64,
    pub state: u8,
    /// After clearing: collateral paid (buy) or received before fee (sell).
    pub amount: u64,
    pub fee: u64,
}

pub const MAX_ORDERS: usize = 32;

pub mod batch_status {
    pub const OPEN: u8 = 0;
    pub const CLEARED: u8 = 1;
}

#[account]
#[derive(InitSpace)]
pub struct Batch {
    pub market: Pubkey,
    pub id: u64,
    pub bump: u8,
    pub opened_by: Pubkey,
    pub open_slot: u64,
    pub close_slot: u64,
    pub status: u8,
    pub cleared_slot: u64,
    pub cleared_by: Pubkey,
    /// Price paid per YES / NO share in this batch, scaled by 1e12 (0 if the group was empty).
    pub price_yes_e12: u64,
    pub price_no_e12: u64,
    pub claimed: u8,
    #[max_len(32)]
    pub orders: Vec<Order>,
    /// Placement fees paid into escrow by this batch's orders; burned when the
    /// batch clears (filled or not), so nobody, the creator included, gets
    /// them back.
    pub order_fees: u64,
    /// Unix time of the latest order placed in this batch.
    pub last_order_ts: i64,
}

impl Batch {
    pub const SEED: &'static [u8] = b"batch";
}


#[cfg(test)]
mod trading_end_tests {
    use super::*;

    fn web(mode: WebMode, observe_after: i64) -> Rule {
        Rule::WebProof {
            sources: vec![],
            sources_needed: 1,
            witnesses: vec![[0; 20]],
            threshold: 1,
            max_age_secs: 300,
            grace_secs: 3_600,
            mode,
            observe_after,
        }
    }

    #[test]
    fn trading_stops_a_halt_and_one_batch_before_the_end() {
        // 10 slots: at most 5.5 s (0.5 s a slot, rounded up).
        assert_eq!(batch_secs_bound(10), 5);
        assert_eq!(batch_secs_bound(150), 75);
        let close = 100_000;
        assert_eq!(trading_end(close, 0, &web(WebMode::BeforeDeadline, 0), 10), close - PRE_CLOSE_HALT_SECS - 5);
    }

    #[test]
    fn a_final_result_market_stops_at_observe_after() {
        let close = 100_000;
        assert_eq!(trading_end(close, 0, &web(WebMode::FinalResult, 90_000), 10), 90_000 - PRE_CLOSE_HALT_SECS - 5);
        // observe_after after close: close still ends it.
        assert_eq!(trading_end(close, 0, &web(WebMode::FinalResult, 110_000), 10), close - PRE_CLOSE_HALT_SECS - 5);
        // Before-deadline markets read before close; observe_after doesn't end trading.
        assert_eq!(trading_end(close, 0, &web(WebMode::BeforeDeadline, 90_000), 10), close - PRE_CLOSE_HALT_SECS - 5);
        // 0: a market from before observe_after was required trades to close.
        assert_eq!(trading_end(close, 0, &web(WebMode::FinalResult, 0), 10), close - PRE_CLOSE_HALT_SECS - 5);
        // A creator's earlier end of trading wins; a later one (or 0) changes nothing.
        assert_eq!(trading_end(close, 80_000, &web(WebMode::BeforeDeadline, 0), 10), 80_000 - PRE_CLOSE_HALT_SECS - 5);
        assert_eq!(trading_end(close, 80_000, &web(WebMode::FinalResult, 90_000), 10), 80_000 - PRE_CLOSE_HALT_SECS - 5);
        assert_eq!(trading_end(close, 95_000, &web(WebMode::FinalResult, 90_000), 10), 90_000 - PRE_CLOSE_HALT_SECS - 5);
        assert_eq!(trading_end(close, close + 1, &web(WebMode::BeforeDeadline, 0), 10), close - PRE_CLOSE_HALT_SECS - 5);
    }
}
