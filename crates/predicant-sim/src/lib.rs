//! Batch-by-batch market model for adversarial simulation of Predicant.
//!
//! Pricing and clearing are the program's own code: `predicant::lmsr` and
//! `predicant::clearing::find_mask`. This crate only adds the bookkeeping the
//! program does in `place_order`, `clear_batch` and `claim_order` (escrow,
//! vault, fee vault, keeper reward, refunds) so every collateral movement can
//! be checked to the base unit.

use anchor_lang::prelude::Pubkey;
pub use predicant::clearing::{self, Clearing};
pub use predicant::lmsr;
pub use predicant::state::{order_state, side, Order};

pub mod legacy_clearing;
pub mod props;
pub mod rng;
pub mod strategies;

/// Collateral and shares use 6 decimals.
pub const DEC: u64 = 1_000_000;
/// The keeper's share of batch fees (the rest goes to the market creator).
pub const KEEPER_SHARE_BPS: u64 = predicant::instructions::trade::KEEPER_SHARE_BPS;
pub const MAX_ORDERS: usize = predicant::state::MAX_ORDERS;

pub const CREATOR: usize = 0;
pub const KEEPER: usize = 1;

pub fn usdc(x: f64) -> u64 {
    (x * DEC as f64).round() as u64
}

pub fn to_usdc(x: i128) -> f64 {
    x as f64 / DEC as f64
}

#[derive(Clone, Debug, Default)]
pub struct Account {
    pub cash: i128,
    pub yes: i128,
    pub no: i128,
}

#[derive(Clone, Debug)]
pub struct Placed {
    pub agent: usize,
    pub order: Order,
}

#[derive(Clone, Debug)]
pub struct BatchResult {
    pub mask: u32,
    pub clearing: Clearing,
    pub placed: Vec<Placed>,
    pub keeper_reward: u128,
    pub creator_fee: u128,
}

impl BatchResult {
    pub fn filled(&self, i: usize) -> bool {
        self.mask & (1u32 << i) == 0
    }
    /// Per-share price paid/received by order i (before fee).
    pub fn per_share(&self, i: usize) -> f64 {
        self.clearing.fills[i].amount as f64 / self.placed[i].order.shares as f64
    }
}

#[derive(Clone, Debug)]
pub struct Market {
    pub st: lmsr::State,
    pub fee_bps: u16,
    pub subsidy: u64,
    pub vault: i128,
    pub escrow: i128,
    pub fee_vault: i128,
    pub yes_supply: i128,
    pub no_supply: i128,
    pub accounts: Vec<Account>,
    pub pending: Vec<Placed>,
    /// Collateral that exists in the model (all accounts + vault + escrow + fee vault).
    pub total: i128,
    pub batches: u64,
    pub violations: Vec<String>,
    pub checks: u64,
    /// Non-refundable placement fee per order (paid into escrow at placement,
    /// moved whole to the creator's fee vault at clearing).
    pub order_fee: u64,
    /// Placement fees collected in the open batch.
    pub batch_order_fees: u64,
    /// Paid to the clearer of a batch with at least one fill, from a reserve the creator funds.
    pub clear_reward: u64,
    pub clear_budget: u64,
}

impl Market {
    /// A market with liquidity `b_usdc` opening at `p_bps`; the creator (agent 0)
    /// deposits the subsidy. Agent 1 is a neutral keeper.
    pub fn new(b_usdc: f64, p_bps: u16, fee_bps: u16) -> Market {
        let b = usdc(b_usdc);
        let (q_yes, q_no, subsidy) = lmsr::opening(b, p_bps);
        let creator = Account { cash: subsidy as i128, ..Default::default() };
        let mut m = Market {
            st: lmsr::State { q_yes, q_no, b },
            fee_bps,
            subsidy,
            vault: 0,
            escrow: 0,
            fee_vault: 0,
            yes_supply: 0,
            no_supply: 0,
            accounts: vec![creator, Account::default()],
            pending: Vec::new(),
            total: subsidy as i128,
            batches: 0,
            violations: Vec::new(),
            checks: 0,
            order_fee: 0,
            batch_order_fees: 0,
            clear_reward: 0,
            clear_budget: 0,
        };
        m.accounts[CREATOR].cash -= subsidy as i128;
        m.vault += subsidy as i128;
        m.check("open");
        m
    }

    /// Set the per-order placement fee.
    pub fn with_order_fee(mut self, fee: u64) -> Market {
        self.order_fee = fee;
        self
    }

    /// The creator funds a clearing reserve of `budget`, paying `reward` per batch with a fill.
    pub fn with_clear_reward(mut self, reward: u64, budget: u64) -> Market {
        self.clear_reward = reward;
        self.clear_budget = budget;
        // The reserve sits in escrow (as escrow_reserved does on chain).
        self.accounts[CREATOR].cash -= budget as i128;
        self.escrow += budget as i128;
        self.check("reserve");
        self
    }

    pub fn add_agent(&mut self, cash: u64) -> usize {
        self.accounts.push(Account { cash: cash as i128, ..Default::default() });
        self.total += cash as i128;
        self.accounts.len() - 1
    }

    pub fn fund(&mut self, agent: usize, cash: u64) {
        self.accounts[agent].cash += cash as i128;
        self.total += cash as i128;
    }

    pub fn price(&self) -> f64 {
        lmsr::price_yes(&self.st).to_num::<f64>()
    }

    pub fn b_usdc(&self) -> f64 {
        self.st.b as f64 / DEC as f64
    }

    /// Mint `n` complete sets (no fee, no price change).
    pub fn mint_sets(&mut self, agent: usize, n: u64) {
        let a = &mut self.accounts[agent];
        assert!(a.cash >= n as i128, "mint_sets: not enough cash");
        a.cash -= n as i128;
        a.yes += n as i128;
        a.no += n as i128;
        self.vault += n as i128;
        self.yes_supply += n as i128;
        self.no_supply += n as i128;
        self.check("mint_sets");
    }

    pub fn redeem_sets(&mut self, agent: usize, n: u64) {
        let a = &mut self.accounts[agent];
        assert!(a.yes >= n as i128 && a.no >= n as i128, "redeem_sets: not enough tokens");
        a.cash += n as i128;
        a.yes -= n as i128;
        a.no -= n as i128;
        self.vault -= n as i128;
        self.yes_supply -= n as i128;
        self.no_supply -= n as i128;
        self.check("redeem_sets");
    }

    /// `place_order`: same checks as the program (minimum one whole share, 32 per
    /// batch, positive buy limit) and the same escrow moves.
    pub fn place(&mut self, agent: usize, sd: u8, is_buy: bool, shares: u64, limit: u64) -> Result<usize, &'static str> {
        if shares < DEC {
            return Err("below minimum order");
        }
        if self.pending.len() >= MAX_ORDERS {
            return Err("batch full");
        }
        if is_buy && limit == 0 {
            return Err("zero limit");
        }
        let a = &mut self.accounts[agent];
        let need = if is_buy { limit as i128 } else { 0 } + self.order_fee as i128;
        if a.cash < need {
            return Err("not enough cash");
        }
        a.cash -= self.order_fee as i128;
        self.escrow += self.order_fee as i128;
        self.batch_order_fees += self.order_fee;
        if is_buy {
            if a.cash < limit as i128 {
                return Err("not enough cash");
            }
            a.cash -= limit as i128;
            self.escrow += limit as i128;
        } else {
            let held = if sd == side::YES { &mut a.yes } else { &mut a.no };
            if *held < shares as i128 {
                return Err("not enough tokens");
            }
            *held -= shares as i128;
        }
        let order = Order { owner: Pubkey::default(), side: sd, is_buy, shares, limit, state: order_state::PENDING, amount: 0, fee: 0 };
        self.pending.push(Placed { agent, order });
        Ok(self.pending.len() - 1)
    }

    pub fn pending_orders(&self) -> Vec<Order> {
        self.pending.iter().map(|p| p.order.clone()).collect()
    }

    /// What `find_mask` would do with the pending orders (nothing is changed).
    pub fn preview(&self) -> (u32, Clearing) {
        clearing::find_mask(&self.st, &self.pending_orders(), self.fee_bps)
    }

    /// Quote like the SDK: add the order to the pending batch with an open
    /// limit, clear, and return (amount, fee, suggested limit at `slip_bps`).
    pub fn quote(&self, sd: u8, is_buy: bool, shares: u64, slip_bps: Option<u16>) -> Option<(u64, u64, u64)> {
        let mut orders = self.pending_orders();
        if orders.len() >= MAX_ORDERS {
            return None;
        }
        orders.push(Order { owner: Pubkey::default(), side: sd, is_buy, shares, limit: if is_buy { u64::MAX / 4 } else { 0 }, state: 0, amount: 0, fee: 0 });
        let (mask, c) = clearing::find_mask(&self.st, &orders, self.fee_bps);
        let me = orders.len() - 1;
        if mask & (1u32 << me) != 0 {
            return None;
        }
        let f = c.fills[me];
        let limit = match slip_bps {
            Some(s) => {
                if is_buy {
                    let x = f.amount + f.fee;
                    x + (x as u128 * s as u128 / 10_000) as u64
                } else {
                    let x = f.amount.saturating_sub(f.fee);
                    x - (x as u128 * s as u128 / 10_000) as u64
                }
            }
            // "No slippage protection": the most a buy can ever cost (price 1 plus the largest fee), or 0 for a sell.
            None => {
                if is_buy {
                    shares + shares / 4 + 1
                } else {
                    0
                }
            }
        };
        Some((f.amount, f.fee, limit))
    }

    /// `clear_batch` followed by `claim_order` for every order, with `keeper` paid
    /// the keeper's share. Checks conservation, limits and solvency.
    pub fn clear(&mut self, keeper: usize) -> BatchResult {
        let placed = std::mem::take(&mut self.pending);
        let orders: Vec<Order> = placed.iter().map(|p| p.order.clone()).collect();
        let (mask, c) = clearing::find_mask(&self.st, &orders, self.fee_bps);
        self.batches += 1;
        let before_cost = lmsr::cost(&self.st);
        // clear_batch: escrow <-> vault, fees out of escrow.
        let (buys, sells, fees) = (c.buys_total as i128, c.sells_total as i128, c.fees_total as i128);
        self.escrow -= buys - sells;
        self.vault += buys - sells;
        let keeper_reward = c.fees_total * KEEPER_SHARE_BPS as u128 / 10_000;
        let creator_fee = c.fees_total - keeper_reward + self.batch_order_fees as u128;
        let clear_reward = if c.filled > 0 { self.clear_reward.min(self.clear_budget) } else { 0 };
        self.clear_budget -= clear_reward;
        let keeper_reward = keeper_reward + clear_reward as u128;
        self.escrow -= fees + self.batch_order_fees as i128 + clear_reward as i128;
        self.batch_order_fees = 0;
        self.accounts[keeper].cash += keeper_reward as i128;
        self.fee_vault += creator_fee as i128;
        // Creator withdraws the fee vault right away (it is theirs).
        self.accounts[CREATOR].cash += self.fee_vault;
        self.fee_vault = 0;
        self.st = self.st.shifted(c.d_yes, c.d_no);
        self.yes_supply += c.minted_yes as i128 - c.burned_yes as i128;
        self.no_supply += c.minted_no as i128 - c.burned_no as i128;
        // Market collects at least the curve's cost.
        let curve = (lmsr::cost(&self.st) - before_cost).to_num::<f64>();
        if ((buys - sells) as f64) < curve - 1e-6 {
            self.violations.push(format!("batch {}: market collected {} < LMSR cost {}", self.batches, buys - sells, curve));
        }
        // claim_order for every order.
        for (i, p) in placed.iter().enumerate() {
            let f = c.fills[i];
            let o = &p.order;
            let a = &mut self.accounts[p.agent];
            match (f.state, o.is_buy) {
                (order_state::FILLED, true) => {
                    if f.amount as u128 + f.fee as u128 > o.limit as u128 {
                        self.violations.push(format!("batch {} order {i}: buy paid {}+{} > limit {}", self.batches, f.amount, f.fee, o.limit));
                    }
                    let refund = o.limit as i128 - f.amount as i128 - f.fee as i128;
                    a.cash += refund;
                    self.escrow -= refund;
                    if o.side == side::YES { a.yes += o.shares as i128 } else { a.no += o.shares as i128 }
                }
                (order_state::FILLED, false) => {
                    if (f.amount as u128) < f.fee as u128 + o.limit as u128 {
                        self.violations.push(format!("batch {} order {i}: sell got {}-{} < limit {}", self.batches, f.amount, f.fee, o.limit));
                    }
                    let net = f.amount as i128 - f.fee as i128;
                    a.cash += net;
                    self.escrow -= net;
                }
                (order_state::EXCLUDED, true) => {
                    if f.fee != 0 || f.amount != 0 {
                        self.violations.push(format!("batch {} order {i}: excluded order charged", self.batches));
                    }
                    a.cash += o.limit as i128;
                    self.escrow -= o.limit as i128;
                }
                (order_state::EXCLUDED, false) => {
                    if o.side == side::YES { a.yes += o.shares as i128 } else { a.no += o.shares as i128 }
                }
                _ => self.violations.push(format!("batch {} order {i}: unexpected state {}", self.batches, f.state)),
            }
        }
        if self.escrow != self.clear_budget as i128 {
            self.violations.push(format!("batch {}: escrow left with {} after all claims (reserve {})", self.batches, self.escrow, self.clear_budget));
        }
        // Program's solvency check.
        if self.vault < self.yes_supply.max(self.no_supply) {
            self.violations.push(format!(
                "batch {}: insolvent: vault {} < liability {}",
                self.batches,
                self.vault,
                self.yes_supply.max(self.no_supply)
            ));
        }
        self.check("clear");
        BatchResult { mask, clearing: c, placed, keeper_reward, creator_fee }
    }

    /// Every base unit of collateral is somewhere; token supplies match holdings.
    pub fn check(&mut self, what: &str) {
        self.checks += 1;
        let cash: i128 = self.accounts.iter().map(|a| a.cash).sum();
        let held: i128 = self.pending.iter().filter(|p| p.order.is_buy).map(|p| p.order.limit as i128).sum();
        if cash + self.vault + self.escrow + self.fee_vault != self.total {
            self.violations.push(format!(
                "{what}: collateral not conserved: {} + {} + {} + {} != {}",
                cash, self.vault, self.escrow, self.fee_vault, self.total
            ));
        }
        let held = held + self.batch_order_fees as i128 + self.clear_budget as i128;
        if self.escrow != held {
            self.violations.push(format!("{what}: escrow {} != pending buy limits + placement fees + reserve {}", self.escrow, held));
        }
        let yes: i128 = self.accounts.iter().map(|a| a.yes).sum::<i128>()
            + self.pending.iter().filter(|p| !p.order.is_buy && p.order.side == side::YES).map(|p| p.order.shares as i128).sum::<i128>();
        let no: i128 = self.accounts.iter().map(|a| a.no).sum::<i128>()
            + self.pending.iter().filter(|p| !p.order.is_buy && p.order.side == side::NO).map(|p| p.order.shares as i128).sum::<i128>();
        if yes != self.yes_supply || no != self.no_supply {
            self.violations.push(format!("{what}: token supply mismatch yes {yes}/{} no {no}/{}", self.yes_supply, self.no_supply));
        }
    }

    /// Settle (outcome::YES / NO / INVALID), redeem every holder, and return the
    /// creator the vault's remainder. Returns the creator's leftover from the vault.
    pub fn settle(&mut self, outcome: u8) -> i128 {
        assert!(self.pending.is_empty());
        for a in self.accounts.iter_mut() {
            let pay = match outcome {
                predicant::state::outcome::YES => a.yes,
                predicant::state::outcome::NO => a.no,
                _ => (a.yes + a.no) / 2,
            };
            a.cash += pay;
            self.vault -= pay;
            a.yes = 0;
            a.no = 0;
        }
        self.yes_supply = 0;
        self.no_supply = 0;
        if self.vault < 0 {
            self.violations.push(format!("settle: vault short by {}", -self.vault));
        }
        let left = self.vault;
        self.accounts[CREATOR].cash += left + self.clear_budget as i128;
        self.escrow -= self.clear_budget as i128;
        self.clear_budget = 0;
        self.vault = 0;
        self.check("settle");
        left
    }

    /// The creator's profit after settlement: everything they hold now minus the
    /// subsidy they started with.
    pub fn creator_pnl(&self) -> f64 {
        to_usdc(self.accounts[CREATOR].cash - self.subsidy as i128)
    }

    /// Mark-to-value of an agent's tokens at YES price `p`.
    pub fn value(&self, agent: usize, p: f64) -> f64 {
        let a = &self.accounts[agent];
        to_usdc(a.cash) + to_usdc(a.yes) * p + to_usdc(a.no) * (1.0 - p)
    }
}

/// Shares (base units) that move the marginal YES price from `p` to `target` in a market of depth `b` (base units).
pub fn shares_to_move(b: u64, p: f64, target: f64) -> f64 {
    let logit = |x: f64| (x / (1.0 - x)).ln();
    b as f64 * (logit(target) - logit(p))
}

/// Round to whole shares (base units), at least one share.
pub fn whole_shares(x: f64) -> u64 {
    let s = (x / DEC as f64).round().max(1.0);
    s as u64 * DEC
}
