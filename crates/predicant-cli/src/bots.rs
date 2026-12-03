//! What the keeper and market-maker bots will and won't do, kept apart from
//! the RPC calls so each rule can be tested on its own.
//!
//! - The keeper works on markets a few at a time, each with a deadline, so a
//!   slow witness on one market can't hold up settlement on the others.

use std::collections::HashMap;
use std::future::Future;
use std::time::Duration;

use anchor_lang::prelude::Pubkey;
use futures::StreamExt;

// ---------------------------------------------------------------- scheduling

/// Markets the keeper works on at once.
pub const KEEPER_CONCURRENCY: usize = 8;
/// The most one market's on-chain work (clearing, delivering, readings,
/// settling) may take in a pass.
pub const CHAIN_DEADLINE: Duration = Duration::from_secs(20);
/// The most one market's web evidence (asking its witnesses) may take.
pub const WEB_DEADLINE: Duration = Duration::from_secs(45);

/// Run `work` for every item, at most `limit` at a time, giving each at most
/// `deadline`. Returns each item with whether it finished in time.
pub async fn bounded<K, F, Fut>(items: Vec<K>, limit: usize, deadline: Duration, work: F) -> Vec<(K, bool)>
where
    K: Clone,
    F: Fn(K) -> Fut,
    Fut: Future<Output = ()>,
{
    futures::stream::iter(items)
        .map(|k| {
            let fut = work(k.clone());
            async move { (k, tokio::time::timeout(deadline, fut).await.is_ok()) }
        })
        .buffer_unordered(limit.max(1))
        .collect()
        .await
}

/// Markets whose web work keeps running out of time wait longer before the
/// next try (1, 2, 4… minutes, at most 30), and go after the others.
#[derive(Default)]
pub struct Backoff {
    slow: HashMap<Pubkey, (u32, i64)>,
}

impl Backoff {
    const BASE_SECS: i64 = 60;
    const MAX_SECS: i64 = 1_800;

    pub fn ready(&self, key: &Pubkey, now: i64) -> bool {
        self.slow.get(key).is_none_or(|(_, at)| now >= *at)
    }

    pub fn strikes(&self, key: &Pubkey) -> u32 {
        self.slow.get(key).map_or(0, |(n, _)| *n)
    }

    /// It ran out of time: wait longer before the next try. Returns the wait.
    pub fn timed_out(&mut self, key: Pubkey, now: i64) -> i64 {
        let e = self.slow.entry(key).or_insert((0, 0));
        e.0 += 1;
        let wait = (Self::BASE_SECS << (e.0 - 1).min(10)).min(Self::MAX_SECS);
        e.1 = now + wait;
        wait
    }

    pub fn finished(&mut self, key: &Pubkey) {
        self.slow.remove(key);
    }

    /// Markets that have never run out of time first; the slowest last.
    pub fn order(&self, keys: &mut [Pubkey]) {
        keys.sort_by_key(|k| self.strikes(k));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    #[tokio::test]
    async fn slow_markets_do_not_hold_up_the_others() {
        // 20 markets, 10 of them waiting on a witness that never answers.
        let done = Arc::new(AtomicUsize::new(0));
        let started = std::time::Instant::now();
        let out = bounded((0..20).collect::<Vec<u32>>(), 8, Duration::from_millis(200), |i| {
            let done = done.clone();
            async move {
                if i % 2 == 0 {
                    std::future::pending::<()>().await;
                }
                done.fetch_add(1, Ordering::SeqCst);
            }
        })
        .await;
        assert_eq!(done.load(Ordering::SeqCst), 10, "every answering market finished");
        assert_eq!(out.iter().filter(|(_, ok)| !ok).count(), 10, "the hanging ones were cut off");
        assert!(out.iter().all(|(i, ok)| *ok == (i % 2 == 1)));
        // Serially that would never end; eight at a time it takes two deadlines.
        assert!(started.elapsed() < Duration::from_millis(1_000), "{:?}", started.elapsed());
    }

    #[test]
    fn markets_that_keep_timing_out_back_off_and_go_last() {
        let (a, b, c) = (Pubkey::new_unique(), Pubkey::new_unique(), Pubkey::new_unique());
        let mut bo = Backoff::default();
        assert!(bo.ready(&a, 0));
        assert_eq!(bo.timed_out(a, 1_000), 60);
        assert!(!bo.ready(&a, 1_059) && bo.ready(&a, 1_060));
        assert_eq!(bo.timed_out(a, 1_060), 120);
        assert_eq!(bo.timed_out(a, 1_180), 240);
        for _ in 0..10 {
            bo.timed_out(a, 2_000);
        }
        assert_eq!(bo.timed_out(a, 5_000), 1_800, "at most half an hour");
        bo.timed_out(b, 5_000);
        let mut keys = vec![a, b, c];
        bo.order(&mut keys);
        assert_eq!(keys, vec![c, b, a], "never slow first, slowest last");
        bo.finished(&a);
        assert!(bo.ready(&a, 5_001) && bo.strikes(&a) == 0, "an answer clears the record");
    }
}
