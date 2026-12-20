//! Rows under an id no doc of the store has: listed on demand ([`DocStore::ownerless_rows`]) and
//! removed at a host's call, one id at a time
//! ([`crate::session::SessionManager::remove_ownerless_rows`]).
//!
//! Every write of the kit leaves a store without any: a doc's own row (`docs`) is written in one
//! transaction with its first rows, a delete erases all of them in one, and what an older kit's
//! delete left is swept at the next open ([`super::sweep_orphans`]). So rows under an id without
//! its own row mean the store was damaged: the doc was lost, and these may be the last copy of it.
//! The kit never removes them by itself.
//!
//! **One list, one erase.** The listing walks [`DOC_TABLES`], the removal runs what a doc's delete
//! runs over the same list ([`super::delete`]), so a per-doc table added later is in both.
//!
//! **What the removal erases**, in one transaction that waits for the disk: every row under the
//! id in every per-doc table, its `paths` entry if that survived, its version floor and lost
//! ranges (`meta`), and the nonces listed for it (which a doc's delete keeps). Its blob
//! references are released as a delete releases them, so a blob another doc uses stays and one
//! nothing uses goes after the usual grace; its chunked versions' segment files go with it.

use std::collections::{BTreeMap, HashMap, HashSet};

use redb::{ReadableTable, TableHandle};

use super::WriteAs;
use super::{dec_meta, native, native_sweep, DocId, DocKey, DocStore, StoreError};
use super::{DOCS, DOC_TABLES, PATHS};
use crate::beta_plant::planted;

/// The rows a store holds under an id no doc of it has ([`DocStore::ownerless_rows`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct OwnerlessRows {
    /// The id.
    pub id: DocId,
    /// The key the path index still has for it: the lost doc's. `None` when that went too.
    pub key: Option<DocKey>,
    /// The per-doc tables with rows under it, by name.
    pub tables: Vec<&'static str>,
    /// A newer version than this build wrote its engine records: nothing this build removes; the
    /// way out is an update. Only a build with the native engine can tell.
    pub newer: bool,
}

/// What [`crate::session::SessionManager::remove_ownerless_rows`] removed: the key and counts
/// only.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct OwnerlessRowsRemoved {
    /// The id the rows were under.
    pub id: DocId,
    /// The key the path index had for it ([`OwnerlessRows::key`]).
    pub key: Option<DocKey>,
    /// The rows removed from the per-doc tables, and their values' bytes, summed.
    pub rows: u64,
    pub bytes: u64,
}

/// What [`DocStore::remove_ownerless_rows`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OwnerlessRemoval {
    Removed(OwnerlessRowsRemoved),
    /// Nothing: the store has a doc with that id.
    HasDoc(DocKey),
    /// Nothing: no per-doc table has a row under that id.
    NotListed,
    /// Nothing: there are engine records under it, which a build without the native engine can't
    /// judge.
    #[cfg_attr(feature = "native", allow(dead_code))]
    NeedsEngine,
}

impl DocStore {
    /// The ids the store holds rows under though no doc of it has them, in id order: docs whose
    /// own row was lost to damage. Empty for a healthy store. They are in nobody's way (only
    /// engine records are, when [`DocStore::rewrite_blockers`] names them), and nothing removes
    /// them but [`crate::session::SessionManager::remove_ownerless_rows`].
    ///
    /// Reads only, and only when asked: one seek per doc in each per-doc table, with one look at
    /// the doc's own row.
    pub fn ownerless_rows(&self) -> Result<Vec<OwnerlessRows>, StoreError> {
        let r = self.begin_read()?;
        let there: HashSet<String> = r.list_tables()?.map(|t| t.name().to_owned()).collect();
        let mut found: BTreeMap<DocId, Vec<&'static str>> = BTreeMap::new();
        let docs = r.open_table(DOCS)?;
        for (t, _) in DOC_TABLES {
            if !there.contains(t.name()) {
                continue;
            }
            let mut from = Some(0);
            while let Some(at) = from {
                let Some(id) = t.first_doc_at(&r, at)? else {
                    break;
                };
                if docs.get(id)?.is_none() {
                    found.entry(id).or_default().push(t.name());
                }
                from = id.checked_add(1);
            }
        }
        if found.is_empty() {
            return Ok(Vec::new());
        }
        let mut keys = HashMap::new();
        for kv in r.open_table(PATHS)?.iter()? {
            let (k, v) = kv?;
            if found.contains_key(&v.value()) {
                // the index joins space and path with NUL (`DocKey::index`)
                if let Some((space, path)) = k.value().split_once('\u{0}') {
                    let (space, path) = (space.to_owned(), path.to_owned());
                    keys.insert(v.value(), DocKey { space, path });
                }
            }
        }
        let newer = if found.values().flatten().any(|t| engine_table(t)) {
            native_sweep::newer_docs(&r)?
        } else {
            Vec::new()
        };
        Ok(found
            .into_iter()
            .map(|(id, tables)| OwnerlessRows {
                id,
                key: keys.remove(&id),
                tables,
                newer: newer.contains(&id),
            })
            .collect())
    }

    /// Remove everything under `id`, which no doc of the store has (module docs), at `now_ms`
    /// (host clock). Only an id [`DocStore::ownerless_rows`] names, and not one a newer version's
    /// records are under ([`StoreError::NewerData`]); nothing is written for any other, nor while
    /// a doc with that id is in the store (looked up in the same transaction).
    pub(crate) fn remove_ownerless_rows(
        &self,
        id: DocId,
        now_ms: u64,
    ) -> Result<OwnerlessRemoval, StoreError> {
        let listed = self.ownerless_rows()?.into_iter().find(|o| o.id == id);
        // a barrier (grouped commits, `group.rs`)
        let w = self.begin_barrier("ownerless-rows", WriteAs::Kit)?;
        let key = match w.open_table(DOCS)?.get(id)? {
            Some(m) => Some(dec_meta(m.value())?.key),
            None => None,
        };
        if let Some(key) = key.filter(|_| !planted("ownerless-doc-unchecked")) {
            return Ok(OwnerlessRemoval::HasDoc(key));
        }
        let Some(listed) = listed else {
            return Ok(OwnerlessRemoval::NotListed);
        };
        // a newer version's, and whole: its own version reads it
        if listed.newer {
            return Err(StoreError::NewerData {
                table: "native_records".into(),
            });
        }
        #[cfg(not(feature = "native"))]
        if listed.tables.iter().any(|t| engine_table(t)) {
            return Ok(OwnerlessRemoval::NeedsEngine);
        }
        let mut gone = OwnerlessRowsRemoved {
            id,
            key: listed.key,
            rows: 0,
            bytes: 0,
        };
        for (t, _) in DOC_TABLES {
            let (rows, bytes) = t.tally(&w, id)?;
            gone.rows += rows;
            gone.bytes += bytes;
        }
        if !planted("ownerless-path-kept") {
            w.open_table(PATHS)?.retain(|_, v| v != id)?;
        }
        #[cfg(feature = "native")]
        self.end_native_stage(id, super::native_stage::StageEnd::Deleted);
        super::delete::erase_rows(&w, &self.threads_live, id, None, now_ms)?;
        if planted("ownerless-next-id-too") {
            super::delete::erase_rows(&w, &self.threads_live, id + 1, None, now_ms)?;
        }
        if super::history::has_table(&w, native::NATIVE_NONCES.name())? {
            w.open_table(native::NATIVE_NONCES)?
                .retain(|_, owner| owner != id)?;
        }
        #[cfg(test)]
        if hooks::STOP.with(|s| s.replace(false)) {
            return Err(StoreError::Corrupt(hooks::STOPPED));
        }
        w.commit()?;
        Ok(OwnerlessRemoval::Removed(gone))
    }
}

/// Whether `table` holds a native doc's engine store.
fn engine_table(table: &str) -> bool {
    [native::NATIVE_RECORDS.name(), native::NATIVE_GENS.name()].contains(&table)
}

#[cfg(test)]
impl DocStore {
    /// Test builds only: lose doc `id`'s own row, as damage would, and its path entry too with
    /// `path`.
    pub(crate) fn lose_doc_for_tests(&self, id: DocId, path: bool) {
        let w = self.begin_write(WriteAs::Kit).unwrap();
        assert!(w.open_table(DOCS).unwrap().remove(id).unwrap().is_some());
        if path {
            w.open_table(PATHS).unwrap().retain(|_, v| v != id).unwrap();
        }
        w.commit().unwrap();
    }
}

/// Test builds only.
#[cfg(test)]
pub(crate) mod hooks {
    use std::cell::Cell;

    /// The error of a removal a row stopped.
    pub(crate) const STOPPED: &str = "test: a removal stopped";

    thread_local! {
        /// Stop this thread's next removal before its commit.
        pub(crate) static STOP: Cell<bool> = const { Cell::new(false) };
    }
}
