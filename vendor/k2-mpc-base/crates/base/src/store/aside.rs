//! Docs set aside: one that refuses with damage leaves its key with everything it has, so its file
//! opens as a fresh doc, and stays in the store under a key of the kit's own
//! (`docs/SESSIONS.md`, "Setting a damaged document aside").
//!
//! Only its entry in `paths` has to move: the doc's own row may be what is damaged, and is
//! rewritten only where it decodes. What is known of it ([`Row`]) stands beside it in **one `meta`
//! row**, `aside/{doc:020}/{its row, in hex}` = [`KEY_LAYOUT`]: the values of `meta` are numbers,
//! so the row is in the key. No new table and no format bump, as for the connection marks
//! (`lives.rs`): a kit before this one copies `meta` whole in a rewrite (so its purges and its
//! erasure go on), never reads these keys (each of its walks of `meta` stays inside a prefix of its
//! own: `seq_floor/`, `blob_floor/`, `seq_lost/`, `blob_lost/`, `life/`), and its doc delete leaves
//! them; every open here erases the keys of a doc that isn't there any more ([`sweep_in`]).

use redb::{ReadableTable, TableDefinition, WriteTransaction};

use super::by_path::{Scope, ASIDE};
use super::enc::{R, W};
use super::WriteAs;
use super::{
    blob, dec_approval, dec_entry_full, dec_meta, dec_snapshot_ref, enc_meta, history, structured,
    DocId, DocKey, DocStore, StoreError, APPROVALS, DOCS, META, PATHS, SNAPSHOTS, UPDATES,
};

/// The prefix of every key of a doc set aside in `meta`.
const PREFIX: &str = "aside/";
/// Right after every key of [`PREFIX`].
const END: &str = "aside0";
/// The value of each key: the layout of the key, `aside/{doc:020}/{hex of the Row}`. A key with
/// another value says nothing this kit can read of its doc.
const KEY_LAYOUT: u64 = 1;

/// The name of the table the kit's main line wrote these rows to before any release had them
/// (doc → [`Row`]). No kit keeps it: an open moves its rows into `meta` and drops it
/// ([`sweep_in`]), so no rewrite here ever meets it as a newer kit's table. (Named through a
/// constant, so it is no table the store defines: `rewrite.rs`'s list of them.)
const OLD_TABLE_NAME: &str = "set_aside";
const OLD_TABLE: TableDefinition<u64, &[u8]> = TableDefinition::new(OLD_TABLE_NAME);

/// The changes a doc set aside held that its file never got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum UnsavedChanges {
    /// What says so can't be read, or the doc never had a file. Never "none".
    NotKnown,
    /// This many (versions, for an any-file doc), the first at `since_ms` where its time can be
    /// read. 0: the file had everything.
    Known { count: u64, since_ms: Option<u64> },
}

/// What a doc that was set aside still had for its file, beyond what the file holds.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Unwritten {
    /// A live doc's file as it would have been written, whole.
    File(Vec<u8>),
    /// An any-file doc's version with the content: its current one.
    Version(super::VersionId),
}

/// Never prints content.
impl std::fmt::Debug for Unwritten {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::File(b) => write!(f, "File(<{} bytes>)", b.len()),
            Self::Version(v) => write!(f, "Version({v})"),
        }
    }
}

/// A doc set aside: what [`crate::session::SessionManager::set_aside`] gives, and
/// [`crate::session::SessionManager::docs_aside`] lists.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SetAside {
    /// Its key now: reads of its versions and [`crate::session::SessionManager::delete_doc`] take
    /// it, nothing opens it.
    pub aside: DocKey,
    /// Its key before; `None` when this record of it doesn't decode either.
    pub was: Option<DocKey>,
    pub at_ms: u64,
    /// What was damaged, as its refusal said (`sync state`, `snapshot`); for the log, not for a
    /// person.
    pub what: String,
    /// The changes its file never got.
    pub unsaved: UnsavedChanges,
    /// In the call's answer alone: a doc that was open, whose last words didn't reach the file.
    /// Show them, or save them beside the file: nobody loses a typed word over this call.
    pub unwritten: Option<Unwritten>,
}

/// What the store keeps of a doc set aside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Row {
    pub was: DocKey,
    pub at_ms: u64,
    pub what: String,
    pub unsaved: UnsavedChanges,
}

fn enc_row(r: &Row) -> Vec<u8> {
    let mut w = W::default();
    w.u8(1)
        .str(&r.was.space)
        .str(&r.was.path)
        .u64(r.at_ms)
        .str(&r.what);
    match r.unsaved {
        UnsavedChanges::NotKnown => w.u8(0),
        UnsavedChanges::Known {
            count,
            since_ms: None,
        } => w.u8(1).u64(count),
        UnsavedChanges::Known {
            count,
            since_ms: Some(at),
        } => w.u8(2).u64(count).u64(at),
    };
    w.0
}

fn dec_row(b: &[u8]) -> Result<Row, StoreError> {
    let mut r = R::new(b, "set aside");
    if r.u8()? != 1 {
        return Err(StoreError::Corrupt("set aside version"));
    }
    let (was, at_ms, what) = (
        DocKey {
            space: r.str()?,
            path: r.str()?,
        },
        r.u64()?,
        r.str()?,
    );
    let unsaved = match r.u8()? {
        0 => UnsavedChanges::NotKnown,
        n @ (1 | 2) => UnsavedChanges::Known {
            count: r.u64()?,
            since_ms: if n == 2 { Some(r.u64()?) } else { None },
        },
        _ => return Err(StoreError::Corrupt("set aside changes")),
    };
    r.end()?;
    Ok(Row {
        was,
        at_ms,
        what,
        unsaved,
    })
}

/// Whether `key` is one of a doc set aside: nothing opens it, and no host's doc may have it.
pub(crate) fn is_aside(key: &DocKey) -> bool {
    key.path.starts_with(ASIDE)
}

/// The start of every key of doc `id`.
fn doc_prefix(id: DocId) -> String {
    format!("{PREFIX}{id:020}/")
}

/// Doc `id`'s key, for the encoded row `row`.
fn key_of(id: DocId, row: &[u8]) -> String {
    format!("{}{}", doc_prefix(id), crate::hash::hex(row))
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

/// A key's doc, and its row where it reads; `None` for a key this kit can't read (a later kit's,
/// or damage), which is left alone.
fn parse(key: &str, layout: u64) -> Option<(DocId, Option<Row>)> {
    let (id, row) = key.strip_prefix(PREFIX)?.split_once('/')?;
    if id.len() != 20 || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let row = match layout {
        KEY_LAYOUT => unhex(row).and_then(|b| dec_row(&b).ok()),
        _ => None,
    };
    Some((id.parse().ok()?, row))
}

/// One key of a doc set aside: the doc, the key, and its row where it reads.
type Keyed = (DocId, String, Option<Row>);

/// Every key of a doc set aside in `meta`, by doc (their keys are zero-padded).
fn rows_in(meta: &impl ReadableTable<&'static str, u64>) -> Result<Vec<Keyed>, StoreError> {
    let mut out = Vec::new();
    for kv in meta.range(PREFIX..END)? {
        let (k, v) = kv?;
        if let Some((id, row)) = parse(k.value(), v.value()) {
            out.push((id, k.value().to_owned(), row));
        }
    }
    Ok(out)
}

/// Doc `id`'s row, `row` encoded, in `w`: its one key.
fn put_in(w: &WriteTransaction, id: DocId, row: &[u8]) -> Result<(), StoreError> {
    erase_in(w, id)?;
    w.open_table(META)?
        .insert(key_of(id, row).as_str(), KEY_LAYOUT)?;
    Ok(())
}

/// Doc `id`'s keys erased in `w` (its delete). How many there were.
pub(super) fn erase_in(w: &WriteTransaction, id: DocId) -> Result<u64, StoreError> {
    let p = doc_prefix(id);
    let mut meta = w.open_table(META)?;
    let keys: Vec<String> = meta
        .range(p.as_str()..format!("{p}~").as_str())?
        .map(|kv| kv.map(|(k, _)| k.value().to_owned()))
        .collect::<Result<_, _>>()?;
    for k in &keys {
        meta.remove(k.as_str())?;
    }
    Ok(keys.len() as u64)
}

/// Whether doc `id` has a key in `meta` (tests: after its delete it has none).
#[cfg(test)]
pub(super) fn held(
    meta: &impl ReadableTable<&'static str, u64>,
    id: DocId,
) -> Result<bool, StoreError> {
    let p = doc_prefix(id);
    Ok(meta
        .range(p.as_str()..format!("{p}~").as_str())?
        .next()
        .is_some())
}

/// What every open does here, in its transaction: the rows of the table the main line kept them in
/// before ([`OLD_TABLE_NAME`]) move into `meta`, as they are, and the table goes; then the keys of
/// a doc that isn't there any more are erased (an older kit's delete leaves them; doc ids are never
/// given out again). A key this kit can't read is left alone. How many keys were erased.
pub(super) fn sweep_in(w: &WriteTransaction) -> Result<u64, StoreError> {
    if history::has_table(w, OLD_TABLE_NAME)? {
        let old = {
            let t = w.open_table(OLD_TABLE)?;
            let rows = t
                .iter()?
                .map(|kv| kv.map(|(id, row)| (id.value(), row.value().to_vec())));
            rows.collect::<Result<Vec<_>, _>>()?
        };
        // (one that doesn't read stays one: the list then finds its doc by its key)
        for (id, row) in old {
            put_in(w, id, &row)?;
        }
        w.delete_table(OLD_TABLE)?;
    }
    let all = rows_in(&w.open_table(META)?)?;
    let mut gone = Vec::new();
    {
        let docs = w.open_table(DOCS)?;
        for (id, _, _) in all {
            if docs.get(id)?.is_none() && gone.last() != Some(&id) {
                gone.push(id);
            }
        }
    }
    let mut n = 0;
    for id in gone {
        n += erase_in(w, id)?;
    }
    Ok(n)
}

impl DocStore {
    /// Move doc `id`, at `row.was`, aside, in one transaction that waits for the disk. Its new key.
    pub(crate) fn move_aside(&self, id: DocId, row: Row) -> Result<SetAside, StoreError> {
        let w = self.begin_barrier("set-aside", WriteAs::Kit)?;
        let out = Self::move_aside_in(&w, id, row)?;
        w.commit()?;
        Ok(out)
    }

    /// [`Self::move_aside`], in `w`.
    pub(super) fn move_aside_in(
        w: &redb::WriteTransaction,
        id: DocId,
        row: Row,
    ) -> Result<SetAside, StoreError> {
        let aside = DocKey {
            space: row.was.space.clone(),
            path: format!("{ASIDE}{id:020}"),
        };
        {
            let mut paths = w.open_table(PATHS)?;
            if paths.get(row.was.index().as_str())?.map(|v| v.value()) != Some(id) {
                return Err(StoreError::NoDoc(id));
            }
            paths.remove(row.was.index().as_str())?;
            paths.insert(aside.index().as_str(), id)?;
            let mut docs = w.open_table(DOCS)?;
            let meta = docs.get(id)?.map(|m| dec_meta(m.value()));
            if let Some(Ok(mut meta)) = meta {
                meta.key = aside.clone();
                docs.insert(id, enc_meta(&meta).as_slice())?;
            }
        }
        put_in(w, id, &enc_row(&row))?;
        Ok(SetAside {
            aside,
            was: Some(row.was),
            at_ms: row.at_ms,
            what: row.what,
            unsaved: row.unsaved,
            unwritten: None,
        })
    }

    /// Every doc set aside, oldest id first, found by its key (its record may be damaged too).
    pub(crate) fn docs_aside(&self) -> Result<Vec<SetAside>, StoreError> {
        let r = self.begin_read()?;
        let all = rows_in(&r.open_table(META)?)?;
        // one doc has one key; were there more (damage), the one that reads speaks for it
        let mut docs: Vec<(DocId, Option<Row>)> = Vec::new();
        for (id, _, row) in all {
            match docs.last_mut() {
                Some((last, have)) if *last == id => {
                    if have.is_none() {
                        *have = row;
                    }
                }
                _ => docs.push((id, row)),
            }
        }
        let paths = r.open_table(PATHS)?;
        let mut out = Vec::new();
        for (id, row) in docs {
            let own = format!("{ASIDE}{id:020}");
            let space = match &row {
                Some(row) => Some(row.was.space.clone()),
                None => space_of(&paths, id, &own)?,
            };
            let Some(aside) = space.map(|space| DocKey { space, path: own }) else {
                continue;
            };
            // one that isn't there says nothing of a doc at its own key
            if paths.get(aside.index().as_str())?.map(|v| v.value()) != Some(id) {
                continue;
            }
            let (was, at_ms, what, unsaved) = match row {
                Some(r) => (Some(r.was), r.at_ms, r.what, r.unsaved),
                None => (None, 0, String::new(), UnsavedChanges::NotKnown),
            };
            out.push(SetAside {
                aside,
                was,
                at_ms,
                what,
                unsaved,
                unwritten: None,
            });
        }
        Ok(out)
    }

    /// The any-file versions of doc `id`, oldest first; one whose row doesn't decode says so.
    pub(crate) fn aside_blob_versions(
        &self,
        id: DocId,
    ) -> Result<Vec<crate::session::AsideVersion>, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(blob::BLOB_VERSIONS)?;
        let mut out = Vec::new();
        for kv in t.range((id, 0)..=(id, u64::MAX))? {
            let (k, v) = kv?;
            let v = blob::dec_version(v.value()).ok().filter(|v| !v.redacted);
            out.push(crate::session::AsideVersion {
                id: k.value().1,
                at_ms: v.as_ref().map_or(0, |v| v.at_ms),
                unreadable: v.is_none(),
                authors: v.iter().map(|v| v.author.clone()).collect(),
                name: v.and_then(|v| v.name),
                any_file: true,
            });
        }
        Ok(out)
    }

    /// How many docs set aside were at `key`: older copies of the same file's history, which a
    /// purge of the doc there now doesn't reach.
    pub(crate) fn aside_from(&self, key: &DocKey) -> Result<u64, StoreError> {
        let all = self.docs_aside()?;
        Ok(all
            .iter()
            // (one that doesn't say may be)
            .filter(|a| {
                a.was
                    .as_ref()
                    .map_or(a.aside.space == key.space, |w| w == key)
            })
            .count() as u64)
    }

    /// Doc at `old` is renamed `new` in `w`: the copies of its file set aside go by the new name
    /// too, or nothing would connect them with it.
    pub(super) fn follow_rename_in(
        w: &redb::WriteTransaction,
        old: &DocKey,
        new: &DocKey,
    ) -> Result<(), StoreError> {
        // (a copy stays in its own space: a rename is one within it)
        if old.space != new.space {
            return Ok(());
        }
        Self::follow_move_in(w, &old.space, (&old.path, &new.path), Scope::One)
    }

    /// [`Self::follow_rename_in`] for a move of `from` to `to` in `space`, by `scope`.
    pub(super) fn follow_move_in(
        w: &redb::WriteTransaction,
        space: &str,
        (from, to): (&str, &str),
        scope: Scope,
    ) -> Result<(), StoreError> {
        // the plant: they keep the old name
        if crate::beta_plant::planted("aside-copies-keep-the-old-name") {
            return Ok(());
        }
        let mut moved = Vec::new();
        let all = rows_in(&w.open_table(META)?)?;
        for (id, k, row) in all {
            let Some(mut row) = row else {
                continue;
            };
            let rest = row.was.path.strip_prefix(from);
            let rest =
                rest.filter(|r| r.is_empty() || (scope == Scope::Under && r.starts_with('/')));
            if let (Some(rest), true) = (rest, row.was.space == space) {
                row.was.path = format!("{to}{rest}");
                moved.push((id, k, enc_row(&row)));
            }
        }
        let mut meta = w.open_table(META)?;
        for (id, old, row) in moved {
            meta.remove(old.as_str())?;
            meta.insert(key_of(id, &row).as_str(), KEY_LAYOUT)?;
        }
        Ok(())
    }

    /// Delete every copy of the file at `key` that was set aside, in one transaction that waits for
    /// the disk: all or none. What went.
    pub(crate) fn delete_aside_of(
        &self,
        key: &DocKey,
        now_ms: u64,
    ) -> Result<Vec<(DocId, SetAside)>, StoreError> {
        let mut copies = Vec::new();
        for a in self.docs_aside()? {
            if a.was.as_ref() == Some(key) {
                if let Some(id) = self.find(&a.aside)? {
                    copies.push((id, a));
                }
            }
        }
        if copies.is_empty() {
            return Ok(copies);
        }
        let w = self.begin_barrier("delete", WriteAs::Kit)?;
        for (id, a) in &copies {
            super::delete::delete_in(&w, &self.threads_live, *id, Some(&a.aside), now_ms)?;
        }
        w.commit()?;
        Ok(copies)
    }

    /// What doc `id` holds that its file never got, as far as its rows say.
    pub(crate) fn unsaved_changes(&self, id: DocId) -> UnsavedChanges {
        let read = || -> Result<Option<UnsavedChanges>, StoreError> {
            let r = self.begin_read()?;
            if let Some(s) = self.blob_sync_states(id)?.0 {
                // an any-file doc: the versions after the one the file holds
                let (mut count, mut since_ms) = (0, None);
                let t = r.open_table(blob::BLOB_VERSIONS)?;
                for kv in t.range((id, 0)..=(id, u64::MAX))?.rev() {
                    let v = blob::dec_version(kv?.1.value())?;
                    if v.blob == s.blob {
                        return Ok(Some(UnsavedChanges::Known { count, since_ms }));
                    }
                    (count, since_ms) = (count + 1, Some(v.at_ms));
                }
                return Ok(None);
            }
            let Some(s) = self.sync_states(id)?.0 else {
                return Ok(None);
            };
            let (mut count, mut since_ms) = (0, None);
            let t = r.open_table(history::CHANGES)?;
            for kv in t.range((id, s.seq + 1)..=(id, u64::MAX))? {
                let (k, v) = kv?;
                if count == 0 {
                    let c = history::dec_change(k.value().1, v.value(), false);
                    since_ms = c.ok().map(|c| c.0.at_ms);
                }
                count += 1;
            }
            Ok(Some(UnsavedChanges::Known { count, since_ms }))
        };
        read().ok().flatten().unwrap_or(UnsavedChanges::NotKnown)
    }

    /// The first row of doc `id` that is damage nothing can mend, in the tables a call may refuse
    /// over: what tells a doc that opens and then refuses from a healthy one. `None` for what is
    /// made again or passed over (the revert records' counts, provenance), and for one saved
    /// version, which is refused alone.
    pub(crate) fn damaged_row(&self, id: DocId) -> Result<Option<String>, StoreError> {
        let r = self.begin_read()?;
        macro_rules! check {
            ($table:expr, $range:expr, $dec:expr) => {
                match r.open_table($table) {
                    Ok(t) => {
                        for kv in t.range($range)? {
                            if !$dec(kv?.1.value()) {
                                return Ok(Some(redb::TableHandle::name(&$table).to_owned()));
                            }
                        }
                    }
                    Err(redb::TableError::TableDoesNotExist(_)) => {}
                    Err(e) => return Err(e.into()),
                }
            };
        }
        let all = || (id, 0)..=(id, u64::MAX);
        check!(DOCS, id..=id, |b| dec_meta(b).is_ok());
        check!(SNAPSHOTS, id..=id, |b| dec_snapshot_ref(b).is_ok());
        check!(UPDATES, all(), |b| dec_entry_full(b).is_ok());
        check!(APPROVALS, all(), |b| dec_approval(b).is_ok());
        check!(history::CHANGES, all(), |b| history::dec_change(
            1, b, false
        )
        .is_ok());
        check!(history::REVERTS, all(), |b| history::dec_record(b).is_ok());
        check!(history::REVERT_CARRY, all(), |b| history::dec_carry(b)
            .is_ok());
        check!(history::AUTHORED, all(), |b| history::dec_authored(b)
            .is_ok());
        check!(
            structured::ELEM_WRITES,
            (id, "", "", 0)..(id + 1, "", "", 0),
            |b| structured::dec_elem_write(b).is_ok()
        );
        check!(blob::BLOB_VERSIONS, all(), |b| blob::dec_version(b).is_ok());
        check!(blob::BLOB_APPROVALS, all(), |b| dec_approval(b).is_ok());
        if self.sync_states(id).is_err() || self.blob_sync_states(id).is_err() {
            return Ok(Some("sync".to_owned()));
        }
        Ok(None)
    }
}

/// The space the doc `id`, set aside at path `own`, is in.
fn space_of(
    paths: &impl ReadableTable<&'static str, u64>,
    id: DocId,
    own: &str,
) -> Result<Option<String>, StoreError> {
    for kv in paths.iter()? {
        let (k, v) = kv?;
        if v.value() != id {
            continue;
        }
        let space = k.value().strip_suffix(own);
        if let Some(space) = space.and_then(|s| s.strip_suffix('\u{0}')) {
            return Ok(Some(space.to_owned()));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_round_trips_and_damage_is_told() {
        for unsaved in [
            UnsavedChanges::NotKnown,
            UnsavedChanges::Known {
                count: 0,
                since_ms: None,
            },
            UnsavedChanges::Known {
                count: 7,
                since_ms: Some(9),
            },
        ] {
            let row = Row {
                was: DocKey {
                    space: "ws".into(),
                    path: "a/b.md".into(),
                },
                at_ms: 12,
                what: "sync state".into(),
                unsaved,
            };
            let b = enc_row(&row);
            assert_eq!(dec_row(&b), Ok(row));
            assert!(dec_row(&b[..b.len() - 1]).is_err());
            assert!(dec_row(&[&b[..], &[0]].concat()).is_err());
        }
    }

    use super::super::tests::{key, meta, TmpDir};
    use redb::TableHandle;

    fn row(path: &str) -> Row {
        Row {
            was: key(path),
            at_ms: 12,
            what: "sync state".into(),
            unsaved: UnsavedChanges::Known {
                count: 3,
                since_ms: Some(5),
            },
        }
    }

    /// Every key of a doc set aside, while nobody holds the store.
    fn keys_at(path: &std::path::Path) -> Vec<String> {
        let db = redb::Database::open(path).unwrap();
        let r = db.begin_read().unwrap();
        let all = rows_in(&r.open_table(META).unwrap()).unwrap();
        all.into_iter().map(|(_, k, _)| k).collect()
    }

    /// The tables in the store file, while nobody holds it.
    fn tables_at(path: &std::path::Path) -> Vec<String> {
        let db = redb::Database::open(path).unwrap();
        let r = db.begin_read().unwrap();
        let all = r.list_tables().unwrap().map(|t| t.name().to_owned());
        all.collect()
    }

    /// What is kept of a doc set aside is one `meta` row of it, never a table: it reads whole, goes
    /// through a rewrite as it is, follows the file's rename and leaves with the doc. Its key holds
    /// the old path, so a path of 4 KiB is one too.
    #[test]
    fn a_long_path_set_aside_is_kept_renamed_and_deleted() {
        let t = TmpDir::new("aside-long");
        let long = |name: &str| format!("{}/{name}.md", "d".repeat(4096));
        let store = DocStore::open(t.db()).unwrap();
        let id = store.create(&meta(&long("a"))).unwrap();
        let out = store.move_aside(id, row(&long("a"))).unwrap();
        assert_eq!(
            store.docs_aside().unwrap(),
            std::slice::from_ref(&out),
            "row: it reads whole"
        );
        // its file is a fresh doc now, and the host renames it
        let fresh = store.create(&meta(&long("a"))).unwrap();
        store.rekey(fresh, key(&long("b"))).unwrap();
        let all = store.docs_aside().unwrap();
        assert_eq!(all.len(), 1, "row: {} entries", all.len());
        assert_eq!(all[0].was, Some(key(&long("b"))), "row: the new name");
        assert_eq!(all[0].aside, out.aside, "row: its own key stays");
        assert_eq!(store.aside_from(&key(&long("b"))).unwrap(), 1, "row");
        store.rewrite_file().unwrap();
        assert_eq!(store.docs_aside().unwrap(), all, "row: a rewrite keeps it");
        drop(store);
        let keys = keys_at(&t.db());
        assert_eq!(keys.len(), 1, "row: one key");
        assert!(keys[0].len() > 2 * 4096, "control: the path is in it");
        assert!(
            !tables_at(&t.db()).contains(&OLD_TABLE_NAME.to_owned()),
            "row: no table of its own"
        );
        let store = DocStore::open(t.db()).unwrap();
        assert_eq!(store.docs_aside().unwrap(), all, "row: after an open");
        store.delete_doc(id, 99).unwrap();
        assert_eq!(store.docs_aside().unwrap(), [], "row: gone");
        let left = store.tables_holding(id).unwrap();
        assert!(left.is_empty(), "row: nothing of it is left: {left:?}");
        drop(store);
        assert_eq!(keys_at(&t.db()), Vec::<String>::new(), "row: no key");
    }

    /// The main line kept these rows in a table of their own before any release had them: an open
    /// moves them into `meta`, as they were, and drops the table, so a rewrite never meets it. Then
    /// the keys of a doc an older kit deleted (it leaves them) are erased; a key this kit can't read
    /// stays.
    #[test]
    fn an_open_moves_the_old_table_and_erases_what_a_delete_left() {
        let t = TmpDir::new("aside-old");
        let store = DocStore::open(t.db()).unwrap();
        let ids: Vec<DocId> = ["kept.md", "gone.md", "swept.md", "unread.md"]
            .iter()
            .map(|p| {
                let id = store.create(&meta(p)).unwrap();
                store.move_aside(id, row(p)).unwrap();
                id
            })
            .collect();
        let (kept, gone, swept, unread) = (ids[0], ids[1], ids[2], ids[3]);
        let before = store.docs_aside().unwrap();
        assert_eq!(before.len(), 4, "control");
        drop(store);
        // as the main line wrote them: the table, no key; `unread`'s row damaged. And `gone` and
        // `swept` deleted by a kit that leaves these rows: its `docs` row and its `paths` entry
        let later = "aside/a later kit's";
        {
            let db = redb::Database::open(t.db()).unwrap();
            let w = db.begin_write().unwrap();
            let all = rows_in(&w.open_table(META).unwrap()).unwrap();
            {
                let mut old = w.open_table(OLD_TABLE).unwrap();
                for (id, _, row) in &all {
                    let mut b = enc_row(row.as_ref().unwrap());
                    if *id == unread {
                        b.push(7);
                    }
                    old.insert(*id, b.as_slice()).unwrap();
                }
            }
            for (id, _, _) in &all {
                erase_in(&w, *id).unwrap();
            }
            // `swept` deleted after the move: its key, not its row in the table
            put_in(&w, swept, &enc_row(&row("swept.md"))).unwrap();
            w.open_table(OLD_TABLE).unwrap().remove(swept).unwrap();
            for id in [gone, swept] {
                w.open_table(DOCS).unwrap().remove(id).unwrap();
                let mut paths = w.open_table(PATHS).unwrap();
                let at: Vec<String> = paths
                    .iter()
                    .unwrap()
                    .map(|kv| kv.unwrap())
                    .filter(|(_, v)| v.value() == id)
                    .map(|(k, _)| k.value().to_owned())
                    .collect();
                for k in at {
                    paths.remove(k.as_str()).unwrap();
                }
            }
            w.open_table(META).unwrap().insert(later, 1).unwrap();
            w.commit().unwrap();
        }
        assert!(
            tables_at(&t.db()).contains(&OLD_TABLE_NAME.to_owned()),
            "control: the old table"
        );
        assert_eq!(keys_at(&t.db()).len(), 1, "control: `swept`'s key");

        let store = DocStore::open(t.db()).unwrap();
        store
            .check_rewritable()
            .unwrap_or_else(|e| panic!("row: a rewrite isn't refused: {e:?}"));
        let now = store.docs_aside().unwrap();
        let want: Vec<SetAside> = before
            .iter()
            .filter(|a| a.aside.path.ends_with(&format!("{kept:020}")))
            .cloned()
            .collect();
        assert_eq!(now[0], want[0], "row: `kept` reads as it did");
        assert_eq!(now.len(), 2, "row: `kept` and `unread`: {now:?}");
        assert_eq!(
            (
                now[1].was.as_ref(),
                now[1].aside.path.ends_with(&format!("{unread:020}"))
            ),
            (None, true),
            "row: a row that doesn't read is still listed, by its key"
        );
        store.rewrite_file().unwrap();
        drop(store);
        assert!(
            !tables_at(&t.db()).contains(&OLD_TABLE_NAME.to_owned()),
            "row: the table is gone"
        );
        let keys = keys_at(&t.db());
        let of = |id: DocId| {
            keys.iter()
                .filter(|k| k.starts_with(&doc_prefix(id)))
                .count()
        };
        assert_eq!(
            (of(kept), of(gone), of(swept), of(unread)),
            (1, 0, 0, 1),
            "row: the keys of deleted docs are erased: {keys:?}"
        );
        let db = redb::Database::open(t.db()).unwrap();
        let r = db.begin_read().unwrap();
        let v = r
            .open_table(META)
            .unwrap()
            .get(later)
            .unwrap()
            .map(|v| v.value());
        assert_eq!(v, Some(1), "row: a key this kit can't read stays");
    }

    fn n1_dir() -> std::path::PathBuf {
        let dir = std::env::var("K2MB_N1_OUT").expect("K2MB_N1_OUT");
        std::path::PathBuf::from(dir).join("aside")
    }

    /// The keys of `ids` in `dir`, one a line (`tools/n1/n1.sh` node-aside).
    fn n1_ids(dir: &std::path::Path) -> Vec<DocId> {
        let s = std::fs::read_to_string(dir.join("ids")).unwrap();
        s.split_whitespace().map(|n| n.parse().unwrap()).collect()
    }

    /// What this build writes for the previous release (`tools/n1/consumer-aside`): in space `ws`,
    /// `kept.md` and `del.md` set aside and `plain.md`; in `ws2`, `gone.md` set aside and
    /// `other.md`. Their ids in `ids` (kept, del, gone), every key in `keys`.
    #[test]
    #[ignore = "run by tools/n1/n1.sh node-aside"]
    fn n1_aside_producer() {
        let dir = n1_dir();
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = DocStore::open(dir.join("docs.redb")).unwrap();
        let at = |space: &str, path: &str| {
            let mut m = meta(path);
            m.key.space = space.into();
            m
        };
        let mut ids = Vec::new();
        for (space, path) in [("ws", "kept.md"), ("ws", "del.md"), ("ws2", "gone.md")] {
            let m = at(space, path);
            let id = store.create(&m).unwrap();
            let mut r = row(path);
            r.was = m.key;
            store.move_aside(id, r).unwrap();
            ids.push(id);
        }
        store.create(&at("ws", "plain.md")).unwrap();
        store.create(&at("ws2", "other.md")).unwrap();
        assert_eq!(store.docs_aside().unwrap().len(), 3, "control");
        drop(store);
        let keys = keys_at(&dir.join("docs.redb"));
        assert_eq!(keys.len(), 3, "control");
        let ids: Vec<String> = ids.iter().map(|i| i.to_string()).collect();
        std::fs::write(dir.join("ids"), ids.join("\n")).unwrap();
        std::fs::write(dir.join("keys"), keys.join("\n")).unwrap();
        println!(
            "N-1 ASIDE this build wrote 3 docs set aside: ids {}",
            ids.join(" ")
        );
    }

    /// This build again, after the previous release purged, rewrote, deleted `del.md`'s doc set
    /// aside and the space `ws2`: every key is still there before the open, as this build wrote it
    /// (the rewrite copied them, the deletes left them); the open erases the two of the deleted
    /// docs, and `kept.md`'s reads as it did.
    #[test]
    #[ignore = "run by tools/n1/n1.sh node-aside"]
    fn n1_aside_after() {
        let dir = n1_dir();
        let db = dir.join("docs.redb");
        let ids = n1_ids(&dir);
        let (kept, del, gone) = (ids[0], ids[1], ids[2]);
        let wrote = std::fs::read_to_string(dir.join("keys")).unwrap();
        let wrote: Vec<String> = wrote.lines().map(str::to_owned).collect();
        assert_eq!(wrote.len(), 3, "control: the producer's keys");
        assert_eq!(
            keys_at(&db),
            wrote,
            "row: the previous release kept every key as it was"
        );
        {
            let raw = redb::Database::open(&db).unwrap();
            let r = raw.begin_read().unwrap();
            let docs = r.open_table(DOCS).unwrap();
            let there: Vec<bool> = ids
                .iter()
                .map(|i| docs.get(*i).unwrap().is_some())
                .collect();
            assert_eq!(
                there,
                [true, false, false],
                "control: the previous release deleted them"
            );
        }
        let store = DocStore::open(&db).unwrap();
        let all = store.docs_aside().unwrap();
        assert_eq!(all.len(), 1, "row: {all:?}");
        assert_eq!(
            all[0].was,
            Some(DocKey {
                space: "ws".into(),
                path: "kept.md".into()
            }),
            "row"
        );
        for id in [del, gone] {
            let left = store.tables_holding(id).unwrap();
            assert!(left.is_empty(), "row: nothing of {id} is left: {left:?}");
        }
        drop(store);
        let keys = keys_at(&db);
        assert_eq!(
            keys,
            [wrote[0].clone()],
            "row: the open erased the deleted docs' keys"
        );
        assert!(keys[0].starts_with(&doc_prefix(kept)), "row");
        println!("N-1 ASIDE this build: kept 1, erased 2 left by the previous release");
    }
}
