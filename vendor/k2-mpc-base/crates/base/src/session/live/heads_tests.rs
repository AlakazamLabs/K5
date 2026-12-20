//! The version headers a session keeps (`live/heads.rs`) give the answer a read of every version
//! gives, however the versions came: each way they could go stale, then every lookup of a save
//! compared with the full read. (Each lookup also checks itself against a full read in a test
//! build: `version_where`, and the index against it at each load: `heads_current`.) And the
//! index the headers load from (`store/version_index.rs`, in memory only): made by a doc's first
//! lookup in one pass over its versions, read whole again only where it is behind, never
//! answering from a stale one, holding nothing a purge or a removal must take, and never stored.

use super::super::word_author_tests::{engines, Fx};
use super::heads::Order;
use super::*;
use crate::store::{Indexed, VersionInfo};
use crate::text::lines::Tokens;

const LINE: &str = "ann wrote this line and it stays.\n";

/// Ann's doc with `n` versions, one change before each.
fn with_versions(native: bool, n: usize) -> Fx {
    let f = Fx::new(native, Tokens::Words);
    f.edit(f.ann, 0, 0, &LINE.repeat(20));
    for k in 0..n {
        f.edit(f.ann, 0, 0, "x");
        f.s.name_version(f.ann, &format!("v{k}"), None).unwrap();
    }
    f
}

fn store_of(f: &Fx) -> (Arc<DocStore>, DocId) {
    let st = f.s.lock().unwrap();
    (f.s.store(&st).unwrap().clone(), f.s.doc_id)
}

/// Every lookup a save makes, through the headers, and through a read of every version: equal.
fn lookups_agree(f: &Fx, row: &str) {
    agree(&f.s, row);
}

fn agree(s: &Session, row: &str) {
    let (store, doc) = {
        let st = s.lock().unwrap();
        (s.store(&st).unwrap().clone(), s.doc_id)
    };
    let all = store.version_infos(doc).unwrap();
    let st = s.lock().unwrap();
    let seqs: Vec<Seq> = all
        .iter()
        .map(|v| v.seq)
        .chain([0, st.version, Seq::MAX])
        .collect();
    let id = |v: Option<VersionInfo>| v.map(|v| v.id);
    for &q in &seqs {
        let newest = all.iter().filter(|v| v.seq == q).map(|v| v.id).max();
        let got = s.version_where(&st, Order::Newest, |v| v.seq == q).unwrap();
        assert_eq!(id(got), newest, "{row}: the newest version at {q}");
        let oldest = all
            .iter()
            .find(|v| v.seq == q && v.redacted.is_empty())
            .map(|v| v.id);
        let got = s.version_where(&st, Order::Oldest, |v| v.seq == q && !v.redacted);
        assert_eq!(id(got.unwrap()), oldest, "{row}: the merge base at {q}");
    }
    let outside = all
        .iter()
        .filter(|v| v.reason == VersionReason::External)
        .map(|v| v.seq)
        .max();
    let got = s.version_where(&st, Order::HighestSeq, |v| {
        v.reason == VersionReason::External
    });
    assert_eq!(
        got.unwrap().map(|v| v.seq),
        outside,
        "{row}: the last outside save's"
    );
    for v in &all {
        assert!(
            s.version_is(&st, v.id, v.seq).unwrap(),
            "{row}: version {} is there",
            v.id
        );
    }
    assert!(
        !s.version_is(&st, Seq::MAX, 1).unwrap(),
        "{row}: no such version"
    );
}

/// A host stores a version with an older seq through the store, while the doc is loaded: it is
/// found, by seq and as the last outside save's.
#[test]
fn a_version_stored_with_an_older_seq_is_found() {
    for &native in engines() {
        let f = with_versions(native, 4);
        lookups_agree(&f, "control");
        let (store, doc) = store_of(&f);
        let (_, mut v) = store.versions(doc).unwrap().into_iter().nth(1).unwrap();
        v.reason = VersionReason::External;
        v.name = None;
        v.seq = 1;
        store.put_version(doc, &v).unwrap();
        lookups_agree(&f, &format!("row: native={native}: an older seq"));
    }
}

/// The newest version deleted and its id given to the next one stored, with another seq.
#[test]
fn the_newest_deleted_and_its_id_given_again_is_read_again() {
    for &native in engines() {
        let f = with_versions(native, 3);
        lookups_agree(&f, "control");
        let (store, doc) = store_of(&f);
        let (vid, mut v) = store.versions(doc).unwrap().pop().unwrap();
        v.name = None;
        store.put_version(doc, &v).unwrap();
        lookups_agree(&f, "control: held");
        let (again, _) = store.versions(doc).unwrap().pop().unwrap();
        store.delete_version(doc, again).unwrap();
        v.seq = 2;
        v.reason = VersionReason::External;
        let reused = store.put_version(doc, &v).unwrap();
        assert_eq!(reused, again, "control: the id is given again");
        assert!(reused > vid, "control: after the named one");
        lookups_agree(&f, &format!("row: native={native}: an id given again"));
    }
}

/// A version deleted under the headers (not the newest, and the last outside save's): never
/// returned.
#[test]
fn a_version_deleted_under_them_is_never_returned() {
    for &native in engines() {
        let f = with_versions(native, 3);
        let (store, doc) = store_of(&f);
        let (_, mut v) = store.versions(doc).unwrap().pop().unwrap();
        v.name = None;
        v.reason = VersionReason::External;
        let outside = store.put_version(doc, &v).unwrap();
        v.reason = VersionReason::Idle;
        store.put_version(doc, &v).unwrap();
        lookups_agree(&f, "control");
        store.delete_version(doc, outside).unwrap();
        lookups_agree(&f, &format!("row: native={native}: deleted under them"));
    }
}

/// The session's own cuts: a named version, a restore, an outside save, and the doc loaded again.
#[test]
fn the_sessions_own_versions_and_a_restart_are_found() {
    for &native in engines() {
        let row = format!("row: native={native}");
        let f = with_versions(native, 2);
        lookups_agree(&f, "control");
        let (store, doc) = store_of(&f);
        let first = store.versions(doc).unwrap()[0].0;
        f.s.restore(f.ann, first).unwrap();
        lookups_agree(&f, &format!("{row}: a restore"));
        f.s.flush(f.ann).unwrap();
        let path = f.dir.join("ws").join("d.json");
        let now = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, now.replacen("stays", "goes", 1)).unwrap();
        f.s.file_changed().unwrap();
        lookups_agree(&f, &format!("{row}: an outside save"));
        f.s.reload_for_tests().unwrap();
        lookups_agree(&f, &format!("{row}: loaded again"));
    }
}

/// Retention under the headers: a pass removes unnamed versions (the newest, the named ones and
/// the original stay) while the doc is loaded; none is returned again.
#[test]
fn versions_retention_removed_under_them_are_never_returned() {
    for &native in engines() {
        let f = with_versions(native, 2);
        let (store, doc) = store_of(&f);
        let (_, mut v) = store.versions(doc).unwrap().pop().unwrap();
        v.name = None;
        v.reason = VersionReason::Idle;
        for _ in 0..4 {
            store.put_version(doc, &v).unwrap();
        }
        lookups_agree(&f, "control");
        let r = crate::store::Retention {
            keep_all_ms: 0,
            hourly_until_ms: 0,
            max_count: 1,
            max_bytes: u64::MAX,
            order: crate::store::Order::OldestFirst,
        };
        let gone = store
            .thin_versions(
                doc,
                u64::MAX / 2,
                &r,
                &Default::default(),
                crate::store::KIT,
            )
            .unwrap();
        assert!(!gone.is_empty(), "control: retention removed some");
        lookups_agree(&f, &format!("row: native={native}: {} removed", gone.len()));
    }
}

/// A version renamed through the store while the doc is loaded (a host's name, then another): the
/// headers hold its name as the store does.
#[test]
fn a_version_renamed_through_the_store_is_read_again() {
    for &native in engines() {
        let f = with_versions(native, 2);
        let (store, doc) = store_of(&f);
        lookups_agree(&f, "control");
        let (vid, _) = store.versions(doc).unwrap().pop().unwrap();
        store.name_version(doc, vid, "a host's name").unwrap();
        lookups_agree(&f, &format!("row: native={native}: named"));
        store.name_version(doc, vid, "another").unwrap();
        lookups_agree(&f, &format!("row: native={native}: renamed"));
    }
}

/// The engine switch, through the manager while the doc is loaded: the switch's own version is
/// found by the doc as it is after it.
#[cfg(feature = "native")]
#[test]
fn an_engine_switch_through_the_manager_is_found() {
    let f = with_versions(false, 2);
    lookups_agree(&f, "control");
    let key = DocKey {
        space: "ws".into(),
        path: "d.json".into(),
    };
    let pack = super::super::TextFilePack::new("markdown", 16 << 20).with_tokens(Tokens::Words);
    let pack = Arc::new(pack);
    let opts = super::super::SwitchOptions::new();
    f.mgr
        .switch_to_native(pack.clone(), &key, "ann", &opts)
        .unwrap();
    let root = f.dir.join("ws");
    let s = f
        .mgr
        .open_file(pack, &key, &root.join("d.json"), &root)
        .unwrap();
    agree(&s, "row: after the switch");
}

/// The index as the store's versions say it should be: an entry for each, and no other.
fn index_is_the_stores(store: &DocStore, doc: DocId, row: &str) {
    let stored: Vec<Indexed> = store
        .version_infos(doc)
        .unwrap()
        .iter()
        .map(Indexed::of)
        .collect();
    assert_eq!(
        store.version_index_rows_for_tests(doc),
        stored,
        "{row}: the index holds the store's versions and no other"
    );
}

/// The index is made by a doc's first lookup and kept with the session: none is held before it,
/// the first lookup reads the versions whole once and fills it, and the next lookup, after a cut
/// the index follows, reads the index, the newest version row and no other version whole.
/// `MPC_BETA_PLANT=index-not-filled` fails where the index should be filled.
#[test]
fn the_first_lookup_reads_whole_once_and_fills_the_index() {
    for &native in engines() {
        let row = format!("row: native={native}");
        let f = with_versions(native, 20);
        let (store, doc) = store_of(&f);
        f.s.heads_dropped_for_tests();
        assert!(
            store.version_index_rows_for_tests(doc).is_empty(),
            "control: no index held before the first lookup"
        );
        crate::differential::take_heads_read_whole();
        lookups_agree(&f, &format!("{row}: the first lookup"));
        let first = crate::differential::take_heads_read_whole();
        assert_eq!(
            first, 1,
            "{row}: the first lookup reads the versions whole once"
        );
        index_is_the_stores(&store, doc, &format!("{row}: filled"));
        f.edit(f.ann, 0, 0, "y");
        f.s.name_version(f.ann, "after the first lookup", None)
            .unwrap();
        index_is_the_stores(&store, doc, &format!("{row}: a cut followed"));
        crate::differential::take_version_reads();
        lookups_agree(&f, &format!("{row}: the next lookup"));
        let again = crate::differential::take_heads_read_whole();
        let reads = crate::differential::take_version_reads();
        println!(
            "INDEX {row}: the next lookup read versions whole {again} times, {} bytes of version rows in {} reads",
            reads.bytes(),
            reads.calls.len()
        );
        assert_eq!(again, 0, "{row}: the next lookup reads the index");
    }
}

/// The cost of the first lookup: one pass over the doc's versions, each version row read once, in
/// one read of them (counted rows and bytes, no timing), its answer taken from that pass; nothing
/// is read before it (no index is stored to read). The next lookup, after a cut the index
/// follows, reads no version whole: at most the newest row and the row it answers.
#[test]
fn the_first_lookup_is_one_pass_over_the_versions() {
    for &native in engines() {
        let row = format!("row: native={native}");
        let f = with_versions(native, 30);
        let (store, doc) = store_of(&f);
        f.s.heads_dropped_for_tests();
        let all = store.version_infos(doc).unwrap();
        let bytes: u64 = all.iter().map(|v| v.bytes).sum();
        assert!(all.len() > 30, "control: {row}: {} versions", all.len());
        crate::differential::take_heads_read_whole();
        crate::differential::take_heads_rows_read();
        crate::differential::take_version_reads();
        let got = {
            let st = f.s.lock().unwrap();
            f.s.version_where(&st, Order::Newest, |_| true).unwrap()
        };
        let passes = crate::differential::take_heads_read_whole();
        let rows = crate::differential::take_heads_rows_read();
        let reads = crate::differential::take_version_reads();
        println!(
            "PASS {row}: {} versions: {passes} passes, {rows} rows, {} bytes in {} reads",
            all.len(),
            reads.bytes(),
            reads.calls.len()
        );
        assert_eq!(
            got.map(|v| v.id),
            all.last().map(|v| v.id),
            "{row}: the answer"
        );
        assert_eq!(passes, 1, "{row}: the first lookup reads them whole once");
        assert_eq!(
            rows,
            all.len() as u64,
            "{row}: one pass: each version row once"
        );
        assert_eq!(
            reads.calls.len(),
            1,
            "{row}: one read of the versions' rows: {:?}",
            reads.calls
        );
        assert_eq!(
            reads.bytes(),
            bytes,
            "{row}: the pass's bytes are the rows'"
        );
        // a cut the index follows, then a lookup of the first version
        f.edit(f.ann, 0, 0, "y");
        f.s.name_version(f.ann, "after the first lookup", None)
            .unwrap();
        crate::differential::take_heads_read_whole();
        crate::differential::take_heads_rows_read();
        crate::differential::take_version_reads();
        let first = all[0].id;
        let got = {
            let st = f.s.lock().unwrap();
            f.s.version_where(&st, Order::Oldest, |v| v.id == first)
                .unwrap()
        };
        let passes = crate::differential::take_heads_read_whole();
        let rows = crate::differential::take_heads_rows_read();
        let reads = crate::differential::take_version_reads();
        assert_eq!(got.map(|v| v.id), Some(first), "{row}: the next answer");
        assert_eq!(
            (passes, rows),
            (0, 0),
            "{row}: the next lookup reads none whole"
        );
        assert!(
            reads.calls.len() <= 2,
            "{row}: the next lookup reads the newest row and its answer's at most: {:?}",
            reads.calls
        );
    }
}

/// A store this build wrote has no table for the index: after a doc's lookups (the index made),
/// its cuts, a delete, retention's removals and a purge (each kept in the index), the store's
/// tables, listed by the store library, are the versions' and others, never `version_index`.
#[test]
fn a_store_this_build_wrote_has_no_version_index_table() {
    use crate::session::{PurgeRequest, PurgeScope};
    use redb::TableHandle;
    for &native in engines() {
        let row = format!("row: native={native}");
        let f = with_versions(native, 3);
        let (store, doc) = store_of(&f);
        lookups_agree(&f, "control");
        let (_, mut v) = store.versions(doc).unwrap().pop().unwrap();
        v.name = None;
        v.reason = VersionReason::Idle;
        let one = store.put_version(doc, &v).unwrap();
        store.put_version(doc, &v).unwrap();
        store.delete_version(doc, one).unwrap();
        let r = crate::store::Retention {
            keep_all_ms: 0,
            hourly_until_ms: 0,
            max_count: 1,
            max_bytes: u64::MAX,
            order: crate::store::Order::OldestFirst,
        };
        store
            .thin_versions(
                doc,
                u64::MAX / 2,
                &r,
                &Default::default(),
                crate::store::KIT,
            )
            .unwrap();
        f.s.purge(f.ann, PurgeRequest::new(PurgeScope::History))
            .unwrap();
        lookups_agree(&f, &row);
        index_is_the_stores(&store, doc, &format!("{row}: kept in memory"));
        assert!(
            store.version_index_edits(doc).is_some(),
            "control: {row}: the index is held"
        );
        let names: Vec<String> = {
            let r = store.begin_read().unwrap();
            r.list_tables()
                .unwrap()
                .map(|t| t.name().to_owned())
                .collect()
        };
        assert!(
            names.iter().any(|n| n == "versions"),
            "control: {row}: the store's tables are listed: {names:?}"
        );
        assert!(
            !names.iter().any(|n| n == "version_index"),
            "{row}: no version_index table: {names:?}"
        );
    }
}

/// Writes behind the index (a cut, retention's removal, a delete of the newest and its id given
/// again, each with no edit of the index and uncounted, as no writer of this kit writes), then a
/// write this process counts (the headers load again, from the index) and an outside save: each
/// noticed (the versions read whole) and answered as a read of every version answers, never from
/// the stale index. `MPC_BETA_PLANT=index-check-skipped` fails the removal (not noticed).
#[test]
fn writes_behind_the_index_are_noticed_and_never_answered_from_it() {
    for &native in engines() {
        for case in [
            "a cut",
            "a retention removal",
            "a delete of the newest, its id given again",
        ] {
            let row = format!("row: native={native}: {case} behind the index");
            let f = with_versions(native, 3);
            let (store, doc) = store_of(&f);
            lookups_agree(&f, "control");
            let (_, mut v) = store.versions(doc).unwrap().pop().unwrap();
            v.name = None;
            match case {
                "a cut" => {
                    v.reason = VersionReason::External;
                    v.seq = 1;
                    store.put_version_behind_the_index(doc, &v);
                }
                "a retention removal" => {
                    // the last outside save's version, then one after it: the save asks for the
                    // first, which the removal behind the index took
                    v.reason = VersionReason::External;
                    let outside = store.put_version(doc, &v).unwrap();
                    v.reason = VersionReason::Idle;
                    store.put_version(doc, &v).unwrap();
                    store.delete_version_behind_the_index(doc, outside);
                }
                _ => {
                    v.reason = VersionReason::Idle;
                    let newest = store.put_version(doc, &v).unwrap();
                    store.delete_version_behind_the_index(doc, newest);
                    v.seq = 2;
                    v.reason = VersionReason::External;
                    let again = store.put_version_behind_the_index(doc, &v);
                    assert_eq!(again, newest, "control: the id is given again");
                }
            }
            assert!(
                !store.version_index_rows_for_tests(doc).is_empty(),
                "control: {row}: the index is held"
            );
            store.count_version_write_for_tests(doc);
            crate::differential::take_heads_read_whole();
            f.s.flush(f.ann).unwrap();
            let path = f.dir.join("ws").join("d.json");
            let now = std::fs::read_to_string(&path).unwrap();
            std::fs::write(&path, now.replacen("stays", "goes", 1)).unwrap();
            f.s.file_changed().unwrap();
            lookups_agree(&f, &row);
            let whole = crate::differential::take_heads_read_whole();
            assert!(whole >= 1, "{row}: noticed (read whole {whole} times)");
        }
    }
}

/// Every purge scope, and a person's removal: after each the index holds an entry for each stored
/// version and no other (no entry names a version a purge or a removal took), each redacted as its
/// version is. It holds nothing personal: an entry is a version's id, its seq (a log position),
/// its reason (why the kit cut it) and whether a purge cut it; no name, author, time or content.
#[test]
fn a_purge_or_a_removal_leaves_the_index_the_stores() {
    use crate::session::{PurgeRequest, PurgeScope};
    for &native in engines() {
        let scopes = [
            PurgeScope::History,
            PurgeScope::Changes { from: 1, to: 2 },
            PurgeScope::Versions { from: 1, to: 2 },
            PurgeScope::Text(LINE.trim_end().to_owned()),
            PurgeScope::Participant {
                pid: "bea".into(),
                pseudonym: "someone".into(),
            },
        ];
        for scope in scopes {
            let what = match &scope {
                PurgeScope::History => "the history",
                PurgeScope::Changes { .. } => "changes",
                PurgeScope::Versions { .. } => "versions",
                PurgeScope::Text(_) => "a text",
                PurgeScope::Participant { .. } => "a person's removal",
                _ => "another scope",
            };
            let row = format!("row: native={native}: {what}");
            let f = with_versions(native, 3);
            f.edit(f.bea, 0, 0, "bea wrote this. ");
            f.s.name_version(f.bea, "bea's", None).unwrap();
            let (store, doc) = store_of(&f);
            lookups_agree(&f, "control");
            f.s.purge(f.ann, PurgeRequest::new(scope)).unwrap();
            index_is_the_stores(&store, doc, &row);
            lookups_agree(&f, &row);
            let entries = store.version_index_rows_for_tests(doc);
            println!(
                "INDEX {row}: {} entries, the first {:?}",
                entries.len(),
                entries.first()
            );
        }
    }
}

/// A version that can't be read (damage on disk, which the doc opens with and lists), the newest
/// or one before it, under a held index, then a write this process counts (the headers load
/// again, from the index): every lookup answers as a read of every version answers, from the
/// index or past it, where the index read the newest version's row, and a lookup the row it
/// returns, only if they could be decoded. And a purge that takes that version out whole takes its
/// entry with it.
#[test]
fn an_unreadable_version_is_answered_as_a_full_read_answers_it() {
    use crate::session::{PurgeRequest, PurgeScope};
    for &native in engines() {
        for which in ["the newest", "one before it"] {
            let row = format!("row: native={native}: {which}");
            let f = with_versions(native, 4);
            let (store, doc) = store_of(&f);
            lookups_agree(&f, "control");
            let all = store.version_infos(doc).unwrap();
            let v = match which {
                "the newest" => all[all.len() - 1].clone(),
                _ => all[all.len() - 2].clone(),
            };
            store.damage_version_as_on_disk(doc, v.id);
            store.count_version_write_for_tests(doc);
            {
                let st = f.s.lock().unwrap();
                let at_seq = f.s.version_where(&st, Order::Newest, |e| e.seq == v.seq);
                assert!(at_seq.is_ok(), "{row}: a lookup at its seq: {at_seq:?}");
                let by_id = f.s.version_where(&st, Order::Oldest, |e| e.id == v.id);
                assert!(by_id.is_ok(), "{row}: a lookup by its id: {by_id:?}");
            }
            lookups_agree(&f, &row);
            let whole = PurgeScope::Versions {
                from: v.id,
                to: v.id,
            };
            f.s.purge(f.ann, PurgeRequest::new(whole)).unwrap();
            index_is_the_stores(&store, doc, &format!("{row}: taken out whole"));
        }
    }
}
