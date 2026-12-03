//! Badges (programs/predicant-badges): progress from the events this gateway
//! already indexes, and claim transactions.
//!
//! - On-chain badges (Called It, Market Maker, Witness) are proven by
//!   Predicant's own accounts; the gateway only finds them and builds the claim.
//! - Attested badges rest on history that no longer exists as accounts
//!   (Predicant closes batches once their orders are delivered). The gateway
//!   computes them from program events and signs a short voucher with the
//!   attester key (`PREDICANT_BADGE_ATTESTER_KEYPAIR`). The voucher's evidence
//!   hash commits to the transaction signatures it rests on, listed in the
//!   response so anyone can check them against the chain.
//!
//! Every computation here is deterministic over the chain's history (earliest
//! evidence first), so another gateway replaying the same chain reaches the
//! same evidence and hash.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::OnceLock;

use anchor_lang::prelude::Pubkey;
use anchor_lang::solana_program::instruction::Instruction;
use axum::extract::{Path, State};
use axum::Json;
use predicant_badges::catalog::{self, Badge, Proof};
use predicant_badges::{client as bclient, voucher};
use predicant_sdk::events::Event;
use predicant_sdk::{ix, outcome, pda, status, tx, Market, Rule};
use serde::Deserialize;
use serde_json::{json, Value};
use solana_keypair::Keypair;
use solana_signer::Signer;

use crate::api::{key, ApiError, R};
use crate::state::{Cache, Shared};
use crate::trades::{Status, Trade};

// ---------------------------------------------------------------- the attester key

static ATTESTER: OnceLock<Option<Keypair>> = OnceLock::new();

/// Load the attester key from `PREDICANT_BADGE_ATTESTER_KEYPAIR`: a keypair
/// file's path, or its JSON contents. Returns its public key (never the key).
pub fn init_attester_from_env() -> anyhow::Result<Option<Pubkey>> {
    let kp = match std::env::var("PREDICANT_BADGE_ATTESTER_KEYPAIR") {
        Ok(v) if !v.trim().is_empty() => Some(parse_keypair(&v)?),
        _ => None,
    };
    let pk = kp.as_ref().map(|k| k.pubkey());
    let _ = ATTESTER.set(kp);
    Ok(pk)
}

fn parse_keypair(v: &str) -> anyhow::Result<Keypair> {
    let v = v.trim();
    if v.starts_with('[') {
        let bytes: Vec<u8> = serde_json::from_str(v).map_err(|_| anyhow::anyhow!("PREDICANT_BADGE_ATTESTER_KEYPAIR is not a keypair"))?;
        return Keypair::try_from(bytes.as_slice()).map_err(|_| anyhow::anyhow!("PREDICANT_BADGE_ATTESTER_KEYPAIR is not a keypair"));
    }
    predicant_sdk::tx::load_keypair(std::path::Path::new(v)).map_err(|e| anyhow::anyhow!(e))
}

fn attester() -> Option<&'static Keypair> {
    ATTESTER.get().and_then(|k| k.as_ref())
}

// ---------------------------------------------------------------- categories

/// The categories the badges count.
pub const CATEGORIES: [&str; 3] = ["sports", "weather", "crypto"];

/// A market's categories (`crypto`, `weather`, `sports`). The one place
/// categories come from: the market's on-chain tags when it carries any of
/// these (`tags` is `Cache::market_tags(&market)`: lowercase, up to three,
/// empty when untagged), otherwise derived from its rule.
pub fn market_categories(m: &Market, tags: &[String]) -> Vec<String> {
    categories_of(&m.rule, tags)
}

fn categories_of(rule: &Rule, tags: &[String]) -> Vec<String> {
    let tagged: Vec<String> = CATEGORIES.iter().filter(|c| tags.iter().any(|t| t == *c)).map(|c| c.to_string()).collect();
    if !tagged.is_empty() {
        return tagged;
    }
    rule_categories(rule)
}

/// A market's on-chain tags. Market tags land on a separate branch
/// (`Cache::market_tags(&Pubkey) -> &[String]`); until the two merge this
/// returns none, and after the merge it becomes `c.market_tags(k)`.
fn tags_of<'a>(_c: &'a Cache, _k: &Pubkey) -> &'a [String] {
    &[]
}

/// Categories from a market's rule: price markets are crypto; web markets by
/// their sources' hosts (weather services, sports leagues and scores).
fn rule_categories(rule: &Rule) -> Vec<String> {
    match rule {
        Rule::PythPrice { .. } => vec!["crypto".into()],
        Rule::WebProof { sources, .. } => {
            let mut out: Vec<String> = vec![];
            for s in sources {
                let Some(host) = predicant::state::url_host(&s.url) else { continue };
                let c = if host == "weather.gov" || host.ends_with(".weather.gov") || host.contains("open-meteo") {
                    Some("weather")
                } else if ["espn", "mlb", "nhl", "nba", "nfl"].iter().any(|k| host.split('.').any(|label| label.contains(k))) {
                    Some("sports")
                } else {
                    None
                };
                if let Some(c) = c {
                    if !out.iter().any(|x| x == c) {
                        out.push(c.into());
                    }
                }
            }
            out
        }
        _ => vec![],
    }
}

// ---------------------------------------------------------------- rules

pub const REGULAR_TIERS: [u64; 3] = [10, 50, 250];
/// Collateral moved by filled orders, in whole dollars (6-decimal tokens).
pub const HIGH_ROLLER_TIERS: [u64; 3] = [100, 1_000, 10_000];
pub const LONG_SHOT_BELOW: f64 = 0.20;
pub const SURE_THING_ABOVE: f64 = 0.80;
pub const SURE_THING_WINS: usize = 5;
pub const CONTRARIAN_AT_MOST: f64 = 0.25;
pub const HAT_TRICK_STREAK: usize = 3;
pub const POLYMATH_CATEGORIES: [&str; 3] = ["sports", "weather", "crypto"];
/// How long a voucher is valid for (the program allows at most an hour).
pub const VOUCHER_SECS: i64 = 600;

/// What each badge asks for, in plain words.
pub fn description(id: u8) -> &'static str {
    match id {
        catalog::CALLED_IT => "Hold winning shares of a market that settled YES or NO. Claim it before you cash them in.",
        catalog::MARKET_MAKER => "Create a market that settled YES or NO.",
        catalog::WITNESS => "Run a registered witness that hasn't been slashed.",
        catalog::FIRST_PREDICTION => "Have your first order filled.",
        catalog::REGULAR => "Have 10, 50 or 250 orders filled.",
        catalog::HIGH_ROLLER => "Trade $100, $1,000 or $10,000 in filled orders.",
        catalog::LONG_SHOT => "Buy a side for under 20¢ that goes on to win.",
        catalog::SURE_THING => "Win five markets where you bought above 80¢.",
        catalog::HAT_TRICK => "Win three markets in a row.",
        catalog::POLYMATH => "Trade on sports, weather and crypto markets.",
        catalog::EARLY_BIRD => "Be in the first batch to fill in a new market.",
        catalog::CONTRARIAN => "Bet against a 75% favourite and win.",
        catalog::KEEPER => "Clear a batch of orders.",
        catalog::SETTLER => "Post the reading or evidence that decided a market.",
        _ => "",
    }
}

/// One market as the badge rules see it.
#[derive(Clone, Debug, Default)]
pub struct MarketFacts {
    /// 1 YES, 2 NO, 3 INVALID, 0 not settled.
    pub outcome: u8,
    pub settled_slot: u64,
    pub settle_signature: String,
    pub categories: Vec<String>,
    /// Counts toward volume (the gateway's collateral, when it has one).
    pub counts_volume: bool,
}

/// A filled order of the wallet's, oldest first.
#[derive(Clone, Debug)]
pub struct FillFact {
    pub market: String,
    pub batch_id: u64,
    pub side_yes: bool,
    pub buy: bool,
    pub price: f64,
    pub amount: u64,
    pub signature: String,
}

#[derive(Clone, Debug, Default)]
pub struct Inputs {
    pub fills: Vec<FillFact>,
    pub markets: HashMap<String, MarketFacts>,
    /// Market → the first batch id with any fill.
    pub first_filled_batch: HashMap<String, u64>,
    /// Signatures of batches this wallet cleared, oldest first.
    pub cleared: Vec<String>,
    /// Signatures of settlements whose deciding reading or evidence this wallet posted.
    pub settled: Vec<String>,
}

/// Progress toward one (badge, tier).
#[derive(Clone, Debug, PartialEq)]
pub struct Progress {
    pub badge: u8,
    pub tier: u8,
    pub current: u64,
    pub target: u64,
    pub unit: &'static str,
    /// Transaction signatures the badge rests on (attested), earliest first.
    pub evidence: Vec<String>,
    /// Predicant accounts the claim passes (on-chain).
    pub proof: Vec<Pubkey>,
}

impl Progress {
    pub fn eligible(&self) -> bool {
        self.current >= self.target
    }
}

fn won(f: &FillFact, m: &MarketFacts) -> bool {
    f.buy && ((f.side_yes && m.outcome == outcome::YES) || (!f.side_yes && m.outcome == outcome::NO))
}

/// Attested badges from the wallet's history.
pub fn attested_progress(i: &Inputs) -> Vec<Progress> {
    let mut out = vec![];
    let p = |badge, tier, current, target, unit, evidence: Vec<String>| Progress { badge, tier, current, target, unit, evidence, proof: vec![] };
    let n = i.fills.len() as u64;
    let sigs = |k: usize| i.fills.iter().take(k).map(|f| f.signature.clone()).collect::<Vec<_>>();

    out.push(p(catalog::FIRST_PREDICTION, catalog::NONE, n.min(1), 1, "orders", sigs(1)));
    for (t, need) in REGULAR_TIERS.iter().enumerate() {
        out.push(p(catalog::REGULAR, t as u8 + 1, n.min(*need), *need, "orders", sigs(*need as usize)));
    }

    // Volume: dollars of collateral moved by filled orders.
    for (t, need) in HIGH_ROLLER_TIERS.iter().enumerate() {
        let target = need * 1_000_000;
        let mut total = 0u64;
        let mut ev = vec![];
        for f in &i.fills {
            if !i.markets.get(&f.market).map(|m| m.counts_volume).unwrap_or(false) {
                continue;
            }
            if total >= target {
                break;
            }
            total = total.saturating_add(f.amount);
            ev.push(f.signature.clone());
        }
        out.push(p(catalog::HIGH_ROLLER, t as u8 + 1, total.min(target) / 1_000_000, *need, "dollars", if total >= target { ev } else { vec![] }));
    }

    // A winning buy at a price band (first one found), with the settlement.
    let first_win = |pred: &dyn Fn(f64) -> bool| -> Option<Vec<String>> {
        i.fills.iter().find_map(|f| {
            let m = i.markets.get(&f.market)?;
            (won(f, m) && f.price > 0.0 && pred(f.price)).then(|| vec![f.signature.clone(), m.settle_signature.clone()])
        })
    };
    let one = |badge, ev: Option<Vec<String>>| p(badge, catalog::NONE, ev.is_some() as u64, 1, "wins", ev.unwrap_or_default());
    out.push(one(catalog::LONG_SHOT, first_win(&|x| x < LONG_SHOT_BELOW)));
    out.push(one(catalog::CONTRARIAN, first_win(&|x| x <= CONTRARIAN_AT_MOST)));

    // Sure Thing: distinct markets won with a buy above 80¢.
    let mut seen = HashSet::new();
    let mut ev = vec![];
    for f in &i.fills {
        let Some(m) = i.markets.get(&f.market) else { continue };
        if f.price > SURE_THING_ABOVE && won(f, m) && seen.insert(f.market.clone()) && seen.len() <= SURE_THING_WINS {
            ev.push(f.signature.clone());
            ev.push(m.settle_signature.clone());
        }
    }
    let k = seen.len().min(SURE_THING_WINS) as u64;
    out.push(p(catalog::SURE_THING, catalog::NONE, k, SURE_THING_WINS as u64, "wins", if k as usize >= SURE_THING_WINS { ev } else { vec![] }));

    // Hat Trick: markets the wallet bought into, in order of settlement; the
    // side it bought more shares of is its call. Three right in a row.
    let mut calls: BTreeMap<String, (f64, f64, String)> = BTreeMap::new();
    for f in i.fills.iter().filter(|f| f.buy) {
        let e = calls.entry(f.market.clone()).or_insert((0.0, 0.0, f.signature.clone()));
        let shares = if f.price > 0.0 { f.amount as f64 / f.price } else { 0.0 };
        if f.side_yes { e.0 += shares } else { e.1 += shares }
    }
    let mut settled: Vec<(&String, &MarketFacts, &(f64, f64, String))> = calls
        .iter()
        .filter_map(|(k, c)| i.markets.get(k).filter(|m| m.outcome == outcome::YES || m.outcome == outcome::NO).map(|m| (k, m, c)))
        .collect();
    settled.sort_by(|a, b| (a.1.settled_slot, a.0).cmp(&(b.1.settled_slot, b.0)));
    let (mut best, mut run, mut ev, mut run_ev) = (0usize, 0usize, vec![], vec![]);
    for (_, m, (yes, no, sig)) in settled {
        let right = (m.outcome == outcome::YES && yes > no) || (m.outcome == outcome::NO && no > yes);
        if right {
            run += 1;
            run_ev.push(sig.clone());
            run_ev.push(m.settle_signature.clone());
            if run > best {
                best = run;
                if best == HAT_TRICK_STREAK {
                    ev = run_ev.clone();
                }
            }
        } else {
            run = 0;
            run_ev.clear();
        }
    }
    let k = best.min(HAT_TRICK_STREAK) as u64;
    out.push(p(catalog::HAT_TRICK, catalog::NONE, k, HAT_TRICK_STREAK as u64, "in a row", ev));

    // Polymath: one filled order in each category.
    let mut ev = vec![];
    for c in POLYMATH_CATEGORIES {
        if let Some(f) = i.fills.iter().find(|f| i.markets.get(&f.market).map(|m| m.categories.iter().any(|x| x == c)).unwrap_or(false)) {
            ev.push(f.signature.clone());
        }
    }
    let k = ev.len() as u64;
    out.push(p(catalog::POLYMATH, catalog::NONE, k, POLYMATH_CATEGORIES.len() as u64, "kinds of market", if k == 3 { ev } else { vec![] }));

    // Early Bird: a fill in a market's first batch with any fill.
    let eb = i.fills.iter().find(|f| i.first_filled_batch.get(&f.market) == Some(&f.batch_id)).map(|f| vec![f.signature.clone()]);
    out.push(p(catalog::EARLY_BIRD, catalog::NONE, eb.is_some() as u64, 1, "markets", eb.unwrap_or_default()));

    out.push(p(catalog::KEEPER, catalog::NONE, i.cleared.len().min(1) as u64, 1, "batches", i.cleared.iter().take(1).cloned().collect()));
    out.push(p(catalog::SETTLER, catalog::NONE, i.settled.len().min(1) as u64, 1, "markets", i.settled.iter().take(1).cloned().collect()));
    out
}

/// Gather the inputs for `owner` from the gateway's cache.
pub fn inputs(c: &Cache, owner: &Pubkey, collateral: Option<Pubkey>) -> Inputs {
    let me = owner.to_string();
    let mut i = Inputs::default();
    let mut first: HashMap<String, u64> = HashMap::new();
    let rows: &[Trade] = c.trades.rows();
    for t in rows.iter().filter(|t| t.status == Status::Filled) {
        let e = first.entry(t.market.clone()).or_insert(t.batch_id);
        *e = (*e).min(t.batch_id);
        if t.trader == me {
            i.fills.push(FillFact {
                market: t.market.clone(),
                batch_id: t.batch_id,
                side_yes: t.side == "yes",
                buy: t.action == "buy",
                price: t.price.unwrap_or(0.0),
                amount: t.amount.unwrap_or(0),
                signature: t.signature.clone(),
            });
        }
    }
    i.first_filled_batch = first;
    for (k, m) in &c.markets {
        i.markets.insert(
            k.to_string(),
            MarketFacts {
                outcome: if m.status == status::SETTLED { m.outcome } else { 0 },
                settled_slot: m.settled_slot,
                settle_signature: String::new(),
                categories: market_categories(m, tags_of(c, k)),
                counts_volume: collateral.map(|c| c == m.collateral_mint).unwrap_or(true),
            },
        );
    }
    for e in &c.events {
        match &e.event {
            Event::BatchCleared(b) if b.keeper == *owner => i.cleared.push(e.signature.clone()),
            Event::Settled(s) => {
                if let Some(m) = i.markets.get_mut(&s.market.to_string()) {
                    m.settle_signature = e.signature.clone();
                    if m.settled_slot == 0 {
                        m.settled_slot = e.slot;
                    }
                }
                if s.bounty_to == *owner && s.bounty_to != Pubkey::default() {
                    i.settled.push(e.signature.clone());
                }
            }
            _ => {}
        }
    }
    i
}

/// On-chain badges the cache can see: Market Maker and Witness (Called It
/// needs token balances: `called_it_candidates`).
pub fn onchain_from_cache(c: &Cache, owner: &Pubkey) -> Vec<Progress> {
    let mut made: Vec<&Pubkey> = c
        .markets
        .iter()
        .filter(|(_, m)| m.creator == *owner && m.status == status::SETTLED && (m.outcome == outcome::YES || m.outcome == outcome::NO))
        .map(|(k, _)| k)
        .collect();
    made.sort();
    let w = c.witnesses.iter().find(|w| w.operator == *owner && w.active() && w.stake > 0);
    let one = |badge, proof: Option<Vec<Pubkey>>, unit| Progress {
        badge,
        tier: catalog::NONE,
        current: proof.is_some() as u64,
        target: 1,
        unit,
        evidence: vec![],
        proof: proof.unwrap_or_default(),
    };
    vec![
        one(catalog::MARKET_MAKER, made.first().map(|k| vec![**k]), "markets"),
        one(catalog::WITNESS, w.map(|w| vec![pda::witness(&w.address)]), "witnesses"),
    ]
}

/// Settled YES/NO markets and the owner's token account on the winning side.
pub fn called_it_candidates(c: &Cache, owner: &Pubkey) -> Vec<(Pubkey, Pubkey, u8)> {
    let mut v: Vec<(Pubkey, Pubkey, u8)> = c
        .markets
        .iter()
        .filter_map(|(k, m)| {
            if m.status != status::SETTLED {
                return None;
            }
            let mint = match m.outcome {
                outcome::YES => m.yes_mint,
                outcome::NO => m.no_mint,
                _ => return None,
            };
            Some((*k, pda::outcome_ata(owner, &mint), m.collateral_decimals))
        })
        .collect();
    v.sort();
    v
}

fn token_amount(data: &[u8]) -> u64 {
    if data.len() >= 72 { u64::from_le_bytes(data[64..72].try_into().unwrap()) } else { 0 }
}

// ---------------------------------------------------------------- the view

struct Owned {
    claimed: bool,
    held: bool,
}

/// Everything for one wallet: progress, claimable and owned badges.
async fn compute(st: &Shared, owner: &Pubkey) -> Result<(Vec<Progress>, HashMap<(u8, u8), Owned>, Option<Pubkey>), ApiError> {
    let (mut progress, candidates) = {
        let c = st.cache.read().await;
        let mut p = onchain_from_cache(&c, owner);
        p.extend(attested_progress(&inputs(&c, owner, st.cfg.collateral_mint)));
        (p, called_it_candidates(&c, owner))
    };
    // Called It: the first settled market where the wallet holds a whole winning share.
    let mut called = None;
    for chunk in candidates.chunks(100) {
        let keys: Vec<Pubkey> = chunk.iter().map(|(_, a, _)| *a).collect();
        for ((market, ata, dec), acc) in chunk.iter().zip(st.rpc.multiple_accounts(&keys).await?) {
            if called.is_none() && acc.map(|a| token_amount(&a.data) >= 10u64.pow(*dec as u32)).unwrap_or(false) {
                called = Some(vec![*market, *ata]);
            }
        }
        if called.is_some() {
            break;
        }
    }
    progress.insert(0, Progress {
        badge: catalog::CALLED_IT,
        tier: catalog::NONE,
        current: called.is_some() as u64,
        target: 1,
        unit: "markets",
        evidence: vec![],
        proof: called.unwrap_or_default(),
    });

    // Receipts and token accounts for every (badge, tier), and the config.
    let pairs: Vec<(u8, u8)> = all_pairs();
    let mut keys = vec![bclient::config()];
    for (b, t) in &pairs {
        keys.push(bclient::receipt(*b, *t, owner));
        keys.push(bclient::token_account(*b, *t, owner));
    }
    let accs = st.rpc.multiple_accounts(&keys).await?;
    let config_attester = accs[0].as_ref().filter(|a| a.owner == predicant_badges::ID && a.data.len() >= 40).map(|a| Pubkey::new_from_array(a.data[8..40].try_into().unwrap()));
    let mut owned = HashMap::new();
    for (i, (b, t)) in pairs.iter().enumerate() {
        let r = accs[1 + 2 * i].as_ref();
        let ta = accs[2 + 2 * i].as_ref();
        owned.insert((*b, *t), Owned { claimed: r.is_some(), held: ta.map(|a| token_amount(&a.data) >= 1).unwrap_or(false) });
    }
    Ok((progress, owned, config_attester))
}

fn all_pairs() -> Vec<(u8, u8)> {
    let mut v = vec![];
    for b in &catalog::BADGES {
        if b.tiered {
            for t in [catalog::BRONZE, catalog::SILVER, catalog::GOLD] {
                v.push((b.id, t));
            }
        } else {
            v.push((b.id, catalog::NONE));
        }
    }
    v
}

fn tier_label(t: u8) -> Option<&'static str> {
    catalog::tier_name(t).filter(|n| *n != "none")
}

fn progress_text(p: &Progress) -> String {
    match p.unit {
        "dollars" => format!("${} / ${}", group(p.current), group(p.target)),
        u => format!("{} / {} {u}", p.current, p.target),
    }
}

fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn item(b: &Badge, p: &Progress, o: &Owned, attested_ok: bool, owner: &Pubkey) -> Value {
    let stem = catalog::stem(b, p.tier);
    let eligible = p.eligible();
    let can_claim = eligible && !o.claimed && (b.proof == Proof::OnChain || attested_ok);
    let state = if o.held {
        "owned"
    } else if o.claimed {
        "burned"
    } else if can_claim {
        "claimable"
    } else {
        "locked"
    };
    let mint = bclient::mint(b.id, p.tier, owner);
    json!({
        "id": b.id,
        "slug": b.slug,
        "name": b.name,
        "tier": tier_label(p.tier),
        "proof": if b.proof == Proof::OnChain { "on-chain" } else { "attested" },
        "description": description(b.id),
        "image": format!("/badges/{stem}.png"),
        "metadata": format!("/badges/{stem}.json"),
        "progress": {"current": p.current, "target": p.target, "unit": p.unit, "text": progress_text(p)},
        "eligible": eligible,
        "state": state,
        "mint": mint.to_string(),
        "token_account": bclient::token_account(b.id, p.tier, owner).to_string(),
        "receipt": bclient::receipt(b.id, p.tier, owner).to_string(),
        "evidence": if eligible { json!(p.evidence) } else { json!([]) },
    })
}

/// GET /v1/badges/{owner}
pub async fn get(State(st): State<Shared>, Path(owner): Path<String>) -> R {
    let o = key(&owner)?;
    let (progress, owned, config_attester) = compute(&st, &o).await?;
    let ours = attester().map(|k| k.pubkey());
    let attested_ok = ours.is_some() && ours == config_attester;
    let mut items = vec![];
    let none = Owned { claimed: false, held: false };
    for p in &progress {
        let Some(b) = catalog::badge(p.badge) else { continue };
        let held = owned.get(&(p.badge, p.tier)).unwrap_or(&none);
        items.push(item(b, p, held, attested_ok, &o));
    }
    let claimable = items.iter().filter(|v| v["state"] == "claimable").count();
    let owned_n = items.iter().filter(|v| v["state"] == "owned").count();
    Ok(Json(json!({
        "owner": owner,
        "program_id": predicant_badges::ID.to_string(),
        "attester": ours.map(|k| k.to_string()),
        "attested_available": attested_ok,
        "claimable": claimable,
        "owned": owned_n,
        "badges": items,
    })))
}

// ---------------------------------------------------------------- claim

#[derive(Deserialize)]
pub struct ClaimBody {
    pub owner: String,
    /// Slug (`regular`) or id.
    pub badge: String,
    /// `bronze`, `silver` or `gold` for tiered badges.
    #[serde(default)]
    pub tier: Option<String>,
}

/// The instructions of an attested claim: the ed25519 check, then the claim.
pub fn attested_instructions(attester: &Keypair, owner: &Pubkey, badge: u8, tier: u8, evidence_sigs: &[String], expiry: i64) -> (Vec<Instruction>, [u8; 32]) {
    let evidence = voucher::evidence_hash(badge, tier, owner, evidence_sigs);
    let msg = voucher::message(&predicant_badges::ID, badge, tier, owner, &evidence, expiry);
    let sig: [u8; 64] = attester.sign_message(&msg).as_ref().try_into().expect("64-byte signature");
    (vec![bclient::ed25519_instruction(&attester.pubkey(), &sig, &msg), bclient::claim_attested(owner, badge, tier, evidence, expiry)], evidence)
}

pub fn resolve_badge(badge: &str, tier: Option<&str>) -> Result<(&'static Badge, u8), ApiError> {
    let b = catalog::by_slug(badge)
        .or_else(|| badge.parse::<u8>().ok().and_then(catalog::badge))
        .ok_or_else(|| ApiError::bad_request(format!("no badge called {badge}")))?;
    let t = match tier {
        Some(t) => catalog::tier_by_name(t).ok_or_else(|| ApiError::bad_request(format!("no tier called {t}")))?,
        None => catalog::NONE,
    };
    if !catalog::tier_ok(b, t) {
        return Err(ApiError::bad_request(if b.tiered {
            format!("{} needs a tier: bronze, silver or gold", b.name)
        } else {
            format!("{} has no tiers", b.name)
        }));
    }
    Ok((b, t))
}

pub async fn build_claim(st: &Shared, body: ClaimBody) -> R {
    let o = key(&body.owner)?;
    let (b, tier) = resolve_badge(&body.badge, body.tier.as_deref())?;
    let (progress, owned, config_attester) = compute(st, &o).await?;
    let p = progress.iter().find(|p| p.badge == b.id && p.tier == tier).ok_or_else(|| ApiError::bad_request("unknown badge"))?;
    if owned.get(&(b.id, tier)).map(|x| x.claimed).unwrap_or(false) {
        return Err(ApiError::bad_request("This badge was already minted for this wallet. Each badge can be minted once."));
    }
    if !p.eligible() {
        return Err(ApiError::bad_request(format!("Not earned yet: {}.", progress_text(p))));
    }
    let mut ixs = vec![ix::compute_limit(300_000)];
    let mut extra = json!({});
    match b.proof {
        Proof::OnChain => ixs.push(bclient::claim_onchain(&o, b.id, &p.proof)),
        Proof::Attested => {
            let a = attester().ok_or_else(|| ApiError::bad_request("This gateway can't vouch for badges (no attester key)."))?;
            if config_attester != Some(a.pubkey()) {
                return Err(ApiError::bad_request("The badge program doesn't accept this gateway's vouchers right now."));
            }
            let now = chain_now(st).await?;
            let expiry = now + VOUCHER_SECS;
            let (v, hash) = attested_instructions(a, &o, b.id, tier, &p.evidence, expiry);
            ixs.extend(v);
            extra = json!({"evidence": {"signatures": p.evidence, "hash": hex::encode(hash)}, "expiry": expiry, "attester": a.pubkey().to_string()});
        }
    }
    let (blockhash, _) = st.rpc.latest_blockhash().await?;
    let txb64 = tx::unsigned_base64(&ixs, &o, blockhash);
    let name = catalog::display_name(b, tier);
    let mut v = json!({
        "transaction": txb64,
        "transactions": [txb64],
        "blockhash": blockhash.to_string(),
        "message": format!("Mint your {name} badge. You pay the network fee and a little rent."),
        "owner": o.to_string(),
        "badge": b.slug,
        "badge_id": b.id,
        "tier": tier_label(tier),
        "program_id": predicant_badges::ID.to_string(),
        "mint": bclient::mint(b.id, tier, &o).to_string(),
        "proof_accounts": p.proof.iter().map(|k| k.to_string()).collect::<Vec<_>>(),
    });
    if let (Some(obj), Some(e)) = (v.as_object_mut(), extra.as_object()) {
        for (k, val) in e {
            obj.insert(k.clone(), val.clone());
        }
    }
    Ok(Json(v))
}

/// POST /v1/tx/claim-badge
pub async fn tx_claim(State(st): State<Shared>, Json(b): Json<ClaimBody>) -> R {
    build_claim(&st, b).await
}

async fn chain_now(st: &Shared) -> Result<i64, ApiError> {
    let sysvar: Pubkey = "SysvarC1ock11111111111111111111111111111111".parse().expect("clock sysvar");
    let a = st.rpc.account(&sysvar).await?.ok_or_else(|| ApiError::bad_request("no clock"))?;
    Ok(i64::from_le_bytes(a.data[32..40].try_into().map_err(|_| ApiError::bad_request("clock"))?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill(market: &str, batch: u64, yes: bool, price: f64, amount: u64, sig: &str) -> FillFact {
        FillFact { market: market.into(), batch_id: batch, side_yes: yes, buy: true, price, amount, signature: sig.into() }
    }

    fn settled(outcome: u8, slot: u64, cat: &str) -> MarketFacts {
        MarketFacts { outcome, settled_slot: slot, settle_signature: format!("settle{slot}"), categories: vec![cat.into()], counts_volume: true }
    }

    fn get(p: &[Progress], badge: u8, tier: u8) -> Progress {
        p.iter().find(|x| x.badge == badge && x.tier == tier).unwrap().clone()
    }

    #[test]
    fn counts_orders_and_volume_with_earliest_evidence() {
        let mut i = Inputs::default();
        i.markets.insert("m".into(), MarketFacts { counts_volume: true, ..Default::default() });
        for k in 0..12 {
            i.fills.push(fill("m", k, true, 0.5, 20_000_000, &format!("s{k}")));
        }
        let p = attested_progress(&i);
        let first = get(&p, catalog::FIRST_PREDICTION, 0);
        assert!(first.eligible());
        assert_eq!(first.evidence, ["s0"]);
        let bronze = get(&p, catalog::REGULAR, catalog::BRONZE);
        assert!(bronze.eligible());
        assert_eq!(bronze.evidence.len(), 10);
        let silver = get(&p, catalog::REGULAR, catalog::SILVER);
        assert_eq!((silver.current, silver.target, silver.eligible()), (12, 50, false));
        // $240 traded: bronze ($100) reached after five fills.
        let hr = get(&p, catalog::HIGH_ROLLER, catalog::BRONZE);
        assert!(hr.eligible());
        assert_eq!(hr.evidence, ["s0", "s1", "s2", "s3", "s4"]);
        assert_eq!(get(&p, catalog::HIGH_ROLLER, catalog::SILVER).current, 240);
        assert!(get(&p, catalog::HIGH_ROLLER, catalog::SILVER).evidence.is_empty());
    }

    #[test]
    fn volume_counts_only_the_gateways_collateral() {
        let mut i = Inputs::default();
        i.markets.insert("junk".into(), MarketFacts { counts_volume: false, ..Default::default() });
        i.fills.push(fill("junk", 0, true, 0.5, 500_000_000, "s"));
        assert_eq!(get(&attested_progress(&i), catalog::HIGH_ROLLER, catalog::BRONZE).current, 0);
    }

    #[test]
    fn long_shot_contrarian_and_sure_thing() {
        let mut i = Inputs::default();
        i.markets.insert("a".into(), settled(outcome::YES, 10, "crypto"));
        i.markets.insert("b".into(), settled(outcome::NO, 11, "crypto"));
        i.fills.push(fill("a", 0, false, 0.10, 1_000_000, "lost-cheap")); // NO lost
        i.fills.push(fill("b", 0, true, 0.15, 1_000_000, "lost-yes"));
        i.fills.push(fill("b", 1, false, 0.22, 1_000_000, "won-at-22"));
        let p = attested_progress(&i);
        assert!(!get(&p, catalog::LONG_SHOT, 0).eligible(), "the cheap buys lost; 22¢ isn't under 20¢");
        let c = get(&p, catalog::CONTRARIAN, 0);
        assert!(c.eligible());
        assert_eq!(c.evidence, ["won-at-22", "settle11"]);
        i.fills.push(fill("a", 3, true, 0.19, 1_000_000, "won-at-19"));
        assert_eq!(get(&attested_progress(&i), catalog::LONG_SHOT, 0).evidence, ["won-at-19", "settle10"]);

        let mut s = Inputs::default();
        for k in 0..5 {
            let m = format!("m{k}");
            s.markets.insert(m.clone(), settled(outcome::YES, k, "sports"));
            s.fills.push(fill(&m, 0, true, 0.85, 1, &format!("buy{k}")));
            // A second winning buy in the same market doesn't count twice.
            s.fills.push(fill(&m, 1, true, 0.9, 1, &format!("again{k}")));
        }
        let st = get(&attested_progress(&s), catalog::SURE_THING, 0);
        assert!(st.eligible());
        assert_eq!(st.evidence.len(), 10);
        assert_eq!(st.evidence[0], "buy0");
        s.fills.retain(|f| f.market != "m4");
        let st = get(&attested_progress(&s), catalog::SURE_THING, 0);
        assert_eq!((st.current, st.eligible()), (4, false));
    }

    #[test]
    fn hat_trick_needs_three_in_a_row_by_settlement() {
        let mut i = Inputs::default();
        // Settled in order: w1 (slot 1), lost (2), w2 (3), w3 (4), w4 (5).
        for (m, o, slot, yes) in [("w1", outcome::YES, 1, true), ("lost", outcome::NO, 2, true), ("w2", outcome::YES, 3, true), ("w3", outcome::NO, 4, false), ("w4", outcome::YES, 5, true)] {
            i.markets.insert(m.into(), settled(o, slot, "crypto"));
            i.fills.push(fill(m, 0, yes, 0.5, 1_000_000, &format!("buy-{m}")));
        }
        let h = get(&attested_progress(&i), catalog::HAT_TRICK, 0);
        assert!(h.eligible());
        assert_eq!(h.evidence, ["buy-w2", "settle3", "buy-w3", "settle4", "buy-w4", "settle5"]);
        // Breaking the run with a loss at slot 4.
        i.markets.insert("w3".into(), settled(outcome::YES, 4, "crypto"));
        let h = get(&attested_progress(&i), catalog::HAT_TRICK, 0);
        assert_eq!((h.current, h.eligible()), (1, false), "win, loss, win, loss, win");
        // INVALID markets don't break or extend a run.
        let mut j = Inputs::default();
        for (m, o, slot) in [("a", outcome::YES, 1), ("void", outcome::INVALID, 2), ("b", outcome::YES, 3), ("c", outcome::YES, 4)] {
            j.markets.insert(m.into(), settled(o, slot, "crypto"));
            j.fills.push(fill(m, 0, true, 0.5, 1_000_000, m));
        }
        assert!(get(&attested_progress(&j), catalog::HAT_TRICK, 0).eligible());
    }

    #[test]
    fn polymath_early_bird_keeper_settler() {
        let mut i = Inputs::default();
        i.markets.insert("s".into(), MarketFacts { categories: vec!["sports".into()], ..Default::default() });
        i.markets.insert("w".into(), MarketFacts { categories: vec!["weather".into()], ..Default::default() });
        i.markets.insert("c".into(), MarketFacts { categories: vec!["crypto".into()], ..Default::default() });
        i.fills.push(fill("s", 3, true, 0.5, 1, "fs"));
        i.fills.push(fill("w", 0, true, 0.5, 1, "fw"));
        i.first_filled_batch.insert("s".into(), 2);
        i.first_filled_batch.insert("w".into(), 0);
        let p = attested_progress(&i);
        assert_eq!(get(&p, catalog::POLYMATH, 0).current, 2);
        assert!(!get(&p, catalog::POLYMATH, 0).eligible());
        assert_eq!(get(&p, catalog::EARLY_BIRD, 0).evidence, ["fw"]);
        assert!(!get(&p, catalog::KEEPER, 0).eligible());
        i.fills.push(fill("c", 7, false, 0.5, 1, "fc"));
        i.cleared.push("clear1".into());
        i.settled.push("settle1".into());
        let p = attested_progress(&i);
        assert_eq!(get(&p, catalog::POLYMATH, 0).evidence, ["fs", "fw", "fc"]);
        assert_eq!(get(&p, catalog::KEEPER, 0).evidence, ["clear1"]);
        assert_eq!(get(&p, catalog::SETTLER, 0).evidence, ["settle1"]);
    }

    #[test]
    fn categories_come_from_the_rule() {
        use predicant_sdk::{SourceSpec, WebCheck, WebMode};
        let web = |urls: &[&str]| Rule::WebProof {
            sources: urls
                .iter()
                .map(|u| SourceSpec { url: u.to_string(), check: WebCheck::TextContains { text: "x".into(), marker: "y".into(), visible: true, case_insensitive: false } })
                .collect(),
            sources_needed: 1,
            witnesses: vec![[0; 20]],
            threshold: 1,
            max_age_secs: 300,
            grace_secs: 3600,
            mode: WebMode::FinalResult,
            observe_after: 0,
        };
        let f = |r: Rule| rule_categories(&r);
        assert_eq!(f(web(&["https://api.weather.gov/stations/KNYC/observations/latest"])), ["weather"]);
        assert_eq!(f(web(&["https://api.open-meteo.com/v1/forecast?x=1"])), ["weather"]);
        assert_eq!(f(web(&["https://site.api.espn.com/apis/x", "https://statsapi.mlb.com/api/v1/game/1"])), ["sports"]);
        assert_eq!(f(web(&["https://www.nhl.com/x", "https://api.weather.gov/x"])), ["sports", "weather"]);
        assert!(f(web(&["https://example.com/x"])).is_empty());
        assert!(f(web(&["https://notweather.gov.example.com/x"])).is_empty());
        let price = Rule::PythPrice {
            feed_id: [0; 32],
            expo: -8,
            mint: Pubkey::default(),
            test: predicant_sdk::PriceTest::Move { bps: 500 },
            max_conf_bps: 100,
            max_delay_secs: 120,
            witnesses: vec![],
            threshold: 1,
        };
        assert_eq!(f(price), ["crypto"]);
    }

    #[test]
    fn tags_decide_categories_when_present_and_the_rule_otherwise() {
        let rule = Rule::PythPrice {
            feed_id: [0; 32],
            expo: -8,
            mint: Pubkey::default(),
            test: predicant_sdk::PriceTest::Move { bps: 500 },
            max_conf_bps: 100,
            max_delay_secs: 120,
            witnesses: vec![],
            threshold: 1,
        };
        let t = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(categories_of(&rule, &[]), ["crypto"]);
        assert_eq!(categories_of(&rule, &t(&["nba", "sports"])), ["sports"]);
        assert_eq!(categories_of(&rule, &t(&["weather", "crypto"])), ["weather", "crypto"]);
        // Tags that aren't categories leave the rule in charge.
        assert_eq!(categories_of(&rule, &t(&["election"])), ["crypto"]);
    }

    #[test]
    fn attested_claim_carries_a_verifiable_voucher() {
        let a = Keypair::new();
        let owner = Pubkey::new_unique();
        let sigs = vec!["sigA".to_string(), "sigB".to_string()];
        let (ixs, hash) = attested_instructions(&a, &owner, catalog::REGULAR, catalog::BRONZE, &sigs, 1_800_000_600);
        assert_eq!(ixs.len(), 2);
        assert_eq!(ixs[0].program_id, voucher::ED25519_PROGRAM);
        assert_eq!(ixs[1].program_id, predicant_badges::ID);
        assert_eq!(hash, voucher::evidence_hash(catalog::REGULAR, catalog::BRONZE, &owner, &sigs));
        let (pk, msg) = voucher::parse_ed25519(&ixs[0].data).unwrap();
        assert_eq!(pk, a.pubkey().to_bytes());
        assert_eq!(msg, voucher::message(&predicant_badges::ID, catalog::REGULAR, catalog::BRONZE, &owner, &hash, 1_800_000_600).as_slice());
        // ed25519 is deterministic: the same key signs the same bytes the same way.
        let sig = a.sign_message(msg);
        assert_eq!(&ixs[0].data[48..112], sig.as_ref());
    }

    #[test]
    fn inputs_come_from_trade_rows_and_events() {
        use crate::state::Indexed;
        use crate::trades::{Clearing, Trade};
        use predicant::events as ev;
        let me = Pubkey::new_unique();
        let other = Pubkey::new_unique();
        let m = Pubkey::new_unique();
        let ms = m.to_string();
        let mut c = Cache::default();
        // Batch 0: only the other trader fills; batch 1: both.
        c.trades.place(Trade::placed(&ms, 0, 0, &other.to_string(), true, true, 1_000_000, 10, Some(100), "o0"));
        c.trades.place(Trade::placed(&ms, 1, 0, &me.to_string(), true, true, 2_000_000, 20, Some(200), "me1"));
        c.trades.place(Trade::placed(&ms, 1, 1, &other.to_string(), false, true, 1_000_000, 21, Some(201), "o1"));
        // A refunded order of mine doesn't count.
        c.trades.place(Trade::placed(&ms, 2, 0, &me.to_string(), true, true, 1_000_000, 30, Some(300), "me2"));
        let clr = |filled, excluded| Clearing { price_yes_e12: 600_000_000_000, price_no_e12: 400_000_000_000, filled, excluded, slot: 5 };
        c.trades.clear(&ms, 0, clr(1, 0), None);
        c.trades.clear(&ms, 1, clr(2, 0), None);
        c.trades.clear(&ms, 2, clr(0, 1), None);
        let cleared = |keeper| Event::BatchCleared(ev::BatchCleared { market: m, batch: m, batch_id: 0, filled: 1, excluded: 0, net_yes: 0, net_no: 0, price_yes_e12: 0, price_no_e12: 0, marginal_yes_e12: 0, volume: 0, fees: 0, keeper, keeper_reward: 0 });
        c.events.push(Indexed { slot: 11, ts: None, event: cleared(other), signature: "clear-other".into() });
        c.events.push(Indexed { slot: 22, ts: None, event: cleared(me), signature: "clear-me".into() });
        c.events.push(Indexed { slot: 40, ts: None, event: Event::Settled(ev::Settled { market: m, outcome: outcome::YES, value: 1, settled_by: other, bounty_to: me, bounty: 1 }), signature: "settle".into() });
        let i = inputs(&c, &me, None);
        assert_eq!(i.fills.len(), 1);
        let f = &i.fills[0];
        assert_eq!((f.batch_id, f.side_yes, f.buy, f.price, f.amount, f.signature.as_str()), (1, true, true, 0.6, 1_200_000, "me1"));
        assert_eq!(i.first_filled_batch.get(&ms), Some(&0));
        assert_eq!(i.cleared, ["clear-me"]);
        assert_eq!(i.settled, ["settle"]);
        let p = attested_progress(&i);
        assert!(get(&p, catalog::FIRST_PREDICTION, 0).eligible());
        assert!(!get(&p, catalog::EARLY_BIRD, 0).eligible(), "batch 0 filled first, without me");
        assert!(get(&p, catalog::KEEPER, 0).eligible());
        assert!(get(&p, catalog::SETTLER, 0).eligible());
    }

    #[test]
    fn gateway_built_claims_pass_the_client_check() {
        use base64::Engine;
        let a = Keypair::new();
        let owner = Keypair::new().pubkey();
        let (v, _) = attested_instructions(&a, &owner, catalog::REGULAR, catalog::BRONZE, &["s".into()], 1_800_000_600);
        let mut ixs = vec![ix::compute_limit(300_000)];
        ixs.extend(v);
        let wire = base64::engine::general_purpose::STANDARD.decode(tx::unsigned_base64(&ixs, &owner, Default::default())).unwrap();
        assert!(predicant_badges::txcheck::check_claim(&wire, &owner, catalog::REGULAR, catalog::BRONZE).is_ok());
        assert!(predicant_badges::txcheck::check_claim(&wire, &owner, catalog::REGULAR, catalog::GOLD).is_err());
        let onchain = [ix::compute_limit(300_000), bclient::claim_onchain(&owner, catalog::WITNESS, &[Pubkey::new_unique()])];
        let wire = base64::engine::general_purpose::STANDARD.decode(tx::unsigned_base64(&onchain, &owner, Default::default())).unwrap();
        assert!(predicant_badges::txcheck::check_claim(&wire, &owner, catalog::WITNESS, 0).is_ok());
    }

    #[test]
    fn badges_resolve_by_slug_or_id_with_tiers() {
        assert_eq!(resolve_badge("regular", Some("gold")).ok().map(|(b, t)| (b.id, t)), Some((catalog::REGULAR, catalog::GOLD)));
        assert_eq!(resolve_badge("1", None).ok().map(|(b, t)| (b.id, t)), Some((catalog::CALLED_IT, 0)));
        assert!(resolve_badge("regular", None).is_err());
        assert!(resolve_badge("keeper", Some("gold")).is_err());
        assert!(resolve_badge("nope", None).is_err());
    }

    #[test]
    fn keypair_from_contents() {
        let k = Keypair::new();
        let json = serde_json::to_string(&k.to_bytes().to_vec()).unwrap();
        assert_eq!(parse_keypair(&json).unwrap().pubkey(), k.pubkey());
        assert!(parse_keypair("[1,2,3]").is_err());
    }
}
