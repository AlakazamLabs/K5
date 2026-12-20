//! A tier-0 doc as the holds index reads it (`session/holds.rs`, v0.29.1): its rows from its
//! own presence (the lease holder edits, node claims count as claims), and the host's end of a
//! participant.

use super::{BState, BlobSession, LeaveReason};
use crate::session::holds::{self, Computed, DocFacts, HoldRow, HoldSource, HoldTier, SourceRows};
use crate::session::participant::Participant;

impl BlobSession {
    /// `pid`'s row now, from this doc's presence, and when time alone changes it.
    fn hold_row_now(&self, st: &BState, pid: &str, now: u64) -> Option<(HoldRow, Option<u64>)> {
        let facts = DocFacts {
            key: &st.key,
            pack: self.pack.pack_name(),
            tier: HoldTier::Blob,
        };
        // the lease holder edits until the lease ends
        let lease = st
            .lease
            .as_ref()
            .filter(|l| l.pid == pid && l.expires_ms > now)
            .map(|l| l.expires_ms);
        let claims = Self::node_claims_counted(st, pid, now);
        holds::row_of(&st.members, pid, &facts, now, &self.config, lease, claims)
    }

    /// Test builds: every pid's row from presence now, never the marks.
    #[cfg(test)]
    pub(crate) fn hold_fold_for_tests(&self, now: u64) -> Vec<HoldRow> {
        let Ok(st) = self.lock() else {
            return Vec::new();
        };
        let mut pids: Vec<&str> = st.members.iter().map(|m| m.p.pid.as_str()).collect();
        pids.sort_unstable();
        pids.dedup();
        pids.into_iter()
            .filter_map(|p| self.hold_row_now(&st, p, now).map(|r| r.0))
            .collect()
    }
}

impl HoldSource for BlobSession {
    fn hold_rows(&self, also: &[String], all: bool, now: u64) -> SourceRows {
        // the plain lock, tried: a doc in any state is read (a closed one's rows go), and a doc a
        // call holds isn't waited for: its marks stay for the next flush. The plant waits
        let st = if crate::beta_plant::planted("holds-flush-waits") {
            self.state.lock()
        } else {
            match self.state.try_lock() {
                Some(g) => g,
                None => return SourceRows::Held,
            }
        }
        .unwrap_or_else(crate::fair::Poisoned::into_guard);
        if let Some(e) = &st.closed {
            let _ = self.holds.pids_to_read(&[], false, std::iter::empty());
            return SourceRows::Closed(holds::closed_word(e));
        }
        let (pids, planted) =
            self.holds
                .pids_to_read(also, all, st.members.iter().map(|m| m.p.pid.as_str()));
        let mut rows = planted;
        for (pid, left) in pids {
            let c = match self.hold_row_now(&st, &pid, now) {
                Some((row, due)) => Computed::Row(Box::new(row), due),
                None => self.holds.gone_or_kept(&pid, left, now),
            };
            rows.push((pid, c));
        }
        SourceRows::Rows {
            key: st.key.clone(),
            rows,
        }
    }

    fn end_rows(&self, pids: &[String], now: u64) -> SourceRows {
        // the end may wait for the doc: it holds nothing of the index meanwhile
        let st = match self.lock_plain() {
            Ok(g) => g,
            Err(e) => return SourceRows::Closed(holds::closed_word(&e)),
        };
        if let Some(e) = &st.closed {
            return SourceRows::Closed(holds::closed_word(e));
        }
        let rows = pids
            .iter()
            .map(|pid| {
                let c = match self.hold_row_now(&st, pid, now) {
                    Some((row, due)) => Computed::Row(Box::new(row), due),
                    None => self.holds.gone_or_kept(pid, None, now),
                };
                (pid.clone(), c)
            })
            .collect();
        SourceRows::Rows {
            key: st.key.clone(),
            rows,
        }
    }

    fn end_where(
        &self,
        pick: &dyn Fn(&Participant) -> bool,
        reason: LeaveReason,
        now: u64,
        noted: &mut dyn FnMut(&[String]),
    ) -> (Vec<String>, Option<SourceRows>) {
        let Ok(mut st) = self.lock_any() else {
            return (Vec::new(), None);
        };
        if st.closed.is_some() {
            return (Vec::new(), None);
        }
        let mut pids: Vec<String> = st
            .members
            .iter()
            .filter(|m| pick(&m.p))
            .map(|m| m.p.pid.clone())
            .collect();
        pids.sort();
        pids.dedup();
        // told before any leaves: an end's flush leaves their rows alone
        noted(&pids);
        // what they did before the end, which the end sends ahead of its `Ended`
        let before = (!pids.is_empty()).then(|| SourceRows::Rows {
            key: st.key.clone(),
            rows: pids
                .iter()
                .map(|p| {
                    let c = match self.hold_row_now(&st, p, now) {
                        Some((row, due)) => Computed::Row(Box::new(row), due),
                        None => self.holds.gone_or_kept(p, None, now),
                    };
                    (p.clone(), c)
                })
                .collect(),
        });
        for p in &pids {
            self.remove_pid(&mut st, p, reason);
            self.holds.forget(p);
        }
        (pids, before)
    }
}
