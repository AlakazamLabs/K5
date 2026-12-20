//! Does a stored revert record name the characters its change took and put in?
//!
//! A kit from v0.9.7.1 until this check recorded a promoted file's changes by a second
//! comparison of the two texts (`tier0/promote.rs`). Where a line was deleted or added beside
//! one that starts alike, such a record names other characters than the change had, and stands
//! at another place: a revert by it, or one carried through it, can write into the next line.
//! Nothing in the record says so. Its neighbours do, since a character is inserted once, and
//! between two deletions of it somebody put it back:
//!
//! - a deleted character that **still stands** (the element itself, not one that restores it),
//!   or that a later change **deletes again** with nobody having put it back, was never deleted;
//! - an inserted character that **another change** made was never inserted by this one.
//!
//! A promotion writes a doc's first changes, before anybody undid, redid or reverted anything in it.
//! So only the changes before the first such one are judged: in a doc where text was ever put back,
//! nothing made since can be taken for wrong. That first one is read off the changes themselves, which
//! are kept for the doc's life, not off the records, which leave the window. A record without roots
//! (v0.9.7.1's own, and older ones) says nothing to judge.

use std::collections::{BTreeMap, BTreeSet};

use super::prov::ElemId;
use crate::beta_plant::planted;
use crate::store::{ChangeKind, DocId, DocStore, RootRuns, Seq, StoreError};

/// Why a revert is refused whose record, or a later one it is carried through, is such a one
/// ([`super::undo::ConflictRegion::why`]).
pub(super) const MISRECORDED: &str = "a record made when this file became a live doc names other \
     text than its change had, so no revert goes by it: restore a version instead";

/// What is next known of a character, seen from a change: the records are read newest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    /// It stands in the text now, as the element it was made as: never deleted.
    Stands,
    /// A later change deletes it.
    Deleted,
    /// A later change puts it (back) in.
    Inserted,
}

/// What is next known, by character: runs keyed by `(client, first clock)`, never overlapping.
#[derive(Default)]
struct Known(BTreeMap<(u64, u64), (u64, Next)>);

impl Known {
    /// Is anything but `fine` known of one of `client`'s characters `from..to`?
    fn other_than(&self, client: u64, from: u64, to: u64, fine: Next) -> bool {
        if from >= to {
            return false;
        }
        let first = self.0.range(..=(client, from)).next_back();
        first
            .into_iter()
            .chain(self.0.range((client, from + 1)..(client, to.max(from + 1))))
            .any(|(&(c, s), &(e, n))| c == client && s < to && e > from && n != fine)
    }

    /// `client`'s characters `from..to` are `next` from here on back.
    fn set(&mut self, client: u64, from: u64, to: u64, next: Next) {
        if from >= to {
            return;
        }
        // the run before may reach into it, and past it
        if let Some((&(c, s), &(e, n))) = self.0.range(..(client, from)).next_back() {
            if c == client && e > from {
                self.0.insert((c, s), (from, n));
                if e > to {
                    self.0.insert((c, to), (e, n));
                }
            }
        }
        let inside: Vec<(u64, u64)> = self
            .0
            .range((client, from)..(client, to))
            .map(|(k, _)| *k)
            .collect();
        for k in inside {
            let (e, n) = self.0.remove(&k).expect("just listed");
            if e > to {
                self.0.insert((client, to), (e, n));
            }
        }
        self.0.insert((client, from), (to, next));
    }
}

/// The changes of doc `id` whose stored record names other characters than the change had
/// (module docs), and how many were judged: those before change `until`. `live`: the elements
/// standing in the text now that restore no other one, as `(first, units)`. Reads every record once,
/// newest first, one at a time.
pub(super) fn misrecorded(
    store: &DocStore,
    id: DocId,
    max_clock: u64,
    live: impl Iterator<Item = (ElemId, u64)>,
    until: Seq,
) -> Result<(BTreeSet<Seq>, usize), StoreError> {
    let mut known = Known::default();
    for (e, units) in live.filter(|_| !planted("record-standing-unasked")) {
        known.set(e.client, e.clock, e.clock + units, Next::Stands);
    }
    let (mut wrong, mut count) = (BTreeSet::new(), 0);
    let mut made: Vec<(Seq, (u64, u64, u64))> = Vec::new();
    let mut after: Option<Seq> = None;
    store.scan_records(id, |seq, kind, rec| {
        let back = matches!(
            kind,
            None | Some(ChangeKind::Undo | ChangeKind::Redo | ChangeKind::Revert)
        );
        let judged = seq < until && !back;
        count += usize::from(judged);
        let hunks = || rec.roots.iter().flat_map(|r| &r.hunks);
        // a record between this one and the last is gone, or the last had no roots: what was
        // deleted there may have been put back unseen
        if after.is_some_and(|a| a != seq + 1) {
            known.0.retain(|_, (_, n)| *n == Next::Stands);
        }
        after = hunks().all(|h| h.roots.is_some()).then_some(seq);
        if after.is_none() {
            known.0.retain(|_, (_, n)| *n == Next::Stands);
        }
        let spans = |runs: &RootRuns| -> Vec<(u64, u64, u64)> {
            runs.iter().map(|&(_, n, c, at)| (c, at, at + n)).collect()
        };
        for h in hunks().filter_map(|h| h.roots.as_ref()) {
            for (c, a, b) in spans(&h.inserted) {
                if judged {
                    made.push((seq, (c, a, b)));
                }
                known.set(c, a, b, Next::Inserted);
            }
        }
        for h in hunks().filter_map(|h| h.roots.as_ref()) {
            for (c, a, b) in spans(&h.deleted) {
                if judged && known.other_than(c, a, b, Next::Inserted) {
                    wrong.insert(seq);
                }
                if !planted("record-deleted-again-unasked") {
                    known.set(c, a, b, Next::Deleted);
                }
            }
        }
    })?;
    let runs: Vec<(u64, u64, u64)> = made.iter().map(|x| x.1).collect();
    let spans = store.clock_spans(id, &runs, max_clock)?;
    for ((seq, _), spans) in made.iter().zip(spans) {
        if spans.iter().any(|(_, _, of)| of != seq) && !planted("record-maker-unasked") {
            wrong.insert(*seq);
        }
    }
    Ok((wrong, count))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The runs against one entry a character, over random writes.
    #[test]
    fn known_runs_are_one_entry_a_character() {
        let mut x = 7u64;
        let mut rng = |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x % n
        };
        let mut asked = 0;
        for _ in 0..200 {
            let mut known = Known::default();
            let mut model: BTreeMap<(u64, u64), Next> = BTreeMap::new();
            for _ in 0..30 {
                let (c, a) = (rng(2), rng(20));
                let b = a + rng(8);
                let n = [Next::Stands, Next::Deleted, Next::Inserted][rng(3) as usize];
                let said = known.other_than(c, a, b, n);
                let is = (a..b).any(|k| model.get(&(c, k)).is_some_and(|m| *m != n));
                assert_eq!(said, is, "row: asked of {c}:{a}..{b}");
                asked += usize::from(is);
                known.set(c, a, b, n);
                for k in a..b {
                    model.insert((c, k), n);
                }
            }
            let flat: BTreeMap<(u64, u64), Next> = known
                .0
                .iter()
                .flat_map(|(&(c, s), &(e, n))| (s..e).map(move |k| ((c, k), n)))
                .collect();
            assert_eq!(flat, model, "row: what is known");
        }
        assert!(asked > 500, "{asked}");
    }
}
