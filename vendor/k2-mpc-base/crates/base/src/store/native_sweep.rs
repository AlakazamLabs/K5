//! Leftover generations of a native doc's engine store: what a stop between two generations
//! leaves, accepted at open and removed before anything else runs.
//!
//! A doc's engine store is one generation, the one its [`NATIVE_GENS`] row names. A writer that
//! makes the next generation ahead of its switch (its records in slices, then one small
//! transaction that moves the row, then the old generation's rows in pieces) can be stopped
//! with rows of two generations in the store: the next one's before the switch, the old one's
//! after it. The calls that write that way are in `native_stage.rs`, and **nothing in the kit
//! makes them yet** (its cut writes and drops in one transaction, `native_cut.rs`); this reads
//! such a store, so a kit that does make them can share a store with this one.
//!
//! - **Read:** every read of a doc's records names the generation of its row, so leftovers are
//!   never read as the doc's.
//! - **Swept at open:** [`super::DocStore::open_with`] (and the reopen in place after a failed
//!   grouped commit) checks every doc, then removes each leftover row, before it returns the
//!   store and before any rewrite of the file. The sweep works in pieces of at most
//!   [`SWEEP_PIECE_BYTES`] of rows, each its own transaction that waits for the disk; a stop
//!   between two pieces leaves fewer leftovers and the next open goes on. Nothing records the
//!   progress: the rows left are the work left.
//! - **Swept before a rewrite:** [`super::DocStore::rewrite_file`] sweeps under the lock it
//!   copies under, and the copy refuses a store that still holds a leftover, so no purge reports
//!   the store file rewritten while one exists and the new file never holds one. A writer with
//!   a next generation under way on any doc loses those rows to it, and is told so by its next
//!   call, which writes nothing: it writes its records again from the first (`native_stage.rs`).
//! - **An open that only reads** (`DocStore::open_newer`: a format this build reads but doesn't
//!   write) checks the same states and leaves every row where it is.
//!
//! # What an open accepts and refuses
//!
//! "Current" is the generation the doc's row names. Every doc is checked before any row goes.
//! **Damage in one doc is that doc's alone**: the store opens, its other docs open, edit and
//! save, and their leftovers are swept.
//!
//! | The doc's rows | The store | The doc | Its rows | A rewrite, a purge |
//! |---|---|---|---|---|
//! | the current generation alone | opens | loads | nothing to sweep | runs |
//! | the current, and the next (current + 1), whole or in part | opens | loads | the next swept | runs |
//! | the current, and older ones (below it), whole or in part | opens | loads | the older swept | runs |
//! | the current, the next and older ones | opens | loads | all but the current swept | runs |
//! | records, and no generation row ([`NO_GENERATION`]) | opens | refused `MPC-E503` | kept | refused |
//! | a generation past the next one, current + 2 or more ([`NOT_A_LEFTOVER`]) | opens | refused `MPC-E503` | kept | refused |
//! | several generations, the current one's rows missing or not what its row counts (`GEN_COUNT`, `GEN_BYTES`, `GEN_CUT`) | opens | refused `MPC-E503` | kept | refused |
//! | several generations, and a generation row that doesn't decode | opens | refused `MPC-E503` | kept | refused |
//! | one generation alone, not the one its row names | opens | its load is refused | kept | refused |
//! | one generation alone, the one its row names, not what it counts | opens | its load is refused | kept | runs |
//! | the current generation's record 0 not the engine's header, or missing (`NO_HEADER`), alone or beside others | opens | refused `MPC-E503` | kept | refused |
//! | a record 0 a newer engine wrote, or a generation row of a later version than this build's (below) | opens | refused `MPC-E502`, as newer | kept | refused `MPC-E502` |
//! | a whole doc's nonce another doc's, or not in the store's nonce table | refused, not a byte changed | | kept | |
//!
//! - **Nothing of a damaged doc is swept**, at this open or a later one, and nothing is started
//!   over it: a load never reads its rows as "no engine store" ([`check_load`]), and neither a
//!   first engine store nor an engine switch is written over them.
//! - **A damaged doc keeps the file from being rewritten**: which of its rows are the doc's can't
//!   be told, so the copy could carry text a purge was to erase. [`super::DocStore::rewrite_file`]
//!   and every purge are refused before anything changes ([`BLOCKED`]), and a rewrite the store
//!   owes stays owed. [`super::DocStore::rewrite_blockers`] names each such doc, and a session's
//!   purge tells the host ([`crate::session::AuditEvent::PurgeBlocked`]). Deleting the doc removes
//!   all its rows, and the block with them.
//! - **An older generation may be any number below the current one**, not only the one before: a
//!   doc moves to a higher number at each switch, so every lower one is a generation it left. A
//!   higher one is only ever the next: beyond it, the row itself may have been damaged back to
//!   an older number, so what it names isn't served either.
//!
//! **A newer version's doc is not a damaged one.** Nothing outside record 0 says that an engine's
//! format moved: the store's format and features word are the kit's own, and the kit never mirrors
//! the engine's bits there (`features.rs`). So a store a later version used, opened by this one
//! again, can hold a whole doc whose record 0 this engine can't take. It is told apart by the
//! engine's decoder ([`super::native::header_of`]): another format number, a required feature bit it
//! doesn't know, or a record whose own checksum is right and whose layout it can't read. The same
//! for a generation row past this build's version. Such a doc is left alone as a damaged one is, and
//! refused as newer ([`StoreError::NewerData`]): the way out is an update, so no text offers
//! anything else, its blocker says `newer`, and `SessionManager::remove_ownerless_rows` refuses it
//! too.
//!
//! **The nonce checks stay the whole store's** (`MPC-E522` for a nonce of another doc's, `MPC-E503`
//! for one the table doesn't list). They are not about one doc's rows: a nonce is never used twice
//! in one store, and that rule is kept by the one table every doc shares. A nonce two docs hold
//! doesn't say which of them has it wrongly, so refusing one would be a guess; and a nonce the
//! table doesn't list says the table isn't the one these engine stores were made under (a file put
//! together from parts of others), so it can't vouch for any doc's, nor for the next one made.
//!
//! **The row is read before its MAC can be checked**: it is sealed with the doc's own key, which
//! an open doesn't have. So a doc with leftovers is swept only when the generation its row names
//! is all there: the row's record count, byte total and cut figures against that generation's
//! rows, and record 0 the doc's own header. A row damaged into naming another generation fails
//! that check. A doc with one generation is checked as it always was, by its first row, and its
//! load checks the MAC.
//!
//! **Cost**: at open one seek into the records per native doc and one more, whatever the docs
//! hold; only a doc with leftovers has its current generation read through. A load takes two
//! seeks before it reads the log and the same two before it reads the records.
//!
//! **A build without the native engine** never removes or changes a native doc's rows. It opens
//! such a store, and refuses to rewrite it (`MPC-E169`, the store unchanged) until a build with
//! the engine has opened it, since its copy would carry the leftovers along.

use std::ops::Bound;

use redb::{ReadTransaction, TableDefinition};

use super::native::{NATIVE_GENS, NATIVE_RECORDS};
use super::{DocId, StoreError};

#[cfg(feature = "native")]
use super::native::{
    cross_check, gen_fields, gens_row_newer, header_of, planted, Header, NativePlant, GEN_COUNT,
    NO_HEADER,
};
#[cfg(feature = "native")]
use redb::ReadableTable;

/// The refusal of a store holding engine records of a doc with no generation row: which
/// generation would be the doc's is nowhere written, so none is taken and none removed.
pub(crate) const NO_GENERATION: &str = "engine records of a doc with no generation row";

/// The refusal of a doc whose records reach past its next generation: no writer leaves one.
#[cfg(feature = "native")]
pub(crate) const NOT_A_LEFTOVER: &str =
    "engine records of a generation past the one after the doc's current";

/// A rewrite's refusal of a store that still holds leftovers when its rows are copied.
#[cfg(feature = "native")]
pub(crate) const LEFTOVERS: &str = "a rewrite of a store holding another generation's records";

/// A rewrite's refusal of a store holding a damaged doc, which
/// [`super::DocStore::rewrite_blockers`] names.
pub(crate) const BLOCKED: &str =
    "a native doc of this store is damaged, so the store's file can't \
     be rewritten and nothing is purged (DocStore::rewrite_blockers names the doc; deleting it \
     clears this)";

/// What [`super::DocStore::rewrite_blockers`] says of a native doc a newer version wrote.
#[cfg(feature = "native")]
pub(crate) const NEWER: &str = "written by a newer version than this build: update to open it";

/// The table [`StoreError::NewerData`] names when one doc's load is refused as newer
/// (its message is then that doc's: `newer_data_guidance`).
pub(crate) const NEWER_DOC: &str = "native_records, record 0";

/// What [`super::DocStore::rewrite_blockers`] says of a native doc a build without the engine
/// can't judge.
#[cfg(not(feature = "native"))]
pub(crate) const NEEDS_ENGINE: &str = "records of two generations, and no native engine here to \
     tell which are the doc's";

/// What one transaction of the sweep removes at most, counted as the rows' keys and values: a
/// larger single row goes alone.
#[cfg(feature = "native")]
pub(crate) const SWEEP_PIECE_BYTES: usize = 1 << 20;

/// A record row's key, in bytes.
#[cfg(feature = "native")]
const ROW_KEY_BYTES: usize = 24;

/// [`NATIVE_RECORDS`]'s key: `(doc, generation, index)`.
type Key = (u64, u64, u64);

/// [`NATIVE_RECORDS`] as a read transaction opens it.
type Records = redb::ReadOnlyTable<Key, &'static [u8]>;

/// A table as `r` opens it; `None` when the store doesn't have it.
fn open<K: redb::Key + 'static, V: redb::Value + 'static>(
    r: &ReadTransaction,
    def: TableDefinition<'_, K, V>,
) -> Result<Option<redb::ReadOnlyTable<K, V>>, StoreError> {
    match r.open_table(def) {
        Ok(t) => Ok(Some(t)),
        Err(redb::TableError::TableDoesNotExist(_)) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// A record row.
pub(super) struct Row {
    doc: DocId,
    pub(super) gen: u64,
    #[cfg_attr(not(feature = "native"), allow(dead_code))]
    pub(super) index: u64,
    #[cfg_attr(not(feature = "native"), allow(dead_code))]
    pub(super) record: Vec<u8>,
}

/// The first record row at or after `from`, in key order: one seek.
fn first_from(t: &Records, from: Bound<Key>) -> Result<Option<Row>, StoreError> {
    #[cfg(all(test, feature = "native"))]
    hooks::SEEKS.with(|n| n.set(n.get() + 1));
    let Some(kv) = t.range::<Key>((from, Bound::Unbounded))?.next() else {
        return Ok(None);
    };
    let (k, v) = kv?;
    let (doc, gen, index) = k.value();
    Ok(Some(Row {
        doc,
        gen,
        index,
        record: v.value().to_vec(),
    }))
}

/// A doc's rows in the engine store's tables, as [`each_doc`] finds them.
pub(super) struct DocRows<'a> {
    pub(super) doc: DocId,
    /// Its generation row's bytes; `None` when it has none.
    #[cfg_attr(not(feature = "native"), allow(dead_code))]
    pub(super) gens_row: Option<&'a [u8]>,
    /// Its first record row; `None` when it has none.
    #[cfg_attr(not(feature = "native"), allow(dead_code))]
    pub(super) first: Option<Row>,
    /// Whether it has rows of a generation after the first row's.
    pub(super) several: bool,
}

/// Every doc with a generation row or a record, in id order, given to `visit` with the records
/// table (`None`: the store has none). One seek per doc with records and one more; a doc of
/// several generations takes another.
pub(super) fn each_doc(
    r: &ReadTransaction,
    mut visit: impl FnMut(Option<&Records>, DocRows<'_>) -> Result<(), StoreError>,
) -> Result<(), StoreError> {
    let records = open(r, NATIVE_RECORDS)?;
    let from = |b: Bound<Key>| records.as_ref().map_or(Ok(None), |t| first_from(t, b));
    let gens = open(r, NATIVE_GENS)?;
    let mut rows = match &gens {
        Some(t) => Some(redb::ReadableTable::iter(t)?),
        None => None,
    };
    let mut next_row = || rows.as_mut().and_then(Iterator::next).transpose();
    let mut row = next_row()?;
    let mut next = from(Bound::Included((0, 0, 0)))?;
    loop {
        let doc = match (&row, &next) {
            (Some((d, _)), Some(n)) => d.value().min(n.doc),
            (Some((d, _)), None) => d.value(),
            (None, Some(n)) => n.doc,
            (None, None) => return Ok(()),
        };
        let mine = row.take_if(|(d, _)| d.value() == doc);
        let first = next.take_if(|n| n.doc == doc);
        let mut several = false;
        if let Some(f) = &first {
            next = from(Bound::Excluded((doc, f.gen, u64::MAX)))?;
            several = next.as_ref().is_some_and(|n| n.doc == doc);
            if several {
                next = from(Bound::Excluded((doc, u64::MAX, u64::MAX)))?;
            }
        }
        visit(
            records.as_ref(),
            DocRows {
                doc,
                gens_row: mine.as_ref().map(|(_, v)| v.value()),
                first,
                several,
            },
        )?;
        if mine.is_some() {
            row = next_row()?;
        }
    }
}

/// A doc holding rows of generations other than its current one, which the check found whole
/// (module docs).
#[cfg(feature = "native")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Leftover {
    doc: DocId,
    current: u64,
}

/// What a doc's rows are, by the states of the module docs. A doc that isn't damaged comes with
/// its engine store's nonce, for the open's check of the store's nonce table
/// ([`super::native::check_native`]).
#[cfg(feature = "native")]
pub(super) enum Judged {
    /// One generation, its record 0 the engine's header: nothing to sweep. Whether the rows are
    /// the ones the row names is the load's to check.
    One([u8; 16]),
    /// The current generation, whole, and rows a sweep removes.
    Leftover(Leftover, [u8; 16]),
    /// Damaged: which rows are the doc's, or whether they are an engine store at all, can't be
    /// told. Nothing of it is ever swept, its load is refused as this, and so is every rewrite of
    /// the store.
    Damaged(&'static str),
    /// Written by a newer version than this build (its engine's, or the kit's generation row):
    /// nothing is wrong with it. Left alone as damage is, and refused as newer, never as damage:
    /// the way out is an update.
    Newer,
}

/// What `d`'s rows are ([`Judged`]).
#[cfg(feature = "native")]
pub(super) fn judge(records: Option<&Records>, d: &DocRows<'_>) -> Result<Judged, StoreError> {
    let first = d.first.as_ref();
    // what the lowest generation's record 0 is, when it is there
    let lowest = match first.filter(|f| f.index == 0) {
        Some(f) => header_of(&f.record),
        None => Header::None,
    };
    if lowest == Header::Newer || d.gens_row.is_some_and(gens_row_newer) {
        return Ok(Judged::Newer);
    }
    let damaged = |what| Ok(Judged::Damaged(what));
    let Some(row) = d.gens_row else {
        if let (true, Some(f), Header::Known(nonce)) =
            (planted(NativePlant::UnnamedRecordsSwept), first, lowest)
        {
            let (doc, current) = (d.doc, f.gen);
            return Ok(Judged::Leftover(Leftover { doc, current }, nonce));
        }
        return damaged(NO_GENERATION);
    };
    if !d.several {
        return match lowest {
            Header::Known(nonce) => Ok(Judged::One(nonce)),
            _ => damaged(NO_HEADER),
        };
    }
    let current = match whole_current(records, d.doc, row) {
        Ok(current) => current,
        Err(StoreError::Corrupt(what)) => return damaged(what),
        Err(e) => return Err(e),
    };
    let header = match records {
        Some(t) => t.get((d.doc, current, 0))?,
        None => None,
    };
    let doc = d.doc;
    match header.map_or(Header::None, |v| header_of(v.value())) {
        Header::Known(nonce) => Ok(Judged::Leftover(Leftover { doc, current }, nonce)),
        Header::Newer => Ok(Judged::Newer),
        Header::None => damaged(NO_HEADER),
    }
}

/// The generation `row` names, of a doc of several: whole in `records`, with no other past the
/// next one (module docs). Else refused as damage.
#[cfg(feature = "native")]
fn whole_current(records: Option<&Records>, doc: DocId, row: &[u8]) -> Result<u64, StoreError> {
    let g = gen_fields(row)?;
    let highest = highest_gen(records, doc)?.unwrap_or(0);
    if highest.saturating_sub(g.gen) > 1 && !planted(NativePlant::AnyGenerationSwept) {
        return Err(StoreError::Corrupt(NOT_A_LEFTOVER));
    }
    if !planted(NativePlant::SweptUnchecked) {
        cross_check(records, doc, &g)?;
    }
    Ok(g.gen)
}

/// The highest generation doc `doc` has a record of: one seek.
#[cfg(feature = "native")]
fn highest_gen(records: Option<&Records>, doc: DocId) -> Result<Option<u64>, StoreError> {
    let Some(t) = records else {
        return Ok(None);
    };
    let last = t
        .range((doc, 0, 0)..=(doc, u64::MAX, u64::MAX))?
        .next_back();
    Ok(last.transpose()?.map(|(k, _)| k.value().1))
}

/// A load's check of doc `doc`, before anything of it is served: the same states as the open's,
/// since the store stays open with a damaged doc in it. Refused as damage: records with no
/// generation row (never "no engine store", which a new generation 0 could be written over), and
/// every state [`judge`] calls damaged. The current generation with the next one beside it is
/// read: a writer making the next one leaves the doc open. Two seeks for a doc of one
/// generation.
#[cfg(feature = "native")]
pub(super) fn check_load(r: &ReadTransaction, doc: DocId) -> Result<(), StoreError> {
    #[cfg(test)]
    hooks::LOADS.with(|n| n.set(n.get() + 1));
    if planted(NativePlant::DamagedServed) {
        return Ok(());
    }
    let records = open(r, NATIVE_RECORDS)?;
    let first = match &records {
        Some(t) => first_from(t, Bound::Included((doc, 0, 0)))?.filter(|f| f.doc == doc),
        None => None,
    };
    let row = match open(r, NATIVE_GENS)? {
        Some(g) => g.get(doc)?,
        None => None,
    };
    if first.is_none() && row.is_none() {
        return Ok(());
    }
    let d = DocRows {
        doc,
        gens_row: row.as_ref().map(|v| v.value()),
        several: highest_gen(records.as_ref(), doc)? != first.as_ref().map(|f| f.gen),
        first,
    };
    match judge(records.as_ref(), &d)? {
        Judged::Damaged(what) => Err(StoreError::Corrupt(what)),
        Judged::Newer => Err(StoreError::NewerData {
            table: NEWER_DOC.into(),
        }),
        _ => Ok(()),
    }
}

/// Whether `w`'s store holds an engine record of doc `doc`.
#[cfg(feature = "native")]
pub(super) fn holds_records(w: &redb::WriteTransaction, doc: DocId) -> Result<bool, StoreError> {
    if !super::history::has_table(w, redb::TableHandle::name(&NATIVE_RECORDS))? {
        return Ok(false);
    }
    let t = w.open_table(NATIVE_RECORDS)?;
    let mut rows = t.range((doc, 0, 0)..=(doc, u64::MAX, u64::MAX))?;
    let held = rows.next().transpose()?.is_some();
    Ok(held)
}

/// A doc a rewrite is refused for, and why.
struct Blocked {
    doc: DocId,
    what: &'static str,
    /// A newer version wrote it: not damage.
    newer: bool,
}

impl Blocked {
    fn damaged(doc: DocId, what: &'static str) -> Self {
        let newer = false;
        Blocked { doc, what, newer }
    }
}

/// What stands in the way of a rewrite, and what its sweep removes first.
struct Copyable {
    #[cfg(feature = "native")]
    left: Vec<Leftover>,
    /// The docs a rewrite is refused for.
    blocked: Vec<Blocked>,
}

/// [`Copyable`] of `r`'s store: the open's check of every doc, and a doc whose only generation
/// isn't the one its row names (its rows may be a leftover's, and a copy would carry them).
#[cfg(feature = "native")]
fn copyable(r: &ReadTransaction) -> Result<Copyable, StoreError> {
    let mut c = Copyable {
        left: Vec::new(),
        blocked: Vec::new(),
    };
    each_doc(r, |records, d| {
        match judge(records, &d)? {
            Judged::Leftover(l, _) => c.left.push(l),
            Judged::Damaged(what) => c.blocked.push(Blocked::damaged(d.doc, what)),
            Judged::Newer => c.blocked.push(Blocked {
                doc: d.doc,
                what: NEWER,
                newer: true,
            }),
            Judged::One(_) => {
                if let (Some(row), Some(f)) = (d.gens_row, &d.first) {
                    match gen_fields(row) {
                        Ok(g) if g.gen == f.gen => {}
                        Ok(_) => c.blocked.push(Blocked::damaged(d.doc, GEN_COUNT)),
                        Err(StoreError::Corrupt(what)) => {
                            c.blocked.push(Blocked::damaged(d.doc, what))
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
        }
        Ok(())
    })?;
    Ok(c)
}

/// [`Copyable`] without the native engine: a doc's rows aren't this build's to judge or sweep,
/// so any doc of several generations, or with records and no generation row, is in the way.
#[cfg(not(feature = "native"))]
fn copyable(r: &ReadTransaction) -> Result<Copyable, StoreError> {
    let mut c = Copyable {
        blocked: Vec::new(),
    };
    each_doc(r, |_, d| {
        if d.gens_row.is_none() {
            c.blocked.push(Blocked::damaged(d.doc, NO_GENERATION));
        } else if d.several {
            c.blocked.push(Blocked::damaged(d.doc, NEEDS_ENGINE));
        }
        Ok(())
    })?;
    Ok(c)
}

/// The refusal of a rewrite `blocked` stands in the way of, if any: a newer version's data
/// ([`StoreError::NewerData`], the kit's own for a rewrite that needs the newer build) when one of
/// them is that, whatever else is there; else damage ([`BLOCKED`]). Without
/// the native engine, the first doc's own refusal, since a build with the engine opens the store
/// and may clear it.
fn refusal(r: &ReadTransaction, blocked: &[Blocked]) -> Result<Option<StoreError>, StoreError> {
    let Some(b) = blocked.first() else {
        return Ok(None);
    };
    #[cfg(not(feature = "native"))]
    if let Some(meta) = meta_of(r, b.doc)? {
        return Ok(Some(StoreError::NativeEngineMissing {
            stored: meta.engine,
            stored_format: meta.engine_format,
        }));
    }
    let _ = (r, b);
    if blocked.iter().any(|b| b.newer) {
        return Ok(Some(StoreError::NewerData {
            table: "native_records".into(),
        }));
    }
    Ok(Some(StoreError::Corrupt(BLOCKED)))
}

/// Doc `doc`'s metadata; `None` when the store has no such doc.
fn meta_of(r: &ReadTransaction, doc: DocId) -> Result<Option<super::DocMeta>, StoreError> {
    let Some(docs) = open(r, super::DOCS)? else {
        return Ok(None);
    };
    let meta = docs.get(doc)?;
    meta.map(|m| super::dec_meta(m.value())).transpose()
}

/// Why `r`'s store can't be rewritten, if it can't: a doc [`super::DocStore::rewrite_blockers`]
/// names. What a rewrite sweeps is not in the way. Reads only.
pub(super) fn blocked(r: &ReadTransaction) -> Result<Option<StoreError>, StoreError> {
    refusal(r, &copyable(r)?.blocked)
}

/// [`blocked`] as a refusal.
pub(super) fn check_rewritable(r: &ReadTransaction) -> Result<(), StoreError> {
    blocked(r)?.map_or(Ok(()), Err)
}

/// The copy's own check, whatever ran before it: `r`'s store holds no leftover and no damaged
/// doc.
pub(super) fn check_none_left(r: &ReadTransaction) -> Result<(), StoreError> {
    let c = copyable(r)?;
    if let Some(e) = refusal(r, &c.blocked)? {
        return Err(e);
    }
    #[cfg(feature = "native")]
    if !c.left.is_empty() && !planted(NativePlant::RewriteCarriesLeftovers) {
        return Err(StoreError::Corrupt(LEFTOVERS));
    }
    Ok(())
}

/// A doc that keeps the store's file from being rewritten, so every purge is refused while the
/// store holds it ([`super::DocStore::rewrite_blockers`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RewriteBlocker {
    /// The doc's id.
    pub doc: DocId,
    /// Its key; `None` when the store has only engine records under that id, and no doc.
    pub key: Option<super::DocKey>,
    /// What is wrong with it: a fixed text, never content.
    pub what: &'static str,
    /// A newer version than this build wrote it: nothing is wrong with it, and the way out is an
    /// update. Offer no other: the doc is whole.
    pub newer: bool,
}

impl super::DocStore {
    /// The docs that keep this store's file from being rewritten, with what is wrong with each:
    /// native docs whose engine store is damaged so that which of its records are the doc's
    /// can't be told (or, in a build without the native engine, one this build can't judge).
    /// While there is one, [`super::DocStore::rewrite_file`] and every purge are refused before
    /// anything changes, since the new file could carry text a purge was to erase; every other
    /// doc opens, edits and saves as usual. Deleting the doc
    /// ([`crate::session::SessionManager::delete_doc`]) clears it. Empty for a healthy store.
    /// Reads only.
    pub fn rewrite_blockers(&self) -> Result<Vec<RewriteBlocker>, StoreError> {
        let r = self.begin_read()?;
        let mut out = Vec::new();
        for Blocked { doc, what, newer } in copyable(&r)?.blocked {
            let key = meta_of(&r, doc)?.map(|m| m.key);
            out.push(RewriteBlocker {
                doc,
                key,
                what,
                newer,
            });
        }
        Ok(out)
    }

    /// Why the store's file can't be rewritten, when a doc of it is in the way
    /// ([`DocStore::rewrite_blockers`](super::DocStore::rewrite_blockers)).
    pub(crate) fn rewrite_blocked(&self) -> Result<Option<StoreError>, StoreError> {
        blocked(&*self.begin_read()?)
    }
}

/// The docs (or ids no doc has) whose engine records a newer version than this build wrote; none
/// in a build without the native engine, which can't tell.
pub(super) fn newer_docs(r: &ReadTransaction) -> Result<Vec<DocId>, StoreError> {
    let blocked = copyable(r)?.blocked.into_iter();
    Ok(blocked.filter(|b| b.newer).map(|b| b.doc).collect())
}

/// The open's sweep of the leftovers its check found ([`super::native::check_native`]).
#[cfg(feature = "native")]
pub(super) fn sweep_at_open(db: &redb::Database, left: &[Leftover]) -> Result<(), StoreError> {
    if planted(NativePlant::OpenSweepSkipped) {
        return Ok(());
    }
    sweep(db, left)
}

/// The sweep before a rewrite, on the database the rewrite holds alone. No read transaction of
/// its own outlives it.
#[cfg(feature = "native")]
pub(super) fn sweep_before_rewrite(db: &redb::Database) -> Result<(), StoreError> {
    if planted(NativePlant::RewriteSweepSkipped) || planted(NativePlant::RewriteCarriesLeftovers) {
        return Ok(());
    }
    let left = {
        let r = db.begin_read()?;
        let c = copyable(&r)?;
        if let Some(e) = refusal(&r, &c.blocked)? {
            return Err(e);
        }
        c.left
    };
    sweep(db, &left)
}

/// What is left of one piece ([`SWEEP_PIECE_BYTES`]).
#[cfg(feature = "native")]
pub(super) struct Piece {
    left: usize,
    empty: bool,
}

#[cfg(feature = "native")]
impl Piece {
    /// A piece no row has joined.
    pub(super) fn new() -> Self {
        Piece {
            left: piece_bytes(),
            empty: true,
        }
    }

    /// Whether a row holding `record` joins the piece (a piece's first row always does).
    pub(super) fn takes(&mut self, record: &[u8]) -> bool {
        let bytes = ROW_KEY_BYTES + record.len();
        if bytes > self.left && !self.empty {
            return false;
        }
        self.left = self.left.saturating_sub(bytes);
        self.empty = false;
        true
    }
}

/// Remove every row of `left`'s docs but their current generation's, in pieces, each committed
/// durable on its own (module docs). With nothing left over it begins no transaction.
#[cfg(feature = "native")]
fn sweep(db: &redb::Database, left: &[Leftover]) -> Result<(), StoreError> {
    let mut docs = left.iter().peekable();
    while docs.peek().is_some() {
        let mut w = db.begin_write()?;
        if planted(NativePlant::SweepNotDurable) {
            w.set_durability(redb::Durability::None);
        }
        let mut piece = Piece::new();
        while let Some(l) = docs.peek() {
            if !sweep_doc(&w, **l, &mut piece)? {
                break;
            }
            docs.next();
        }
        #[cfg(test)]
        hooks::stop(hooks::Stop::Before)?;
        w.commit()?;
        #[cfg(test)]
        hooks::stop(hooks::Stop::After)?;
    }
    Ok(())
}

/// The piece's rows of doc `l.doc`, in key order; `true` once none but the current generation's
/// is left. The doc's row is read again in the transaction that removes them: only rows of a
/// generation it doesn't name ever go.
#[cfg(feature = "native")]
fn sweep_doc(
    w: &redb::WriteTransaction,
    l: Leftover,
    piece: &mut Piece,
) -> Result<bool, StoreError> {
    let named = match w.open_table(NATIVE_GENS)?.get(l.doc)? {
        Some(v) => gen_fields(v.value())?.gen,
        None if planted(NativePlant::UnnamedRecordsSwept) => l.current,
        None => return Err(StoreError::Corrupt(NO_GENERATION)),
    };
    if named != l.current {
        return Err(StoreError::Corrupt(
            "a native doc's generation moved under the sweep of its leftovers",
        ));
    }
    let below = (l.current > 0).then(|| (l.doc, 0, 0)..=(l.doc, l.current - 1, u64::MAX));
    let above =
        (l.current < u64::MAX).then(|| (l.doc, l.current + 1, 0)..=(l.doc, u64::MAX, u64::MAX));
    let mut others: Vec<_> = below.into_iter().chain(above).collect();
    if planted(NativePlant::CurrentGenerationSwept) {
        others = vec![(l.doc, 0, 0)..=(l.doc, u64::MAX, u64::MAX)];
    }
    Ok(remove_piece(w, others, piece)?.1)
}

/// Remove the piece's rows in `ranges` of [`NATIVE_RECORDS`], in key order: how many went, and
/// whether none is left there.
#[cfg(feature = "native")]
pub(super) fn remove_piece(
    w: &redb::WriteTransaction,
    ranges: impl IntoIterator<Item = std::ops::RangeInclusive<Key>>,
    piece: &mut Piece,
) -> Result<(usize, bool), StoreError> {
    let mut t = w.open_table(NATIVE_RECORDS)?;
    let mut gone: Vec<Key> = Vec::new();
    let mut whole = true;
    'rows: for range in ranges {
        for kv in t.range(range)? {
            let (k, v) = kv?;
            if !piece.takes(v.value()) {
                whole = false;
                break 'rows;
            }
            gone.push(k.value());
        }
    }
    let n = gone.len();
    for k in gone {
        t.remove(k)?;
    }
    Ok((n, whole))
}

/// The sweep's piece, in bytes.
#[cfg(feature = "native")]
fn piece_bytes() -> usize {
    #[cfg(test)]
    if let Some(n) = hooks::PIECE_BYTES.with(std::cell::Cell::get) {
        return n;
    }
    SWEEP_PIECE_BYTES
}

/// Test builds only: stops and counts of this thread's sweeps.
#[cfg(all(test, feature = "native"))]
pub(crate) mod hooks {
    use super::StoreError;
    use std::cell::Cell;

    /// The error of a sweep a row stopped.
    pub(crate) const STOPPED: &str = "test: a sweep stopped";

    /// Where a piece is stopped, as a process stopped there would be.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum Stop {
        /// Its rows removed in the transaction, not committed.
        Before,
        /// Its transaction committed.
        After,
    }

    thread_local! {
        /// Stop the sweep's piece of this number (from 1) there.
        pub(crate) static STOP: Cell<Option<(Stop, u64)>> = const { Cell::new(None) };
        /// Run once at the stop, before the sweep gives up (a row: the disk at that point).
        pub(crate) static AT_STOP: Cell<Option<Box<dyn FnOnce()>>> = const { Cell::new(None) };
        /// The pieces committed.
        pub(crate) static PIECES: Cell<u64> = const { Cell::new(0) };
        /// The sweep's piece, in place of [`super::SWEEP_PIECE_BYTES`].
        pub(crate) static PIECE_BYTES: Cell<Option<usize>> = const { Cell::new(None) };
        /// The loads checked ([`super::check_load`]).
        pub(crate) static LOADS: Cell<u64> = const { Cell::new(0) };
        /// The walk's seeks into the records.
        pub(crate) static SEEKS: Cell<u64> = const { Cell::new(0) };
    }

    /// The end of a piece's removals (`Before`) or of its commit (`After`).
    pub(super) fn stop(at: Stop) -> Result<(), StoreError> {
        let n = PIECES.with(Cell::get);
        let n = match at {
            Stop::Before => n + 1,
            Stop::After => {
                PIECES.with(|p| p.set(n + 1));
                n + 1
            }
        };
        if STOP.with(Cell::get) == Some((at, n)) {
            if let Some(f) = AT_STOP.with(Cell::take) {
                f();
            }
            return Err(StoreError::Corrupt(STOPPED));
        }
        Ok(())
    }
}

/// Test builds only: a way a native doc's rows are damaged
/// ([`super::DocStore::damage_native_for_tests`]).
#[cfg(all(test, feature = "native"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Damage {
    /// Its generation row is gone.
    NoGeneration,
    /// It has a record two generations past its current one.
    PastTheNext,
}

#[cfg(all(test, feature = "native"))]
impl super::DocStore {
    /// Test builds only: damage doc `doc`'s rows in the open store, as `how` says.
    pub(crate) fn damage_native_for_tests(&self, doc: DocId, how: Damage) {
        let w = self.begin_write(super::WriteAs::Kit).unwrap();
        match how {
            Damage::NoGeneration => {
                w.open_table(NATIVE_GENS).unwrap().remove(doc).unwrap();
            }
            Damage::PastTheNext => {
                let row = w.open_table(NATIVE_GENS).unwrap();
                let g = gen_fields(row.get(doc).unwrap().unwrap().value()).unwrap();
                let mut t = w.open_table(NATIVE_RECORDS).unwrap();
                t.insert((doc, g.gen + 2, 0), b"past the next".as_slice())
                    .unwrap();
            }
        }
        w.commit().unwrap();
    }

    /// Test builds only: the loads this thread checked so far ([`check_load`]).
    pub(crate) fn native_load_checks_for_tests() -> u64 {
        hooks::LOADS.with(std::cell::Cell::get)
    }
}
