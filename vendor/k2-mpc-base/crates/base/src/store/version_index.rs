//! **The index of a doc's versions, in memory**: what a version lookup asks of each version,
//! without its row. A version row holds the doc's whole content, so a lookup that read every
//! version's header read every version whole; from this index the session's headers
//! (`session/live/heads.rs`) read only the rows a lookup returns.
//!
//! **Nothing is stored.** The index is held in memory only, per doc, while a session holds it
//! ([`IndexHold`]): made by the doc's first lookup, from one pass over its versions (each row read
//! once), and let go with the last session holding it. The store has no table for it, so a store
//! this kit wrote holds nothing an older kit doesn't know.
//!
//! `(version id)` → its seq, its reason and whether a purge cut spans from it. **Nothing
//! personal**: no name, author, time, size or content.
//!
//! **Kept in step** by every writer of the versions: a cut (`put_versions`, an import's first
//! version), a promotion, a delete, retention, a purge's removals and redactions. Each records its
//! edit in its write transaction ([`Pending`]), and the edits are made to the index once that
//! transaction commits, before another write begins: a transaction that fails or is dropped
//! changes nothing here. A cut's entries are added only where the index held the doc's newest
//! version before it; anything it can't follow lets the doc's index go, so the next lookup reads
//! the versions whole again.
//!
//! **Checked on use, never trusted on its word**, as the headers did when it was read from the
//! store: the headers take it as complete only when its newest entry is the doc's newest version
//! (that row read and compared), and a lookup reads the row it returns and compares it with its
//! entry. Anything that doesn't fit: the doc's versions are read whole, as at the first lookup,
//! and the index made again from them ([`DocStore::fill_version_index`]). A wrong or stale index
//! costs a full read, never a wrong answer.
//!
//! **What a full read is made from.** Each doc's index has a count of the edits made to it (and
//! a store reopened after a grouped commit failed, which lets every index go, `group.rs`): a full
//! read takes the count before it reads, and its result is kept only if the count is the same
//! after, so a read made before a commit is never taken in after that commit's edits.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use redb::TableDefinition;

use super::{
    DocId, DocStore, Seq, StoreError, VersionId, VersionInfo, VersionReason, Wtx, VERSIONS,
};

/// The name of the table builds of the kit between two releases kept the index in. Not a table
/// this kit defines: it is in no table list (the rewrite's list test checks it stays out of
/// them), only dropped.
pub(super) const RETIRED_NAME: &str = "version_index";

/// The table builds of the kit between two releases kept the index in (`(doc, version id)` →
/// its entry), never in a release. A cache: every open drops it ([`drop_retired_in`]), so a store
/// such a build wrote holds nothing this kit doesn't know.
const RETIRED: TableDefinition<(u64, u64), &[u8]> = TableDefinition::new(RETIRED_NAME);

/// The retired table dropped, if the store has it, in the open's write transaction `w`; returns
/// whether it was there. Nothing is lost: the index is made again by a doc's first lookup.
pub(super) fn drop_retired_in(w: &redb::WriteTransaction) -> Result<bool, StoreError> {
    Ok(w.delete_table(RETIRED)?)
}

/// One version's entry: all a lookup asks of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Indexed {
    pub id: VersionId,
    /// The log position it reflects.
    pub seq: Seq,
    pub reason: VersionReason,
    /// A purge cut spans from it.
    pub redacted: bool,
}

impl Indexed {
    /// The entry a version's header makes.
    pub fn of(v: &VersionInfo) -> Self {
        Indexed {
            id: v.id,
            seq: v.seq,
            reason: v.reason,
            redacted: !v.redacted.is_empty(),
        }
    }
}

/// A change of a doc's versions a write transaction made, made to the index when it commits.
#[derive(Debug)]
enum Edit {
    /// New versions, cut after the doc's newest, oldest first.
    Add(Vec<Indexed>),
    /// A version went.
    Remove(VersionId),
    /// A purge cut spans from a version.
    Redacted(VersionId),
    /// Every version the doc has, oldest first (a promotion writes them all).
    Rebuild(Vec<Indexed>),
}

/// One doc's index, while a session holds it.
#[derive(Debug, Default)]
struct DocIndex {
    /// The holds on it ([`IndexHold`]); at none it goes.
    holds: usize,
    /// The edits made to it, and the times it was let go (module docs: what a full read is made
    /// from).
    edits: u64,
    /// The entries, by id; `None` until a full read fills it, and after a write it couldn't follow.
    entries: Option<BTreeMap<VersionId, Indexed>>,
}

/// The store's indexes in memory: one per doc a session holds.
#[derive(Debug, Default)]
pub(crate) struct Mem(Mutex<HashMap<DocId, DocIndex>>);

impl Mem {
    fn docs(&self) -> MutexGuard<'_, HashMap<DocId, DocIndex>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Every doc's index let go (its holds stay): a store reopened at its durable prefix after a
    /// grouped commit failed lost the rows of the commits it lost ([`DocStore::reopen_in_place`]).
    pub(super) fn forget_all(&self) {
        for d in self.docs().values_mut() {
            d.edits += 1;
            d.entries = None;
        }
    }
}

/// The index edits of one write transaction ([`Wtx`]): made to the store's indexes when it
/// commits ([`Pending::apply`]), dropped with it otherwise.
pub(crate) struct Pending<'a> {
    mem: &'a Mem,
    edits: Mutex<Vec<(DocId, Edit)>>,
}

impl<'a> Pending<'a> {
    pub(super) fn new(mem: &'a Mem) -> Self {
        Pending {
            mem,
            edits: Mutex::new(Vec::new()),
        }
    }

    fn push(&self, id: DocId, e: Edit) {
        self.edits
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((id, e));
    }

    /// The transaction committed: its edits made to the indexes held, in order.
    pub(super) fn apply(self) {
        let edits = self
            .edits
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner);
        if edits.is_empty() {
            return;
        }
        let mut docs = self.mem.docs();
        for (id, e) in edits {
            let Some(d) = docs.get_mut(&id) else {
                continue;
            };
            d.edits += 1;
            let Some(m) = d.entries.as_mut() else {
                continue;
            };
            let followed = match e {
                Edit::Add(new) => add(m, &new),
                Edit::Remove(vid) => {
                    m.remove(&vid);
                    true
                }
                Edit::Redacted(vid) => {
                    if let Some(x) = m.get_mut(&vid) {
                        x.redacted = true;
                    }
                    true
                }
                Edit::Rebuild(all) => {
                    *m = all.into_iter().map(|e| (e.id, e)).collect();
                    true
                }
            };
            if !followed {
                d.entries = None;
            }
        }
    }
}

/// `new` (cut after the doc's newest, oldest first) added to `m`, where `m` held the doc's newest
/// version before them (every kit stores a version at the doc's highest id + 1); `false` where it
/// didn't: a write it didn't follow came between.
fn add(m: &mut BTreeMap<VersionId, Indexed>, new: &[Indexed]) -> bool {
    let Some(first) = new.first() else {
        return true;
    };
    // a full read made after the commit, filled before this: they are there already
    if new.iter().all(|e| m.get(&e.id) == Some(e)) {
        return true;
    }
    let newest = m.keys().next_back().copied().unwrap_or(0);
    if newest + 1 != first.id {
        return false;
    }
    m.extend(new.iter().map(|e| (e.id, *e)));
    true
}

/// A session's hold on its doc's index ([`DocStore::hold_version_index`]): while one is held,
/// the store keeps the doc's index in memory; it goes with the last.
#[derive(Debug)]
pub(crate) struct IndexHold {
    mem: Arc<Mem>,
    id: DocId,
}

impl IndexHold {
    /// Whether this is a hold on doc `id`'s index in `store`.
    pub(crate) fn is_of(&self, store: &DocStore, id: DocId) -> bool {
        self.id == id && Arc::ptr_eq(&self.mem, &store.version_indexes)
    }
}

impl Drop for IndexHold {
    fn drop(&mut self) {
        let mut docs = self.mem.docs();
        if let Some(d) = docs.get_mut(&self.id) {
            d.holds = d.holds.saturating_sub(1);
            if d.holds == 0 {
                docs.remove(&self.id);
            }
        }
    }
}

/// Doc `id`'s new versions' entries, in `w` (made to the index when it commits).
pub(super) fn put_in(w: &Wtx<'_>, id: DocId, entries: &[Indexed]) {
    if entries.is_empty() || crate::beta_plant::planted("index-skips-cut") {
        return;
    }
    w.index.push(id, Edit::Add(entries.to_vec()));
}

/// Version `vid` of doc `id` went: its entry too, in `w`.
pub(super) fn remove_in(w: &Wtx<'_>, id: DocId, vid: VersionId) {
    w.index.push(id, Edit::Remove(vid));
}

/// A purge cut spans from version `vid` of doc `id`: its entry says so, in `w` (none: nothing).
pub(super) fn redacted_in(w: &Wtx<'_>, id: DocId, vid: VersionId) {
    w.index.push(id, Edit::Redacted(vid));
}

/// Doc `id`'s index made again from `entries` (every version it has, oldest first), in `w`.
pub(super) fn rebuild_in(w: &Wtx<'_>, id: DocId, entries: &[Indexed]) {
    w.index.push(id, Edit::Rebuild(entries.to_vec()));
}

/// What a doc's headers load from: its index's entries, oldest first (`None`: none held yet), and
/// where there are some, its newest version's header, that one row read.
pub(crate) struct IndexLoad {
    pub entries: Option<Vec<Indexed>>,
    pub newest: Option<VersionInfo>,
}

impl DocStore {
    /// A hold on doc `id`'s index ([`IndexHold`]): kept in memory while one is held.
    pub(crate) fn hold_version_index(&self, id: DocId) -> IndexHold {
        self.version_indexes.docs().entry(id).or_default().holds += 1;
        IndexHold {
            mem: self.version_indexes.clone(),
            id,
        }
    }

    /// Doc `id`'s index as held, and where it holds entries its newest version's header (the one
    /// version row read; module docs). None held: no row read.
    #[track_caller]
    pub(crate) fn version_index(&self, id: DocId) -> Result<IndexLoad, StoreError> {
        #[cfg(any(test, feature = "differential"))]
        let at = std::panic::Location::caller();
        let entries = self
            .version_indexes
            .docs()
            .get(&id)
            .and_then(|d| d.entries.as_ref())
            .map(|m| m.values().copied().collect::<Vec<_>>());
        let Some(entries) = entries else {
            return Ok(IndexLoad {
                entries: None,
                newest: None,
            });
        };
        let r = self.begin_read()?;
        let t = r.open_table(VERSIONS)?;
        let last = t.range((id, 0)..=(id, u64::MAX))?.next_back().transpose()?;
        #[cfg(any(test, feature = "differential"))]
        if let Some((_, v)) = &last {
            crate::differential::note_version_read(at, v.value().len() as u64);
        }
        // one that can't be read is listed as such, as `version_infos` lists it
        let newest = last.map(|(k, v)| super::history::head_or_unread(k.value().1, v.value()));
        Ok(IndexLoad {
            entries: Some(entries),
            newest,
        })
    }

    /// The count of edits made to doc `id`'s index (`None`: no hold on it), taken before a full
    /// read of its versions, for [`DocStore::fill_version_index`].
    pub(crate) fn version_index_edits(&self, id: DocId) -> Option<u64> {
        self.version_indexes.docs().get(&id).map(|d| d.edits)
    }

    /// Version `vid` of doc `id`'s header, its one row read (`None`: no such version).
    #[track_caller]
    pub(crate) fn version_head(
        &self,
        id: DocId,
        vid: VersionId,
    ) -> Result<Option<VersionInfo>, StoreError> {
        #[cfg(any(test, feature = "differential"))]
        let at = std::panic::Location::caller();
        let r = self.begin_read()?;
        let t = r.open_table(VERSIONS)?;
        let Some(v) = t.get((id, vid))? else {
            return Ok(None);
        };
        #[cfg(any(test, feature = "differential"))]
        crate::differential::note_version_read(at, v.value().len() as u64);
        // one that can't be read is listed as such, as `version_infos` lists it
        let mut head = super::history::head_or_unread(vid, v.value());
        head.unreadable |= self.known_unread(id, vid);
        // the original: the first version, the import's (as `version_infos` tells it)
        if head.reason == VersionReason::Import {
            let first = t.range((id, 0)..=(id, u64::MAX))?.next().transpose()?;
            head.original = first.is_some_and(|(k, _)| k.value().1 == vid);
            head.kit_name = head.original && head.name.as_deref() == Some(super::ORIGINAL_NAME);
        }
        Ok(Some(head))
    }

    /// Doc `id`'s index made again from `entries` (a full read of its versions), unless an edit
    /// was made to it since that read began (`edits`: [`DocStore::version_index_edits`] before
    /// it) or a version row of it was written since (`marks`: [`super::version_marks`] before
    /// it): then nothing, and the next full read fills it. Nothing either when no session holds
    /// it. Returns whether it was filled.
    pub(crate) fn fill_version_index(
        &self,
        id: DocId,
        entries: &[Indexed],
        edits: Option<u64>,
        marks: (u64, u64),
    ) -> bool {
        if crate::beta_plant::planted("index-not-filled") {
            return false;
        }
        let mut docs = self.version_indexes.docs();
        let Some(d) = docs.get_mut(&id) else {
            return false;
        };
        if Some(d.edits) != edits || super::version_marks(id) != marks {
            return false;
        }
        d.entries = Some(entries.iter().map(|e| (e.id, *e)).collect());
        true
    }

    /// Tests only: doc `id`'s index as held (none: empty).
    #[cfg(test)]
    pub(crate) fn version_index_rows_for_tests(&self, id: DocId) -> Vec<Indexed> {
        self.version_indexes
            .docs()
            .get(&id)
            .and_then(|d| d.entries.as_ref())
            .map(|m| m.values().copied().collect())
            .unwrap_or_default()
    }

    /// Tests only: a write of doc `id`'s versions this process counts and the index has nothing
    /// to follow in (as a rename): the headers load again, from the index.
    #[cfg(test)]
    pub(crate) fn count_version_write_for_tests(&self, id: DocId) {
        super::history::versions_written(id, false);
    }

    /// Tests only: version `v` stored behind the index (as no writer of this kit stores one): at
    /// the doc's highest id + 1, with no edit to the index, uncounted. Returns its id.
    #[cfg(test)]
    pub(crate) fn put_version_behind_the_index(&self, id: DocId, v: &super::Version) -> VersionId {
        use redb::ReadableTable;
        let w = self.begin_write(super::WriteAs::Kit).unwrap();
        let vid = {
            let mut t = w.open_table(VERSIONS).unwrap();
            let last = t
                .range((id, 0)..=(id, u64::MAX))
                .unwrap()
                .next_back()
                .transpose()
                .unwrap()
                .map_or(0, |(k, _)| k.value().1);
            t.insert((id, last + 1), super::enc_version(v).as_slice())
                .unwrap();
            last + 1
        };
        w.commit().unwrap();
        crate::differential::wrote_behind_the_index(id);
        vid
    }

    /// Tests only: version `vid` deleted behind the index (a delete, or retention's): its row
    /// only, no edit to the index, uncounted.
    #[cfg(test)]
    pub(crate) fn delete_version_behind_the_index(&self, id: DocId, vid: VersionId) {
        let w = self.begin_write(super::WriteAs::Kit).unwrap();
        w.open_table(VERSIONS)
            .unwrap()
            .remove((id, vid))
            .unwrap()
            .expect("control: the version is there");
        w.commit().unwrap();
        crate::differential::wrote_behind_the_index(id);
    }

    /// Tests only: version `vid`'s row made unreadable, as damage on disk makes it: bytes no kit
    /// wrote, uncounted (no writer of this process wrote them).
    #[cfg(test)]
    pub(crate) fn damage_version_as_on_disk(&self, id: DocId, vid: VersionId) {
        let w = self.begin_write(super::WriteAs::Kit).unwrap();
        w.open_table(VERSIONS)
            .unwrap()
            .insert((id, vid), [0xffu8; 3].as_slice())
            .unwrap();
        w.commit().unwrap();
        crate::differential::wrote_behind_the_index(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(id: VersionId, seq: Seq) -> Indexed {
        Indexed {
            id,
            seq,
            reason: VersionReason::Idle,
            redacted: false,
        }
    }

    fn held(ids: &[VersionId]) -> BTreeMap<VersionId, Indexed> {
        ids.iter().map(|&i| (i, e(i, i * 10))).collect()
    }

    /// A cut's entries are added where the index held the newest version before them, taken as
    /// there when a full read filled them first, and let go (`false`) after a gap.
    #[test]
    fn a_cut_is_added_only_after_the_newest_held() {
        let mut m = held(&[1, 2, 3]);
        assert!(add(&mut m, &[e(4, 40), e(5, 50)]), "row: after the newest");
        assert_eq!(m.keys().copied().collect::<Vec<_>>(), [1, 2, 3, 4, 5]);
        assert!(add(&mut m, &[e(4, 40), e(5, 50)]), "row: already there");
        assert_eq!(m.len(), 5, "row: not added twice");
        assert!(
            !add(&mut m, &[e(7, 70)]),
            "row: a version 6 the index never saw"
        );
        assert!(
            !add(&mut m, &[e(5, 51)]),
            "row: the newest's id with another seq"
        );
        let mut none = BTreeMap::new();
        assert!(add(&mut none, &[e(1, 1)]), "row: a doc's first version");
        assert!(
            !add(&mut BTreeMap::new(), &[e(2, 1)]),
            "row: after versions it never saw"
        );
    }

    /// A transaction's edits are made only when it commits: one dropped leaves every index as it
    /// was; a committed one's edits are made in order and counted; a doc no session holds gets
    /// none.
    #[test]
    fn edits_are_made_only_at_the_commit() {
        let dir = super::super::tests::TmpDir::new("vindex-edits");
        let store = DocStore::open(dir.db()).unwrap();
        let hold = store.hold_version_index(7);
        {
            let mut docs = store.version_indexes.docs();
            docs.get_mut(&7).unwrap().entries = Some(held(&[1, 2]));
        }
        let before = store.version_index_edits(7);
        {
            let w = store.begin_write(super::super::WriteAs::Kit).unwrap();
            remove_in(&w, 7, 1);
            put_in(&w, 7, &[e(3, 30)]);
            drop(w);
        }
        assert_eq!(
            store.version_index_rows_for_tests(7),
            [e(1, 10), e(2, 20)],
            "row: a dropped transaction changes nothing"
        );
        assert_eq!(store.version_index_edits(7), before, "row: nor its count");
        let w = store.begin_write(super::super::WriteAs::Kit).unwrap();
        remove_in(&w, 7, 1);
        put_in(&w, 7, &[e(3, 30)]);
        redacted_in(&w, 7, 2);
        put_in(&w, 8, &[e(1, 1)]);
        w.commit().unwrap();
        let mut two = e(2, 20);
        two.redacted = true;
        assert_eq!(
            store.version_index_rows_for_tests(7),
            [two, e(3, 30)],
            "row: a committed one's edits, in order"
        );
        assert_eq!(
            store.version_index_edits(7),
            before.map(|n| n + 3),
            "row: counted"
        );
        assert_eq!(store.version_index_edits(8), None, "row: doc 8 is not held");
        drop(hold);
        assert_eq!(
            store.version_index_edits(7),
            None,
            "row: it goes with its last hold"
        );
    }

    /// A store a build between two releases wrote holds the index in a table (`version_index`,
    /// here with an entry no version has): the next open drops it, so a rewrite isn't refused,
    /// and nothing is read from it: the doc's index is made by its first lookup, as a full read
    /// lists the versions.
    #[test]
    fn an_open_drops_a_leftover_index_table() {
        use redb::TableHandle;
        let dir = super::super::tests::TmpDir::new("vindex-retired");
        let (id, vids) = {
            let s = DocStore::open(dir.db()).unwrap();
            let id = s.create(&super::super::tests::meta("a.md")).unwrap();
            let v = |seq| super::super::Version {
                seq,
                at_ms: 7,
                reason: VersionReason::Idle,
                name: None,
                authors: Vec::new(),
                content: vec![(
                    "source".into(),
                    crate::doc::Neutral::Text(format!("at {seq}\n")),
                )],
                codec: None,
            };
            let a = s.put_version(id, &v(1)).unwrap();
            let b = s.put_version(id, &v(2)).unwrap();
            (id, vec![a, b])
        };
        {
            let db = redb::Database::open(dir.db()).unwrap();
            let w = db.begin_write().unwrap();
            w.open_table(RETIRED)
                .unwrap()
                .insert((id, 99), [1u8, 0, 0, 0, 0, 0, 0, 0, 9, 0, 0].as_slice())
                .unwrap();
            w.commit().unwrap();
        }
        let s = DocStore::open(dir.db()).unwrap();
        let names: Vec<String> = {
            let r = s.begin_read().unwrap();
            r.list_tables()
                .unwrap()
                .map(|t| t.name().to_owned())
                .collect()
        };
        assert!(
            names.iter().any(|n| n == "versions"),
            "control: the tables are listed: {names:?}"
        );
        assert!(
            !names.iter().any(|n| n == "version_index"),
            "row: the open dropped it: {names:?}"
        );
        s.check_rewritable()
            .expect("row: a rewrite of the store is not refused");
        let hold = s.hold_version_index(id);
        let load = s.version_index(id).unwrap();
        assert!(
            load.entries.is_none(),
            "row: nothing is taken from the dropped table"
        );
        let edits = s.version_index_edits(id);
        let all = s.version_infos(id).unwrap();
        let list: Vec<Indexed> = all.iter().map(Indexed::of).collect();
        let marks = super::super::version_marks(id);
        assert!(
            s.fill_version_index(id, &list, edits, marks),
            "control: filled"
        );
        assert_eq!(
            s.version_index_rows_for_tests(id),
            list,
            "row: the index is the full read's"
        );
        assert_eq!(
            list.iter().map(|e| e.id).collect::<Vec<_>>(),
            vids,
            "row: the two versions, never the dropped table's 99"
        );
        drop(hold);
    }
}
