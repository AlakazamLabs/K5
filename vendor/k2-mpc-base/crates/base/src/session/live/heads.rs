//! **The headers of a loaded doc's stored versions**, kept by its session so that the version
//! lookups of a save (the version an outside save is merged on, the one a pin holds, the last
//! outside save's, the one a note names) never read every version but once: a version row holds
//! the doc's whole content.
//!
//! **What they hold**: each version's entry of the store's index of the doc's versions, which is
//! in memory only (`store/version_index.rs`): its id, seq, reason and whether a purge cut it. The
//! session holds the index ([`crate::store::IndexHold`]) from its first lookup, which makes it
//! from one pass over the doc's versions (each row read once), and lets it go with the session.
//! The store keeps it in step with every write of the versions. The headers are loaded from it
//! and checked there: the doc's newest version row is read and must be the index's newest entry,
//! or the index is taken as stale and the doc's versions are read whole once (and the index made
//! again from them). A lookup then reads the row it returns and compares it with its entry; any
//! difference (a write the index didn't follow) reads the versions whole and answers from that. A
//! wrong index costs a full read, never a wrong answer.
//!
//! **When they are loaded again.** The store counts, per doc, the writes of its version rows in
//! this process ([`crate::store::history::version_marks`]); every writer counts in the
//! transaction that writes them, and records its edit of the index there, made when it commits.
//! Before a lookup the headers compare the counts with the ones they were loaded at: no write,
//! they stand; any write, they are loaded from the index again (its entries and the newest
//! version row).
//!
//! **Who can write a version row while they are held.** Only this process: the store is one
//! process's (its file lock, `store/file.rs`), so an older kit can't write it meanwhile. In it, the
//! doc's own session (a change's versions, a named, idle or open cut, a restore's, an engine
//! switch's), the manager's calls on the doc (the engine switch, a delete, a demotion), retention's
//! pass (`store/thin.rs`: the versions it removes, the original it names), a purge's redactions,
//! and a host calling the store's own `put_version`, `name_version` or `delete_version` while the
//! doc is loaded: each goes through a writer that counts (a rename in `store/names.rs`, a cut in
//! `put_versions`, an erase in the per-doc tables' own). A store reopened after a grouped commit
//! failed (`store/group.rs`) lost the rows of the commits it lost, counts as a write of every
//! doc's, and lets every index go. A promotion writes versions into a doc no session has loaded.
//!
//! **Test builds check** each lookup's answer against a read of every version, and an index taken
//! as complete against that read (unless a row wrote versions behind it). The rows are in
//! `heads_tests.rs`.

use super::*;
use crate::store::version_marks;
use crate::store::{IndexHold, Indexed, VersionId, VersionInfo};
use std::collections::HashMap;

/// In which order a lookup takes the versions it asks about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Order {
    /// Oldest id first (the first one stored).
    Oldest,
    /// Newest id first.
    Newest,
    /// Highest seq first.
    HighestSeq,
}

/// The entries, oldest id first, the store's counts they were loaded at, and the rows read and
/// found to fit their entries since (so a version a save asks about twice is read once); `None`
/// until first asked. And the session's hold on the doc's index in the store, taken at the first
/// lookup.
#[derive(Debug, Default)]
pub(super) struct Heads(
    std::cell::RefCell<Option<Held>>,
    std::cell::RefCell<Option<IndexHold>>,
);

/// The entries, the counts they were loaded at, and the rows read since.
type Held = (Vec<Indexed>, (u64, u64), HashMap<VersionId, VersionInfo>);

/// The first of `list`, in `order`, of which `pred` holds.
fn pick(list: &[Indexed], order: Order, pred: &impl Fn(&Indexed) -> bool) -> Option<Indexed> {
    let mut at: Vec<&Indexed> = list.iter().filter(|v| pred(v)).collect();
    match order {
        Order::Oldest => {}
        Order::Newest => at.reverse(),
        Order::HighestSeq => at.sort_by_key(|v| std::cmp::Reverse((v.seq, v.id))),
    }
    at.first().map(|v| **v)
}

impl Session {
    /// The entries as the store holds them now (module docs).
    fn heads_current(&self, st: &State, store: &DocStore) -> Result<()> {
        let mut h = st.version_heads.0.borrow_mut();
        // the counts first: a write after them is seen at the next lookup
        let now = version_marks(self.doc_id);
        if h.as_ref().is_some_and(|held| held.1 == now) {
            return Ok(());
        }
        // the doc's index is the store's while the session holds it
        {
            let mut hold = st.version_heads.1.borrow_mut();
            if !hold.as_ref().is_some_and(|x| x.is_of(store, self.doc_id)) {
                *hold = Some(store.hold_version_index(self.doc_id));
            }
        }
        let load = store.version_index(self.doc_id)?;
        let complete = match (&load.entries, &load.newest) {
            // none yet: the first lookup, or a write the index couldn't follow
            (None, _) => false,
            (Some(e), None) => e.is_empty(),
            (Some(e), Some(n)) => e.last() == Some(&Indexed::of(n)),
        };
        let mut rows = HashMap::new();
        let list = match (complete, load.entries) {
            (true, Some(entries)) => {
                #[cfg(any(test, feature = "differential"))]
                self.check_index_in_step(store, &entries)?;
                // the newest row, read to check the index, fits its entry
                if let Some(n) = load.newest {
                    rows.insert(n.id, n);
                }
                entries
            }
            _ => {
                let (list, all) = self.read_whole(store, now)?;
                rows.extend(all.into_iter().map(|v| (v.id, v)));
                list
            }
        };
        *h = Some((list, now, rows));
        Ok(())
    }

    /// The doc's versions read whole, in one pass, their entries, and the index made again from
    /// them, unless a version row was written or an edit made to the index since the read began
    /// ([`DocStore::fill_version_index`]: then the next full read fills it).
    fn read_whole(
        &self,
        store: &DocStore,
        marks: (u64, u64),
    ) -> Result<(Vec<Indexed>, Vec<VersionInfo>)> {
        // before the read: an edit committed after it began moves this on, and the read is
        // then not taken in
        let edits = store.version_index_edits(self.doc_id);
        let all = store.version_infos(self.doc_id)?;
        let list: Vec<Indexed> = all.iter().map(Indexed::of).collect();
        store.fill_version_index(self.doc_id, &list, edits, marks);
        #[cfg(any(test, feature = "differential"))]
        crate::differential::note_heads_read_whole(all.len() as u64);
        Ok((list, all))
    }

    /// Test builds: an index taken as complete is the store's versions, field for field, unless a
    /// row wrote versions behind it (writes it can't follow; checked on use).
    #[cfg(any(test, feature = "differential"))]
    fn check_index_in_step(&self, store: &DocStore, entries: &[Indexed]) -> Result<()> {
        if crate::differential::wrote_behind_the_index_of(self.doc_id) {
            return Ok(());
        }
        let all = crate::differential::versions_uncounted(|| store.version_infos(self.doc_id))?;
        let stored: Vec<Indexed> = all.iter().map(Indexed::of).collect();
        assert!(
            entries == stored.as_slice(),
            "the version index is not the store's: a writer of version rows didn't keep it"
        );
        Ok(())
    }

    /// The first stored version, in `order`, of which `pred` holds, or `None` when none does: its
    /// entry found in the headers, then its row (read once while they stand) compared with it
    /// (module docs).
    pub(super) fn version_where(
        &self,
        st: &State,
        order: Order,
        pred: impl Fn(&Indexed) -> bool,
    ) -> Result<Option<VersionInfo>> {
        let store = self.store(st)?.clone();
        self.heads_current(st, &store)?;
        let (first, known) = {
            let h = st.version_heads.0.borrow();
            let held = h.as_ref().expect("made current above");
            let first = pick(&held.0, order, &pred);
            let known = first.and_then(|e| held.2.get(&e.id).cloned());
            (first, known)
        };
        let got = match (first, known) {
            (None, _) => None,
            (Some(_), Some(row)) => Some(row),
            (Some(e), None) => {
                let row = store.version_head(self.doc_id, e.id)?;
                let fits = row.as_ref().is_some_and(|v| Indexed::of(v) == e)
                    || crate::beta_plant::planted("index-check-skipped");
                match (fits, row) {
                    (true, row) => {
                        if let (Some(v), Some(held)) =
                            (&row, st.version_heads.0.borrow_mut().as_mut())
                        {
                            held.2.insert(v.id, v.clone());
                        }
                        row
                    }
                    // the index is behind the store: read whole, answer from that
                    (false, _) => {
                        let now = version_marks(self.doc_id);
                        let (list, all) = self.read_whole(&store, now)?;
                        let again = pick(&list, order, &pred);
                        let rows: HashMap<VersionId, VersionInfo> =
                            all.into_iter().map(|v| (v.id, v)).collect();
                        let answer = again.and_then(|e| rows.get(&e.id).cloned());
                        *st.version_heads.0.borrow_mut() = Some((list, now, rows));
                        answer
                    }
                }
            }
        };
        // test builds: the answer a read of every version gives (but under the plant that skips
        // the check, which the rows must catch themselves)
        #[cfg(any(test, feature = "differential"))]
        if !crate::beta_plant::planted("index-check-skipped") {
            let all = crate::differential::versions_uncounted(|| store.version_infos(self.doc_id))?;
            let list: Vec<Indexed> = all.iter().map(Indexed::of).collect();
            let want = pick(&list, order, &pred).map(|v| v.id);
            assert_eq!(
                got.as_ref().map(|v| v.id),
                want,
                "a version lookup answered otherwise than a read of every version"
            );
        }
        Ok(got)
    }

    /// Whether a version `vid` is stored at seq `seq`.
    pub(super) fn version_is(&self, st: &State, vid: VersionId, seq: Seq) -> Result<bool> {
        Ok(self
            .version_where(st, Order::Oldest, |v| v.id == vid && v.seq == seq)?
            .is_some())
    }

    /// Tests only: the headers and the session's hold on the doc's index let go, as a session
    /// that has made no lookup holds none: the next lookup is the doc's first.
    #[cfg(test)]
    pub(crate) fn heads_dropped_for_tests(&self) {
        let st = self.lock().unwrap();
        *st.version_heads.0.borrow_mut() = None;
        *st.version_heads.1.borrow_mut() = None;
    }
}
