//! Deleting docs: every kit row of a doc (or of every doc in a space) in **one** transaction.
//!
//! Erased per doc: its `paths` entry and every table in [`super::DOC_TABLES`]: `docs`,
//! `snapshots`, `updates`, `clients`, `client_kinds`, `versions`, `approvals`, `sync` (the
//! disk replica), `doc_keys` (its hash key), the history tables (`changes`, `reverts`, `revert_index`,
//! `revert_carry`, `revert_stats`, `authored`, `change_clocks`, `provenance`) and the
//! tier-0 tables (`blob_versions`, `blob_sync`, `blob_approvals`), `doc_blob_refs` and
//! `live_carriers`. A blob doc's versions each held a reference on their blob in `blobs`, a doc
//! holds one on each blob its values name and one on its carrier: those references are
//! released (the blob's grace starts then), so
//! [`crate::blob::BlobStore::gc`] removes a blob nothing else references once the grace runs
//! out.
//!
//! The store's native bit (`meta`) is cleared in the same transaction when the doc held the
//! store's last engine store (`features.rs`).
//!
//! Left alone: `meta` (doc ids are never reused; the native bit aside), the host's table
//! (`host`, opaque to the kit: erasing a deleted doc's or space's rows there is the host's
//! job), and a space's blob key (`blob_spaces`; [`crate::blob::BlobStore::purge_space_key`]
//! destroys it and every blob of the space at once).
//!
//! A new per-doc table goes in [`super::DOC_TABLES`] (v0.9.7: one list for the delete, the
//! rewrite and `tables_holding`). `tables_holding` (tests only) panics on a table in the
//! file that is in neither that list nor [`super::SHARED_TABLES`], so a forgotten one fails
//! the delete tests, and a rewrite refuses it.

use redb::{ReadableTable, WriteTransaction};

use super::WriteAs;
use super::{blob, dec_meta, DocId, DocKey, DocStore, Erase, StoreError, DOCS, DOC_TABLES, PATHS};

/// Erase every kit row of doc `id` in `w`; returns its key. `at`: the key it was found by, its key
/// where its own row doesn't decode (a delete needs nothing else of it).
pub(super) fn delete_in(
    w: &WriteTransaction,
    live: &super::annot::LiveThreads,
    id: DocId,
    at: Option<&DocKey>,
    now: u64,
) -> Result<DocKey, StoreError> {
    super::history::versions_written(id, false);
    let key = {
        let docs = w.open_table(DOCS)?;
        let m = docs.get(id)?.ok_or(StoreError::NoDoc(id))?;
        match (dec_meta(m.value()), at) {
            (Ok(meta), _) => {
                // another engine's doc may hold rows this build doesn't know: refuse, nothing
                // erased
                DocStore::check_owned(&meta)?;
                meta.key
            }
            (Err(_), Some(at)) if !crate::beta_plant::planted("damaged-doc-undeletable") => {
                at.clone()
            }
            (Err(e), _) => return Err(e),
        }
    };
    {
        let mut paths = w.open_table(PATHS)?;
        let k = key.index();
        if paths.get(k.as_str())?.map(|v| v.value()) == Some(id) {
            paths.remove(k.as_str())?;
        }
    }
    erase_rows(w, live, id, Some(&key.space), now)?;
    Ok(key)
}

/// Erase every kit row under `id` in `w` but its `paths` entry: what a doc's delete erases, and
/// what the removal of an id no doc has does (`ownerless.rs`, which has no `space` to give). Its
/// blob references are released at `now`.
pub(super) fn erase_rows(
    w: &WriteTransaction,
    live: &super::annot::LiveThreads,
    id: DocId,
    space: Option<&str>,
    now: u64,
) -> Result<(), StoreError> {
    // its seq floor and lost versions (grouped commits): `meta` rows, not a per-doc table
    super::seq_floor::erase_in(w, id)?;
    super::lives::erase_in(w, id)?;
    // what is kept of it if it was set aside: `meta` rows too (`aside.rs`)
    super::aside::erase_in(w, id)?;
    super::history::forget_prov_lost_in(w, id)?;
    // the count of its threads that count, kept in memory (`annot.rs`): given back with the doc
    live.forget(id);
    for (t, how) in DOC_TABLES {
        // the plant: the doc's engine records stay
        #[cfg(feature = "native")]
        if t.name() == "native_records"
            && super::native::planted(super::native::NativePlant::DeleteKeepsRecords)
        {
            continue;
        }
        // the plant: one table's rows stay
        if t.name() == "annot_log" && crate::beta_plant::planted("erase-skips-a-table") {
            continue;
        }
        if *how == Erase::Range {
            t.erase(w, id)?;
        }
    }
    // the tier-0 tables, doc_blob_refs and live_carriers: their blob references are released
    // first
    blob::delete_rows(w, id, space, now)?;
    // the store's last engine store gone: the native bit goes in the same transaction
    super::features::clear_native_if_none(w)?;
    // a pending engine switch's rows went with the doc: its table with its last row
    super::engine_switch::drop_table_if_empty(w)
}

impl DocStore {
    /// Delete doc `id`: every kit table's rows for it, in one durable transaction (all or
    /// nothing). A blob doc's references on its blobs are released at `now_ms` (host
    /// clock), so blob GC removes the ones nothing else references after its grace. The
    /// host's table and the space's blob key are left alone (module docs). Returns the
    /// doc's key; [`StoreError::NoDoc`] when there is no such doc.
    ///
    /// The store doesn't know about loaded sessions: a host deletes through
    /// [`crate::session::SessionManager::delete_doc`], which closes them first.
    pub fn delete_doc(&self, id: DocId, now_ms: u64) -> Result<DocKey, StoreError> {
        self.delete_doc_at(id, None, now_ms)
    }

    /// [`Self::delete_doc`] for a doc found at key `at`: one whose own row doesn't decode goes too.
    pub(crate) fn delete_doc_at(
        &self,
        id: DocId,
        at: Option<&DocKey>,
        now_ms: u64,
    ) -> Result<DocKey, StoreError> {
        // a barrier (grouped commits, `group.rs`)
        let w = self.begin_barrier("delete", WriteAs::Kit)?;
        let key = delete_in(&w, &self.threads_live, id, at, now_ms)?;
        #[cfg(feature = "native")]
        self.end_native_stage(id, super::native_stage::StageEnd::Deleted);
        w.commit()?;
        Ok(key)
    }

    /// [`StoreError::ForeignEngine`] if a doc in `space` was written by another engine
    /// ([`DocStore::check_owned`]): what [`DocStore::delete_space`] would refuse, checked
    /// first and read-only, so a caller can refuse before closing anything (v0.10.1).
    pub(crate) fn check_space_owned(&self, space: &str) -> Result<(), StoreError> {
        let r = self.begin_read()?;
        let prefix = format!("{space}\u{0}");
        let paths = r.open_table(PATHS)?;
        let docs = r.open_table(DOCS)?;
        for kv in paths.range(prefix.as_str()..)? {
            let (k, v) = kv?;
            if !k.value().starts_with(&prefix) {
                break;
            }
            // (one whose own row doesn't decode is nobody's to say: it goes with its space)
            if let Some(Ok(meta)) = docs.get(v.value())?.map(|m| dec_meta(m.value())) {
                if meta.key.space == space {
                    DocStore::check_owned(&meta)?;
                }
            }
        }
        Ok(())
    }

    /// Delete every doc in `space`, as [`DocStore::delete_doc`] does, in **one** durable
    /// transaction. Returns their keys (empty when the space has none).
    pub fn delete_space(&self, space: &str, now_ms: u64) -> Result<Vec<DocKey>, StoreError> {
        Ok(self
            .delete_space_ids(space, now_ms)?
            .into_iter()
            .map(|(_, k)| k)
            .collect())
    }

    /// [`DocStore::delete_space`], with each deleted doc's id beside its key (for the blob
    /// store, which removes their segment folders once this commits).
    pub(crate) fn delete_space_ids(
        &self,
        space: &str,
        now_ms: u64,
    ) -> Result<Vec<(DocId, DocKey)>, StoreError> {
        // a barrier (grouped commits, `group.rs`)
        let w = self.begin_barrier("delete", WriteAs::Kit)?;
        let ids: Vec<(DocId, DocKey)> = {
            let prefix = format!("{space}\u{0}");
            let paths = w.open_table(PATHS)?;
            let docs = w.open_table(DOCS)?;
            let mut ids = Vec::new();
            for kv in paths.range(prefix.as_str()..)? {
                let (k, v) = kv?;
                if !k.value().starts_with(&prefix) {
                    break;
                }
                let id = v.value();
                // the index joins space and path with NUL: check the doc's own key, or, where its
                // row doesn't decode, that the rest holds no other NUL
                let path = &k.value()[prefix.len()..];
                let here = match docs.get(id)?.map(|m| dec_meta(m.value())) {
                    Some(Ok(meta)) => meta.key.space == space,
                    Some(Err(e)) if crate::beta_plant::planted("damaged-doc-undeletable") => {
                        return Err(e);
                    }
                    Some(Err(_)) => !path.contains('\u{0}'),
                    None => false,
                };
                if here {
                    let (space, path) = (space.to_owned(), path.to_owned());
                    ids.push((id, DocKey { space, path }));
                }
            }
            ids
        };
        let mut keys = Vec::with_capacity(ids.len());
        for (id, at) in ids {
            let key = delete_in(&w, &self.threads_live, id, Some(&at), now_ms)?;
            keys.push((id, key));
            #[cfg(feature = "native")]
            self.end_native_stage(id, super::native_stage::StageEnd::Deleted);
        }
        w.commit()?;
        Ok(keys)
    }

    /// Every table holding a row of doc `id` (tests only: after a delete it must be empty).
    /// Enumerates the store's **actual** tables and panics on one in neither
    /// [`super::DOC_TABLES`] nor [`super::SHARED_TABLES`], so a per-doc table added later
    /// without being listed (and so erased by `delete_doc`) fails the tests. Blob
    /// references (`blobs`, per space) are checked by the caller.
    #[cfg(test)]
    pub(crate) fn tables_holding(&self, id: DocId) -> Result<Vec<&'static str>, StoreError> {
        use redb::{MultimapTableHandle, TableHandle};

        let r = self.begin_read()?;
        let multimap: Vec<String> = r
            .list_multimap_tables()?
            .map(|t| t.name().to_owned())
            .collect();
        assert!(
            multimap.is_empty(),
            "multimap tables {multimap:?}: classify them in tables_holding and erase them in delete_doc"
        );
        let names: Vec<String> = r.list_tables()?.map(|t| t.name().to_owned()).collect();
        let mut out = Vec::new();
        for name in names {
            let (n, held): (&'static str, bool) = if name == "paths" {
                let mut found = false;
                for kv in r.open_table(PATHS)?.iter()? {
                    found |= kv?.1.value() == id;
                }
                ("paths", found)
            } else if name == "meta" {
                // the rows kept of a doc set aside (`aside.rs`): the one doc's rows there
                ("meta", super::aside::held(&r.open_table(super::META)?, id)?)
            } else if super::SHARED_TABLES.contains(&name.as_str()) {
                continue; // not per doc
            } else if let Some((t, _)) = DOC_TABLES.iter().find(|(t, _)| t.name() == name) {
                (t.name(), t.holds(&r, id)?)
            } else {
                panic!(
                    "table {name:?} is not classified: list it in store::DOC_TABLES (erased by \
                     DocStore::delete_doc) or store::SHARED_TABLES"
                )
            };
            if held {
                out.push(n);
            }
        }
        out.sort_unstable();
        Ok(out)
    }
}
