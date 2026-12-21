//! What run logs hold on disk, and which goes when there is no room. Pure:
//! no clock, no I/O; the service holds one behind a lock and deletes the
//! files.
//!
//! A log's room is taken before it is written. When it doesn't fit:
//! - in its account's share: that account's oldest ended log goes;
//! - in the whole budget: the oldest ended log of the account whose logs
//!   hold the most, so an account that keeps little isn't pushed out by
//!   one that keeps much;
//! - beside the free space the file system must keep: the growing log's
//!   own account's oldest, and only if its ended logs hold enough. What
//!   fills the disk then is mostly not logs, and deleting others' would
//!   help nobody for long.
//!
//! A run that hasn't ended never loses its log. With nothing left to
//! delete the log stops growing.

use std::collections::{BTreeMap, HashMap};

/// The file system's block: the least a file holds.
const BLOCK: u64 = 4096;

#[derive(Debug, Clone, Copy)]
pub struct Budget {
    pub total: u64,
    pub per_account: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Room {
    /// Taken.
    Yes,
    /// Delete this run's log (it isn't counted now), then ask again.
    Delete(String),
    No,
}

#[derive(Debug, Default)]
struct Account {
    bytes: u64,
    /// Ended runs with a log, in the order they ended.
    ended: BTreeMap<u64, String>,
}

#[derive(Debug)]
struct Log {
    account: String,
    bytes: u64,
    ended: Option<u64>,
}

#[derive(Debug, Default)]
pub struct LogDisk {
    total: u64,
    accounts: HashMap<String, Account>,
    logs: HashMap<String, Log>,
    /// How many ended so far.
    ends: u64,
}

impl LogDisk {
    /// `n` more bytes for `id`'s log. `short`: how far they would take the
    /// file system below what it must keep free.
    pub fn grow(&mut self, id: &str, account: &str, n: u64, b: &Budget, short: u64) -> Room {
        let mine = self.accounts.get(account).map_or(0, |a| a.bytes);
        let from = if mine.saturating_add(n) > b.per_account {
            Some(account.to_string())
        } else if self.total.saturating_add(n) > b.total {
            // The most bytes; its name decides between equals.
            self.accounts.iter().filter(|(_, a)| !a.ended.is_empty()).max_by_key(|(name, a)| (a.bytes, *name)).map(|(name, _)| name.clone())
        } else if short > 0 {
            let ended: u64 = self.accounts.get(account).map_or(0, |a| a.ended.values().filter_map(|x| self.logs.get(x)).map(|l| l.bytes).sum());
            if ended < short {
                return Room::No;
            }
            Some(account.to_string())
        } else {
            self.add(id, account, n);
            return Room::Yes;
        };
        let oldest = from.and_then(|a| self.accounts.get(&a)?.ended.values().next().cloned());
        match oldest {
            Some(x) => {
                self.remove(&x);
                Room::Delete(x)
            }
            None => Room::No,
        }
    }

    pub fn add(&mut self, id: &str, account: &str, n: u64) {
        self.total += n;
        self.accounts.entry(account.to_string()).or_default().bytes += n;
        self.logs.entry(id.to_string()).or_insert_with(|| Log { account: account.to_string(), bytes: 0, ended: None }).bytes += n;
    }

    /// The log is whole: `bytes` is what it holds.
    pub fn settle(&mut self, id: &str, account: &str, bytes: u64) {
        self.remove(id);
        self.add(id, account, bytes.max(1).div_ceil(BLOCK) * BLOCK);
    }

    /// Its run ended: the log may go when room is needed.
    pub fn ended(&mut self, id: &str) {
        let Some(l) = self.logs.get_mut(id) else { return };
        if l.ended.is_none() {
            self.ends += 1;
            l.ended = Some(self.ends);
            self.accounts.entry(l.account.clone()).or_default().ended.insert(self.ends, id.to_string());
        }
    }

    /// The log is deleted.
    pub fn remove(&mut self, id: &str) {
        let Some(l) = self.logs.remove(id) else { return };
        self.total = self.total.saturating_sub(l.bytes);
        if let Some(a) = self.accounts.get_mut(&l.account) {
            a.bytes = a.bytes.saturating_sub(l.bytes);
            if let Some(n) = l.ended {
                a.ended.remove(&n);
            }
            if a.bytes == 0 {
                self.accounts.remove(&l.account);
            }
        }
    }

    pub fn has(&self, id: &str) -> bool {
        self.logs.contains_key(id)
    }

    /// Bytes counted now, in all and for `account`.
    pub fn used(&self, account: &str) -> (u64, u64) {
        (self.total, self.accounts.get(account).map_or(0, |a| a.bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const B: Budget = Budget { total: 100_000, per_account: 50_000 };

    /// An ended run's log of `blocks` blocks.
    fn old(d: &mut LogDisk, id: &str, account: &str, blocks: u64) {
        d.settle(id, account, blocks * BLOCK);
        d.ended(id);
    }

    #[test]
    fn an_account_s_own_oldest_log_goes_first() {
        let mut d = LogDisk::default();
        old(&mut d, "a1", "a", 5);
        old(&mut d, "a2", "a", 5);
        old(&mut d, "b1", "b", 1);
        assert_eq!(d.grow("a3", "a", 10_000, &B, 0), Room::Delete("a1".into()));
        assert_eq!(d.grow("a3", "a", 10_000, &B, 0), Room::Yes);
        assert_eq!(d.used("a"), (6 * BLOCK + 10_000, 5 * BLOCK + 10_000));
        // A run that goes on keeps its log: with nothing else to delete,
        // there is no room.
        assert_eq!(d.grow("a4", "a", 40_000, &B, 0), Room::Delete("a2".into()));
        assert_eq!(d.grow("a4", "a", 45_000, &B, 0), Room::No);
        d.ended("a3");
        assert_eq!(d.grow("a4", "a", 45_000, &B, 0), Room::Delete("a3".into()));
    }

    #[test]
    fn past_the_whole_budget_the_largest_holder_s_oldest_goes() {
        let mut d = LogDisk::default();
        old(&mut d, "b1", "b", 2);
        old(&mut d, "a1", "a", 6);
        old(&mut d, "a2", "a", 6);
        old(&mut d, "c1", "c", 9);
        assert_eq!(d.grow("d1", "d", 20_000, &B, 0), Room::Delete("a1".into()), "not b's, which is the oldest");
        assert_eq!(d.grow("d1", "d", 20_000, &B, 0), Room::Yes);
    }

    #[test]
    fn short_of_free_space_only_its_own_go_and_only_if_that_helps() {
        let mut d = LogDisk::default();
        old(&mut d, "a1", "a", 2);
        old(&mut d, "b1", "b", 10);
        assert_eq!(d.grow("a2", "a", 1000, &B, 2 * BLOCK + 1), Room::No, "a's logs aren't what fills it");
        assert_eq!(d.grow("a2", "a", 1000, &B, BLOCK), Room::Delete("a1".into()));
        assert_eq!(d.grow("a2", "a", 1000, &B, BLOCK), Room::No);
        assert_eq!(d.used("b").1, 10 * BLOCK);
    }

    #[test]
    fn what_is_deleted_isn_t_counted() {
        let mut d = LogDisk::default();
        old(&mut d, "a1", "a", 1);
        d.settle("a1", "a", 1);
        assert_eq!(d.used("a"), (BLOCK, BLOCK), "a small file holds a block");
        d.remove("a1");
        d.remove("a1");
        assert_eq!((d.used("a"), d.has("a1"), d.accounts.len()), ((0, 0), false, 0));
    }
}
