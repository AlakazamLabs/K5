//! A text or structured doc as the holds index reads it (`session/holds.rs`, v0.29.1): its rows
//! from its own presence, the host's end of a participant, and a rollback's closed connections.

use super::{LeaveReason, Session, State};
use crate::session::holds::{self, Computed, DocFacts, HoldRow, HoldSource, HoldTier, SourceRows};
use crate::session::participant::Participant;

impl Session {
    /// `pid`'s row now, from this doc's presence, and when time alone changes it.
    pub(super) fn hold_row_now(
        &self,
        st: &State,
        pid: &str,
        now: u64,
    ) -> Option<(HoldRow, Option<u64>)> {
        let facts = DocFacts {
            key: &st.key,
            pack: self.schema.name,
            tier: if self.structured {
                HoldTier::Keyed
            } else {
                HoldTier::Text
            },
        };
        // its live claims (text, element and cell claims), and the first to end
        let (mut n, mut end) = (0u32, None::<u64>);
        for c in st
            .aware
            .claims
            .iter()
            .filter(|c| c.pid == pid && c.expires_ms > now)
        {
            n += 1;
            end = Some(end.map_or(c.expires_ms, |e| e.min(c.expires_ms)));
        }
        holds::row_of(&st.members, pid, &facts, now, &self.config, None, (n, end))
    }

    /// `pid`'s row in the holds index now: its row, or gone (`left`: why its last connection
    /// left), or kept while a rollback's wait runs.
    pub(super) fn hold_computed(
        &self,
        st: &State,
        pid: &str,
        left: Option<LeaveReason>,
        now: u64,
    ) -> Computed {
        match self.hold_row_now(st, pid, now) {
            Some((row, due)) => Computed::Row(Box::new(row), due),
            None => self.holds.gone_or_kept(pid, left, now),
        }
    }

    /// A rollback closes every connection ([`LeaveReason::RolledBack`]); the holds index keeps
    /// each pid's row, and its since, while its connections come back (for an idle wait at
    /// most): a rollback is not a leave.
    pub(super) fn close_for_rollback(&self, st: &mut State) {
        let until = self.host.now_ms().saturating_add(self.config.idle_leave_ms);
        for m in &st.members {
            self.holds.note_rollback(&m.p.pid, m.since_ms, until);
        }
        for i in (0..st.members.len()).rev() {
            self.remove_member(st, i, LeaveReason::RolledBack);
        }
    }

    /// Test builds: a rollback's close of every connection, as [`Session::close_for_rollback`]
    /// makes it (the doc stays as it is).
    #[cfg(test)]
    pub(crate) fn close_for_rollback_for_tests(&self) {
        let mut st = self.lock().expect("the session");
        self.close_for_rollback(&mut st);
    }

    /// Test builds: every pid's row from presence now, watchers included, never the marks.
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

impl HoldSource for Session {
    fn hold_rows(&self, also: &[String], all: bool, now: u64) -> SourceRows {
        // the raw lock, tried: a doc in any state is read (a closed one's rows go), and a doc a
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
            let c = self.hold_computed(&st, &pid, left, now);
            rows.push((pid, c));
        }
        SourceRows::Rows {
            key: st.key.clone(),
            rows,
        }
    }

    fn end_rows(&self, pids: &[String], now: u64) -> SourceRows {
        // the end may wait for the doc: it holds nothing of the index meanwhile
        let st = self
            .state
            .lock()
            .unwrap_or_else(crate::fair::Poisoned::into_guard);
        if let Some(e) = &st.closed {
            return SourceRows::Closed(holds::closed_word(e));
        }
        let rows = pids
            .iter()
            .map(|pid| (pid.clone(), self.hold_computed(&st, pid, None, now)))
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
        let st = &mut *st;
        // the plant: the watching connections stay
        let skip_watchers = crate::beta_plant::planted("holds-end-skips-watchers");
        // the pids it ends, told before any leaves: an end's flush leaves their rows alone
        let mut pids: Vec<String> = Vec::new();
        for m in &st.members {
            if pick(&m.p) && !(skip_watchers && m.watcher) && !pids.contains(&m.p.pid) {
                pids.push(m.p.pid.clone());
            }
        }
        noted(&pids);
        // what they did before the end, which the end sends ahead of its `Ended`
        let before = (!pids.is_empty()).then(|| SourceRows::Rows {
            key: st.key.clone(),
            rows: pids
                .iter()
                .map(|p| (p.clone(), self.hold_computed(st, p, None, now)))
                .collect(),
        });
        let mut i = st.members.len();
        while i > 0 {
            i -= 1;
            let m = &st.members[i];
            if !pick(&m.p) || (skip_watchers && m.watcher) {
                continue;
            }
            self.remove_member(st, i, reason);
        }
        for p in &pids {
            self.holds.forget(p);
        }
        let at = self.host.now_ms();
        self.roster_flush(st, at, false);
        pids.sort();
        (pids, before)
    }
}
