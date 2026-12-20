//! Setting a damaged doc aside (`SessionManager::set_aside`, `set_aside_blob`; `store/aside.rs`):
//! whatever is damaged, its file opens as a fresh doc, everything it had stays in the store and can
//! be read as far as it reads, and deleting it leaves nothing. Nobody loses a word typed in one
//! that was open.
//!
//! Each row runs at writers cap 0 and 1 (the parent module's docs): at 1 the doc set aside is one
//! where everybody shares one writer.
//!
//! Plants (`MPC_BETA_PLANT`), one per run: `healthy-doc-set-aside`, `aside-drops-the-last-words`,
//! `damaged-doc-undeletable`, `barrier-skipped-set-aside`, `aside-copies-keep-the-old-name`.

use super::*;
use crate::store::{SetAside, UnsavedChanges, Unwritten};

/// The doc damaged in a case: its key, its id, and its file.
fn bad(m: &Made, stored: bool) -> (DocKey, DocId, PathBuf) {
    let name = if stored { "bad.idx" } else { "bad.md" };
    let id = if stored { m.stored } else { m.text };
    (key(name), id, m.file(name))
}

impl Opened {
    fn set_aside(&self, stored: bool) -> std::result::Result<SetAside, SessionError> {
        match stored {
            false => self.mgr.set_aside(Arc::new(MD), &key("bad.md")),
            true => self.mgr.set_aside_blob(ix(), &key("bad.idx")),
        }
    }

    /// Each version of the doc set aside that reads, as its file.
    fn aside_files(&self, aside: &DocKey) -> Vec<(u64, Vec<u8>)> {
        let all = self.mgr.aside_versions(aside).unwrap();
        let read = all.iter().filter(|v| !v.unreadable).map(|v| {
            let bytes = match v.any_file {
                false => self.mgr.aside_version(&MD, aside, v.id).unwrap(),
                true => {
                    let mut out = Vec::new();
                    let n = self.mgr.aside_blob_version(aside, v.id, &mut out);
                    assert_eq!(n.unwrap(), out.len() as u64);
                    out
                }
            };
            (v.id, bytes)
        });
        read.collect()
    }

    /// Each version of the doc while it is whole, as its file.
    fn files(&self, stored: bool) -> Vec<(u64, Vec<u8>)> {
        match stored {
            false => {
                let s = self.text(BAD).unwrap();
                let c = s.join(ada(), Stay::Held).unwrap().conn;
                let all = s.versions(c).unwrap();
                let out = all.iter().map(|v| {
                    let text = s.show(c, v.id).unwrap().remove(0).1;
                    (v.id, text.into_bytes())
                });
                out.collect()
            }
            true => {
                let s = self.stored(BAD).unwrap();
                let c = s.join(ada(), Stay::Held).unwrap().conn;
                let id = self.store.find(&key("bad.idx")).unwrap().unwrap();
                let all = self.store.blob_versions(id).unwrap();
                let out = all.iter().map(|(vid, _)| {
                    let mut out = Vec::new();
                    s.file_at_to(c, *vid, &mut out).unwrap();
                    (*vid, out)
                });
                out.collect()
            }
        }
    }
}

/// Every kind of damage that refuses a doc: it is set aside, the file opens as a fresh doc that
/// works and holds what the file held, the list says where it was, when and what it was, the other
/// docs don't notice, what it kept reads byte for byte, and deleting it leaves no row of it.
#[test]
fn a_damaged_doc_leaves_its_file_free_and_keeps_what_it_has() {
    for cap in [0, 1] {
        leaves_its_file_free(cap);
    }
}

/// [`a_damaged_doc_leaves_its_file_free_and_keeps_what_it_has`] at writers cap `cap`.
fn leaves_its_file_free(cap: usize) {
    let m = make(cap);
    // (a row of what the file held only refuses where the file differs: somebody saved it)
    let kinds = [
        ("docs", false, false),
        ("snapshots", false, false),
        ("updates", false, false),
        ("doc_keys", false, false),
        ("sync", false, true),
        ("docs", true, false),
        ("blob_versions", true, false),
        ("blob_sync", true, true),
    ];
    for (table, stored, saved) in kinds {
        for how in [How::Garbage, How::Longer] {
            let row = format!("cap {cap}: {table}, stored {stored}, {how:?}");
            let copy = fresh_copy(&m);
            let (k, id, file) = bad(&m, stored);
            let whole = {
                let o = open(&m, &copy, StoreSettings::DEFAULT).unwrap();
                let all = o.files(stored);
                o.close().unwrap();
                all
            };
            assert!(whole.len() > 2, "control {row}: {}", whole.len());
            assert!(damage(&copy, table, id, how) > 0, "control: {row}");
            if saved {
                let held = std::fs::read_to_string(&file).unwrap();
                let now = match stored {
                    false => format!("{held}saved by somebody\n"),
                    true => held.replace("|wall2|", "|wall3|"),
                };
                std::fs::write(&file, now).unwrap();
            }
            let held = std::fs::read_to_string(&file).unwrap();
            let o = open(&m, &copy, StoreSettings::DEFAULT).unwrap();
            let took = o.change(BAD, stored);
            assert!(
                took.as_ref().is_err_and(|e| e.contains("MPC-E503")),
                "control {row}: it refuses: {took:?}"
            );
            let out = o.set_aside(stored);
            let out = out.unwrap_or_else(|e| panic!("row {row}: it is set aside: {e:?}"));
            assert_eq!(out.was.as_ref(), Some(&k), "row {row}: {out:?}");
            assert!(!out.what.is_empty(), "row {row}: what was damaged: {out:?}");
            if table.ends_with("sync") {
                assert_eq!(
                    out.unsaved,
                    UnsavedChanges::NotKnown,
                    "row {row}: never none"
                );
            }
            let listed = o.mgr.docs_aside().unwrap();
            let without = |a: &SetAside| {
                let mut a = a.clone();
                a.unwritten = None;
                a
            };
            assert_eq!(listed, [without(&out)], "row {row}: the list has it");

            // the file, as it was, is a fresh doc now
            assert_eq!(std::fs::read_to_string(&file).unwrap(), held, "row {row}");
            let took = o.change(BAD, stored);
            assert!(took.is_ok(), "row {row}: a fresh doc works: {took:?}");
            assert!(
                file_wrong(
                    &held,
                    &std::fs::read_to_string(&file).unwrap(),
                    stored,
                    true
                )
                .is_none(),
                "row {row}: from what the file held"
            );
            for (name, other) in [(GOOD, false), (GOOD, true), (BAD, !stored)] {
                let took = o.change(name, other);
                assert!(took.is_ok(), "row {row}: {name}, stored {other}: {took:?}");
            }

            // what it kept
            let kept = o.aside_files(&out.aside);
            for v in &kept {
                assert!(whole.contains(v), "row {row}: version {} as it was", v.0);
            }
            let all = o.mgr.aside_versions(&out.aside).unwrap();
            assert_eq!(all.len(), whole.len(), "row {row}: every one is listed");
            if table != "blob_versions" {
                assert_eq!(kept.len(), whole.len(), "row {row}: and every one reads");
            }

            // and nothing opens it
            let again = match stored {
                false => o
                    .mgr
                    .open(Arc::new(MD), &out.aside, Some(&b"x\n"[..]))
                    .map(drop),
                true => o
                    .mgr
                    .open_blob(ix(), &out.aside, Some(&mut &b"x"[..]))
                    .map(drop),
            };
            assert!(again.is_err(), "row {row}: its key opens nothing");
            assert!(
                o.mgr.rekey(&out.aside, key("back.md")).is_err(),
                "row {row}"
            );
            let under = o.mgr.keys_under("ws", "", None, 99).unwrap().keys;
            assert!(!under.contains(&out.aside), "row {row}: {under:?}");

            // let go, it leaves nothing
            o.mgr.delete_doc(&out.aside).unwrap();
            assert_eq!(
                o.mgr.docs_aside().unwrap(),
                [],
                "row {row}: the list is empty"
            );
            let left = o.store.tables_holding(id).unwrap();
            assert!(left.is_empty(), "row {row}: its rows are gone: {left:?}");
            o.close().unwrap();
            let o = open(&m, &copy, StoreSettings::DEFAULT).unwrap();
            o.change(BAD, stored).unwrap();
            o.close().unwrap();
        }
    }
    let _ = std::fs::remove_dir_all(&m.d);
}

/// A doc that opens and then refuses a call is taken too, though it is open in front of somebody.
/// The word they just typed is in the file; where the file can't take it, in the answer. Their tab
/// is told the session closed.
#[test]
fn nobody_loses_a_word_typed_in_a_doc_set_aside() {
    for cap in [0, 1] {
        no_word_lost(cap);
    }
}

/// [`nobody_loses_a_word_typed_in_a_doc_set_aside`] at writers cap `cap`.
fn no_word_lost(cap: usize) {
    let m = make(cap);
    for gone in [false, true] {
        let copy = fresh_copy(&m);
        assert!(
            damage(&copy, "reverts", m.text, How::Garbage) > 0,
            "control: cap {cap}"
        );
        let o = open(&m, &copy, StoreSettings::DEFAULT).unwrap();
        let s = o.text(BAD).unwrap();
        let c = s.join(ada(), Stay::Held).unwrap().conn;
        let text = s.read(c).unwrap().text_by_root[0].1.clone();
        let change = s.edit(c, at_end(&text, "the last word\n"), None).unwrap();
        let refused = s.revert(c, change.version - 1, false);
        assert!(
            refused
                .as_ref()
                .is_err_and(|e| e.report().id() == "MPC-E503"),
            "control: cap {cap}: it opens, and refuses: {refused:?}"
        );
        let (_, _, file) = bad(&m, false);
        if gone {
            std::fs::remove_file(&file).unwrap();
        }
        let out = o.set_aside(false).unwrap();
        let want = format!("{text}the last word\n");
        match gone {
            false => {
                assert_eq!(
                    std::fs::read_to_string(&file).unwrap(),
                    want,
                    "row: cap {cap}: the word is in the file"
                );
                let none = UnsavedChanges::Known {
                    count: 0,
                    since_ms: None,
                };
                assert_eq!(
                    (out.unwritten, out.unsaved),
                    (None, none),
                    "row: cap {cap}: all of it"
                );
            }
            true => {
                assert_eq!(
                    out.unwritten,
                    Some(Unwritten::File(want.into_bytes())),
                    "row: cap {cap}: the word is in the answer"
                );
                assert!(
                    matches!(out.unsaved, UnsavedChanges::Known { count: 1, since_ms: Some(at) }
                        if at == m.h.now.load(Ordering::SeqCst)),
                    "row: cap {cap}: one change its file never got: {:?}",
                    out.unsaved
                );
            }
        }
        assert!(
            matches!(s.read(c), Err(SessionError::Closed { .. })),
            "row: cap {cap}: the tab is told"
        );
        drop(s);
        o.close().unwrap();
    }
    let _ = std::fs::remove_dir_all(&m.d);
}

/// A healthy doc is never set aside, open or not; one that isn't there neither.
#[test]
fn a_healthy_doc_is_never_set_aside() {
    for cap in [0, 1] {
        healthy_never_aside(cap);
    }
}

/// [`a_healthy_doc_is_never_set_aside`] at writers cap `cap`.
fn healthy_never_aside(cap: usize) {
    let m = make(cap);
    let copy = fresh_copy(&m);
    let o = open(&m, &copy, StoreSettings::DEFAULT).unwrap();
    for stored in [false, true] {
        for loaded in [false, true] {
            if loaded {
                o.change(BAD, stored).unwrap();
            }
            let out = o.set_aside(stored);
            assert!(
                out.as_ref().is_err_and(|e| e.report().exit() == 2),
                "row: cap {cap}: stored {stored}, loaded {loaded}: refused: {out:?}"
            );
            o.change(BAD, stored).unwrap();
        }
    }
    let none = o.mgr.set_aside(Arc::new(MD), &key("none.md"));
    assert!(
        none.is_err_and(|e| e.report().exit() == 4),
        "row: cap {cap}: not there"
    );
    assert_eq!(
        o.mgr.docs_aside().unwrap(),
        [],
        "row: cap {cap}: none aside"
    );
    o.close().unwrap();
    let _ = std::fs::remove_dir_all(&m.d);
}

/// One file's doc set aside twice, the fresh one damaged too: two entries with the same old key,
/// each let go by itself. A purge of the doc there now says they hold a history it didn't search.
/// The move is on disk when the call returns, whatever the store's grouping.
#[test]
fn a_file_set_aside_twice_has_two_entries_and_a_purge_names_them() {
    for cap in [0, 1] {
        aside_twice(cap);
    }
}

/// [`a_file_set_aside_twice_has_two_entries_and_a_purge_names_them`] at writers cap `cap`.
fn aside_twice(cap: usize) {
    let m = make(cap);
    let copy = fresh_copy(&m);
    for time in 1..=2 {
        let store = DocStore::open(&copy).unwrap();
        let id = store.find(&key("bad.md")).unwrap().unwrap();
        drop(store);
        assert!(
            damage(&copy, "docs", id, How::Garbage) > 0,
            "control: cap {cap}"
        );
        let o = open(&m, &copy, grouped()).unwrap();
        o.change(GOOD, false).unwrap();
        o.set_aside(false).unwrap();
        assert_eq!(
            o.store.durable_through(),
            o.store.commits(),
            "row: cap {cap}: the move is on disk when the call returns"
        );
        assert_eq!(
            o.mgr.docs_aside().unwrap().len(),
            time,
            "row: cap {cap}: each has its own"
        );
        o.change(BAD, false).unwrap();
        o.close().unwrap();
    }
    let o = open(&m, &copy, StoreSettings::DEFAULT).unwrap();
    let purge = |o: &Opened| {
        let s = o.text(BAD).unwrap();
        let c = s.join(ada(), Stay::Held).unwrap().conn;
        let out = s.purge(c, PurgeRequest::new(PurgeScope::History)).unwrap();
        s.leave(c).unwrap();
        out.not_reached
    };
    assert!(
        purge(&o).contains(&NotReached::SetAside(2)),
        "row: cap {cap}: named"
    );
    let all = o.mgr.docs_aside().unwrap();
    assert!(
        all.iter().all(|a| a.was == Some(key("bad.md"))) && all[0].aside != all[1].aside,
        "row: cap {cap}: {all:?}"
    );
    o.mgr.delete_doc(&all[0].aside).unwrap();
    assert_eq!(
        o.mgr.docs_aside().unwrap(),
        all[1..],
        "row: cap {cap}: the other stays"
    );
    o.mgr.delete_doc(&all[1].aside).unwrap();
    let said = purge(&o);
    assert!(
        !said.iter().any(|n| matches!(n, NotReached::SetAside(_))),
        "row: cap {cap}: none left to name: {said:?}"
    );
    o.close().unwrap();
    let _ = std::fs::remove_dir_all(&m.d);
}

/// An owner who erases hears of every copy set aside: of a file that has no doc of its own any more,
/// of one that was renamed since, and of all in the space; and one call deletes every copy of a file,
/// and only those. Plant `aside-copies-keep-the-old-name`.
#[test]
fn every_copy_of_a_file_is_found_and_goes_at_once() {
    for cap in [0, 1] {
        every_copy(cap);
    }
}

/// [`every_copy_of_a_file_is_found_and_goes_at_once`] at writers cap `cap`.
fn every_copy(cap: usize) {
    let m = make(cap);
    let copy = fresh_copy(&m);
    // two copies of one file, one of another
    for (name, stored) in [("bad.md", false), ("bad.md", false), ("bad.idx", true)] {
        let store = DocStore::open(&copy).unwrap();
        let id = store.find(&key(name)).unwrap().unwrap();
        drop(store);
        assert!(
            damage(&copy, "docs", id, How::Garbage) > 0,
            "control: cap {cap}"
        );
        let o = open(&m, &copy, StoreSettings::DEFAULT).unwrap();
        o.set_aside(stored).unwrap();
        o.change(BAD, stored).unwrap();
        o.close().unwrap();
    }
    let o = open(&m, &copy, StoreSettings::DEFAULT).unwrap();
    let n = |path: &str| o.mgr.docs_aside_under("ws", path).unwrap().len();
    assert_eq!(
        (n("bad.md"), n("bad.idx"), n("bad"), n("")),
        (2, 1, 0, 3),
        "row: cap {cap}: every copy is found"
    );
    assert_eq!(
        o.mgr.docs_aside_under("other", "").unwrap(),
        [],
        "row: cap {cap}: none in another space"
    );

    // renamed, as a host renames: the copies go by the new name, in a folder too
    o.mgr.rekey(&key("bad.md"), key("a/new.md")).unwrap();
    assert_eq!(
        (n("bad.md"), n("a/new.md"), n("a"), n("")),
        (0, 2, 2, 3),
        "row: cap {cap}: the copies are found by the file's name now"
    );
    // the file's own doc gone: the copies are still told
    o.mgr.delete_doc(&key("a/new.md")).unwrap();
    assert_eq!(
        n("a/new.md"),
        2,
        "row: cap {cap}: a file with no doc of its own"
    );

    let ids: Vec<DocId> = o
        .mgr
        .docs_aside_under("ws", "a/new.md")
        .unwrap()
        .iter()
        .map(|a| o.store.find(&a.aside).unwrap().unwrap())
        .collect();
    let gone = o.mgr.delete_aside_of(&key("a/new.md")).unwrap();
    assert_eq!(gone.len(), 2, "row: cap {cap}: both at once: {gone:?}");
    for id in ids {
        let left = o.store.tables_holding(id).unwrap();
        assert!(
            left.is_empty(),
            "row: cap {cap}: nothing of it is left: {left:?}"
        );
    }
    assert_eq!(
        (n("a/new.md"), n("bad.idx"), n("")),
        (0, 1, 1),
        "row: cap {cap}: only those"
    );
    assert_eq!(
        o.mgr.delete_aside_of(&key("a/new.md")).unwrap(),
        [],
        "row: cap {cap}: none left to delete"
    );
    o.change(GOOD, false).unwrap();
    o.close().unwrap();
    let _ = std::fs::remove_dir_all(&m.d);
}

/// A space with a doc whose own row is damaged, set aside or not, is deleted whole.
#[test]
fn a_space_with_a_damaged_doc_is_deleted_whole() {
    for cap in [0, 1] {
        space_deleted_whole(cap);
    }
}

/// [`a_space_with_a_damaged_doc_is_deleted_whole`] at writers cap `cap`.
fn space_deleted_whole(cap: usize) {
    let m = make(cap);
    for aside in [false, true] {
        let copy = fresh_copy(&m);
        for id in [m.text, m.stored] {
            assert!(
                damage(&copy, "docs", id, How::Garbage) > 0,
                "control: cap {cap}"
            );
        }
        let o = open(&m, &copy, StoreSettings::DEFAULT).unwrap();
        if aside {
            o.set_aside(false).unwrap();
            o.set_aside(true).unwrap();
        }
        let gone = o.mgr.delete_space("ws");
        let gone =
            gone.unwrap_or_else(|e| panic!("row: cap {cap}: aside {aside}: the space goes: {e:?}"));
        assert_eq!(gone.len(), 4, "row: cap {cap}: aside {aside}: {gone:?}");
        for id in [m.text, m.stored] {
            let left = o.store.tables_holding(id).unwrap();
            assert!(left.is_empty(), "row: cap {cap}: aside {aside}: {left:?}");
        }
        assert_eq!(
            o.mgr.docs_aside().unwrap(),
            [],
            "row: cap {cap}: aside {aside}: none aside"
        );
        o.close().unwrap();
    }
    let _ = std::fs::remove_dir_all(&m.d);
}

/// What is kept of a doc set aside is `meta` rows, never a table of its own: a store this build
/// wrote after a set-aside holds no `set_aside` table, so an older kit copies it in a rewrite and
/// its purges go on; the doc's one key holds what the list says.
#[test]
fn a_store_written_after_a_set_aside_has_no_set_aside_table() {
    for cap in [0, 1] {
        no_set_aside_table(cap);
    }
}

/// [`a_store_written_after_a_set_aside_has_no_set_aside_table`] at writers cap `cap`.
fn no_set_aside_table(cap: usize) {
    use redb::TableHandle;
    let m = make(cap);
    let copy = fresh_copy(&m);
    for (id, stored) in [(m.text, false), (m.stored, true)] {
        assert!(
            damage(&copy, "docs", id, How::Garbage) > 0,
            "control: cap {cap}"
        );
        let o = open(&m, &copy, StoreSettings::DEFAULT).unwrap();
        o.set_aside(stored).unwrap();
        o.store.rewrite_file().unwrap();
        assert_eq!(
            o.mgr.docs_aside().unwrap().len(),
            1 + stored as usize,
            "control: cap {cap}"
        );
        o.close().unwrap();
    }
    let tables: Vec<String> = {
        let db = redb::Database::open(&copy).unwrap();
        let r = db.begin_read().unwrap();
        let all = r.list_tables().unwrap().map(|t| t.name().to_owned());
        all.collect()
    };
    assert!(
        !tables.iter().any(|t| t == "set_aside"),
        "row: cap {cap}: no set_aside table: {tables:?}"
    );
    let keys = meta_rows(&copy, "aside/");
    let of = |id: DocId| {
        let p = format!("{id:020}/");
        keys.iter()
            .filter(|(k, v)| k.starts_with(&p) && *v == 1)
            .count()
    };
    assert_eq!(
        (keys.len(), of(m.text), of(m.stored)),
        (2, 1, 1),
        "row: cap {cap}: one key each: {keys:?}"
    );
    let o = open(&m, &copy, StoreSettings::DEFAULT).unwrap();
    let all = o.mgr.docs_aside().unwrap();
    assert_eq!(
        {
            let mut was: Vec<_> = all.iter().map(|a| a.was.clone()).collect();
            was.sort_by_key(|k| k.as_ref().map(|k| k.path.clone()));
            was
        },
        [Some(key("bad.idx")), Some(key("bad.md"))],
        "row: cap {cap}: both listed, by the key they were at: {all:?}"
    );
    o.close().unwrap();
    let _ = std::fs::remove_dir_all(&m.d);
}
