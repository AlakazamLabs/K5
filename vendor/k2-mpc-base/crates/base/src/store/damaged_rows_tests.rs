//! One doc's damaged row never shuts the store, on the paths v0.28.2's table
//! (`session/grouped_commit_tests/damaged_rows.rs`) doesn't reach, because they read rows of more
//! than one doc, or a row many docs share: what every open reads of a doc an older kit deleted (the
//! orphan sweep), the blob removal of every GC and every purge (every doc's blob names), the
//! once-per-store sweep of the authored table, and the approvals backfill of a format-3 store.
//!
//! Each row: two docs (or more), one row damaged, as bytes no kit wrote and as a row with more
//! after it, as a later kit may write it. The store opens, or the removal runs; the other doc
//! loads and takes a change; the damaged row's doc, version or blob answers for itself. And no row
//! is passed over silently: each is told once ([`PassedRow`], to the host
//! `AuditEvent::DamagedRowPassed`: [`each_row_passed_over_is_told_to_the_host_once`]), naming its
//! kind, its doc or blob, and the counts it left on a kept blob.
//!
//! Plants (`MPC_BETA_PLANT`), each the path as it was, caught at its row's own assertion:
//! `orphan-ref-shuts-the-store` and `orphan-blob-row-shuts-the-store` at "the store opens" of
//! [`an_orphans_damaged_row_never_shuts_the_store`]; `damaged-blob-row-stops-every-gc` at "the gc
//! finds the others" and `damaged-ref-stops-every-removal` at "the removal goes on" of
//! [`one_damaged_row_never_stops_the_removal_of_another_blob`];
//! `damaged-record-shuts-the-sweep` at "the store opens" of
//! [`one_docs_damaged_row_never_shuts_the_authored_sweep`]; and
//! `damaged-version-shuts-the-backfill` at "the store opens" of
//! [`one_damaged_version_never_shuts_the_approvals_backfill`]. `passed-row-not-told` and
//! `passed-row-not-noted` (none told) at "is told"; `orphan-carrier-row-silent` at "it is told" of
//! [`an_orphans_damaged_row_never_shuts_the_store`].

use std::path::Path;

use redb::{Database, ReadableTable};

use super::blob::{enc_row, BlobRow, BLOBS, BLOB_APPROVALS, BLOB_VERSIONS};
use super::blob_refs::{enc_ref, DOC_BLOB_REFS};
use super::damage::{damage, How};
use super::enc::W;
use super::history::{
    enc_authored, enc_record, RecordHunk, RecordRoot, RevertRecord, RootHunks, AUTHORED, REVERTS,
};
use super::live_carrier::{LIVE_CARRIERS, VERSION_CARRIERS};
use super::tests::{blob_v, key, meta, TmpDir};
use super::*;
use crate::blob::BlobId;

const HOWS: [How; 2] = [How::Garbage, How::Longer];
/// Nothing told.
const NONE: Vec<PassedRow> = Vec::new();

/// `v` damaged as `how` says (`damage.rs`).
fn damaged(v: &[u8], how: How) -> Vec<u8> {
    match how {
        How::Garbage => vec![0xff; 3],
        How::Longer => [v, &[1, 2, 3]].concat(),
    }
}

fn entry(author: &str, client: u64, update: Vec<u8>) -> LogEntry {
    LogEntry::yrs(author.into(), client, 5, "cli".into(), update, None)
}

/// The other doc, a text doc, loads and takes a change.
fn works(s: &DocStore, id: DocId, what: &str) {
    let loaded = s.load(id);
    assert!(
        loaded.is_ok(),
        "row: {what}: the other doc loads: {:?}",
        loaded.err()
    );
    let took = s.append(id, &[entry("p", 10, vec![1])]);
    assert!(
        took.is_ok(),
        "row: {what}: the other doc takes a change: {:?}",
        took.err()
    );
}

/// The docs with a row naming blob `b` in `doc_blob_refs` of the closed store at `path`.
fn naming(path: &Path, b: BlobId) -> Vec<DocId> {
    let db = Database::open(path).unwrap();
    let r = db.begin_read().unwrap();
    let t = r.open_table(DOC_BLOB_REFS).unwrap();
    let hex = b.to_hex();
    let mut v = Vec::new();
    for kv in t.iter().unwrap() {
        let (k, _) = kv.unwrap();
        let (id, h) = k.value();
        if h == hex {
            v.push(id);
        }
    }
    v
}

/// Blob `(no, b)`'s index row in the closed store at `path`, as bytes.
fn blob_bytes(path: &Path, no: u64, b: BlobId) -> Option<Vec<u8>> {
    let db = Database::open(path).unwrap();
    let r = db.begin_read().unwrap();
    let t = r.open_table(BLOBS).unwrap();
    let v = t
        .get((no, b.as_bytes().as_slice()))
        .unwrap()
        .map(|v| v.value().to_vec());
    v
}

/// What an older kit's delete leaves: doc `gone`, every table that kit knows erased, keeps its rows
/// in the tables it doesn't know, each naming blob `b` and holding a count on it (a value's, the
/// live carrier's and a version's carrier), beside doc `kept`, whose value names it too. The blob
/// holds those four counts. Returns the dir, `gone`, `kept`, the space's number and the blob.
fn orphan_store(tag: &str) -> (TmpDir, DocId, DocId, u64, BlobId) {
    let d = TmpDir::new(tag);
    let s = DocStore::open(d.db()).unwrap();
    let gone = s.create(&meta("gone.md")).unwrap();
    let kept = s.create(&meta("kept.md")).unwrap();
    let no = s
        .blob_space_or_create("ws-1", [1; 32], crate::store::KIT)
        .unwrap()
        .no;
    let b = BlobId::from_slice(&[3; 32]).unwrap();
    let w = s.begin_write(crate::store::KIT).unwrap();
    let row = enc_row(&BlobRow {
        size: 1,
        refs: 4,
        since_ms: 1,
    });
    w.open_table(BLOBS)
        .unwrap()
        .insert((no, b.as_bytes().as_slice()), row.as_slice())
        .unwrap();
    for id in [gone, kept] {
        w.open_table(DOC_BLOB_REFS)
            .unwrap()
            .insert((id, b.to_hex().as_str()), enc_ref(no).as_slice())
            .unwrap();
    }
    let mut carrier = W::default();
    carrier.u8(1).u64(no).bytes(b.as_bytes()).u64(1);
    w.open_table(LIVE_CARRIERS)
        .unwrap()
        .insert(gone, carrier.0.as_slice())
        .unwrap();
    // (a version's carrier: the same, and the version's seq)
    carrier.u64(1);
    w.open_table(VERSION_CARRIERS)
        .unwrap()
        .insert((gone, 1), carrier.0.as_slice())
        .unwrap();
    // the older kit's delete: every table it knows, none of the three above
    let swept = |t: &str| ADDITIVE_TABLES.iter().any(|a| a.rows.name() == t);
    for (t, _) in DOC_TABLES.iter().filter(|(t, _)| !swept(t.name())) {
        t.erase(&w, gone).unwrap();
    }
    w.open_table(PATHS)
        .unwrap()
        .remove(key("gone.md").index().as_str())
        .unwrap();
    w.commit().unwrap();
    drop(s);
    (d, gone, kept, no, b)
}

/// Every open sweeps the rows a doc an older kit deleted left, and gives back the counts they held
/// (`sweep_orphans`). One of them this kit can't read, or the row of the blob they name, keeps no
/// other doc, nor the store, shut: the store opens, the rows go, the other doc works, and the
/// blob is kept (its count stays where it can't be given back). The doc is gone, so nobody could
/// mend the row from it. A carrier row of it this kit can't read gives no count back either. Each
/// row passed over is told once. Plant `orphan-carrier-row-silent` (an unreadable carrier row
/// passed over unsaid) at "it is told".
#[test]
fn an_orphans_damaged_row_never_shuts_the_store() {
    // the control: nothing damaged, and the three counts the deleted doc held go back
    let (d, _, kept, no, b) = orphan_store("orphan-control");
    let s = DocStore::open(d.db()).unwrap();
    let refs = s.blob_row(no, &b).unwrap().map(|r| r.refs);
    assert_eq!(
        refs,
        Some(1),
        "control: the deleted doc's three counts go back"
    );
    assert_eq!(s.take_passed_rows(), NONE, "control: nothing is told");
    drop(s);
    assert_eq!(
        naming(&d.db(), b),
        [kept],
        "control: the deleted doc's row goes"
    );

    let cases = [
        "its value's row",
        "the blob's own row",
        "its carriers' rows",
    ];
    for how in HOWS {
        for (i, what) in cases.into_iter().enumerate() {
            let (d, gone, kept, no, b) = orphan_store(&format!("orphan-{i}-{how:?}"));
            let what = format!("{what}, {how:?}");
            match i {
                0 => {
                    let n = damage(&d.db(), "doc_blob_refs", gone, how);
                    assert_eq!(n, 1, "control: {what}: one row damaged");
                }
                1 => {
                    let db = Database::open(d.db()).unwrap();
                    let w = db.begin_write().unwrap();
                    {
                        let mut t = w.open_table(BLOBS).unwrap();
                        let k = (no, b.as_bytes().as_slice());
                        let was = t.get(k).unwrap().unwrap().value().to_vec();
                        t.insert(k, damaged(&was, how).as_slice()).unwrap();
                    }
                    w.commit().unwrap();
                }
                _ => {
                    for table in ["live_carriers", "version_carriers"] {
                        let n = damage(&d.db(), table, gone, how);
                        assert_eq!(n, 1, "control: {what}: one row of {table} damaged");
                    }
                }
            }
            let before = blob_bytes(&d.db(), no, b);

            let s = DocStore::open(d.db());
            assert!(s.is_ok(), "row: {what}: the store opens: {:?}", s.err());
            let s = s.unwrap();
            works(&s, kept, &what);
            // told once, naming the row's kind, the doc and the blob, and the counts kept
            let row = |table, blob, at, done, counts_kept| PassedRow {
                table,
                doc: Some(gone),
                blob,
                at,
                done,
                counts_kept,
            };
            let gone_too = PassedRow::REMOVED_WITH_ITS_DOC;
            let told = match i {
                0 => vec![row("doc_blob_refs", Some(b), None, gone_too, 1)],
                1 => vec![row("blobs", Some(b), None, PassedRow::COUNT_KEPT, 3)],
                // the blob a later kit's longer row names is read from its start
                _ => {
                    let named = (how == How::Longer).then_some(b);
                    vec![
                        row("live_carriers", named, None, gone_too, 1),
                        row("version_carriers", named, Some(1), gone_too, 1),
                    ]
                }
            };
            assert_eq!(s.take_passed_rows(), told, "row: {what}: it is told");
            assert_eq!(s.take_passed_rows(), NONE, "row: {what}: once");
            // the counts the readable rows held go back; an unreadable one's stays
            let left = match i {
                0 => Some(Some(2)),
                1 => None,
                _ => Some(Some(3)),
            };
            if let Some(left) = left {
                let refs = s.blob_row(no, &b).unwrap().map(|r| r.refs);
                assert_eq!(refs, left, "row: {what}: the blob is kept");
            }
            drop(s);
            assert_eq!(
                naming(&d.db(), b),
                [kept],
                "row: {what}: the deleted doc's rows go, the other doc's stay"
            );
            if i == 1 {
                assert_eq!(
                    blob_bytes(&d.db(), no, b),
                    before,
                    "row: {what}: the blob's row is left as it is"
                );
            }
        }
    }
}

/// Every GC, and every purge's blob removal, walks every doc's blob names
/// (`blob_refs::claim_named`) and every blob's row (`blob_collectable`). One row this kit can't
/// read keeps the removal of no other blob: a GC finds every other blob, and the removal goes on.
/// A blob whose row, or a row naming it, it can't read is kept (whether a count holds it isn't
/// known), and nothing is written over that row; the blob a doc whose own row it can't read names
/// is kept too (its space isn't known). The other doc's name takes its count, as ever.
#[test]
fn one_damaged_row_never_stops_the_removal_of_another_blob() {
    for how in HOWS {
        let what = format!("{how:?}");
        let d = TmpDir::new(&format!("removal-{how:?}"));
        let s = DocStore::open(d.db()).unwrap();
        let [bad, lost, good] =
            ["bad.md", "lost.md", "good.md"].map(|p| s.create(&meta(p)).unwrap());
        let no = s
            .blob_space_or_create("ws-1", [1; 32], crate::store::KIT)
            .unwrap()
            .no;
        let [x, y, u, v, z] = [1u8, 2, 3, 4, 5].map(|n| BlobId::from_slice(&[n; 32]).unwrap());
        for b in [x, y, u, v, z] {
            s.blob_index(no, &b, 1, 1, crate::store::KIT).unwrap();
        }
        let bad_ref = damaged(&enc_ref(0), how);
        let w = s.begin_write(crate::store::KIT).unwrap();
        {
            // names with no count yet: `bad`'s of x (its row damaged), `lost`'s of v (the doc's
            // own row damaged below), `good`'s of y; and a name no blob has
            let mut t = w.open_table(DOC_BLOB_REFS).unwrap();
            for (id, b) in [(lost, v), (good, y)] {
                t.insert((id, b.to_hex().as_str()), enc_ref(0).as_slice())
                    .unwrap();
            }
            t.insert((bad, x.to_hex().as_str()), bad_ref.as_slice())
                .unwrap();
            t.insert((bad, "not a blob id"), enc_ref(0).as_slice())
                .unwrap();
        }
        {
            let mut t = w.open_table(DOCS).unwrap();
            let was = t.get(lost).unwrap().unwrap().value().to_vec();
            t.insert(lost, damaged(&was, how).as_slice()).unwrap();
        }
        {
            let mut t = w.open_table(BLOBS).unwrap();
            let k = (no, z.as_bytes().as_slice());
            let was = t.get(k).unwrap().unwrap().value().to_vec();
            t.insert(k, damaged(&was, how).as_slice()).unwrap();
        }
        w.commit().unwrap();
        assert!(
            s.meta(lost).is_err(),
            "control: {what}: its own row doesn't decode"
        );

        let due = s.blob_collectable(1_000, 0);
        assert!(
            due.is_ok(),
            "row: {what}: the gc finds the others: {:?}",
            due.err()
        );
        let due = due.unwrap();
        let told = [PassedRow::blob_kept("blobs", None, Some(z))];
        assert_eq!(s.take_passed_rows(), told, "row: {what}: the gc's is told");
        let ids: Vec<BlobId> = due.iter().map(|r| r.1).collect();
        assert_eq!(
            ids,
            [x, y, u, v],
            "row: {what}: every blob but the unreadable row's"
        );
        let gone = s.blob_remove_unreferenced(&due);
        assert!(
            gone.is_ok(),
            "row: {what}: the removal goes on: {:?}",
            gone.err()
        );
        let gone: Vec<BlobId> = gone.unwrap().iter().map(|r| r.1).collect();
        let told = [
            PassedRow::blob_kept("doc_blob_refs", Some(bad), Some(x)),
            PassedRow {
                table: "doc_blob_refs",
                doc: Some(bad),
                blob: None,
                at: None,
                done: PassedRow::PASSED_OVER,
                counts_kept: 0,
            },
            PassedRow::blob_kept("docs", Some(lost), Some(v)),
        ];
        assert_eq!(
            s.take_passed_rows(),
            told,
            "row: {what}: the removal's are told"
        );
        assert_eq!(gone, [u], "row: {what}: the blob nothing names goes");
        let refs = |b: &BlobId| s.blob_row(no, b).unwrap().map(|r| r.refs);
        assert_eq!(
            refs(&x),
            Some(0),
            "row: {what}: an unreadable name's blob is kept"
        );
        assert_eq!(
            refs(&v),
            Some(0),
            "row: {what}: an unreadable doc's blob is kept"
        );
        assert_eq!(
            refs(&y),
            Some(1),
            "row: {what}: the other doc's name takes its count"
        );
        // a purge's removal of the blob whose own row is unreadable: kept, and no refusal
        let purge = s.blob_remove_unreferenced_but(&[(no, z, 1)], &|_, _| false, KIT);
        assert_eq!(
            purge.map_err(|e| e.to_string()),
            Ok(Vec::new()),
            "row: {what}: the unreadable row's blob is kept"
        );
        {
            let r = s.begin_read().unwrap();
            let t = r.open_table(DOC_BLOB_REFS).unwrap();
            let row = t.get((bad, x.to_hex().as_str())).unwrap();
            let row = row.map(|v| v.value().to_vec());
            assert_eq!(
                row,
                Some(bad_ref),
                "row: {what}: the unreadable row as it was"
            );
        }
        // a GC again: every one of them was told already
        let again = s.blob_collectable(1_000, 0).unwrap();
        s.blob_remove_unreferenced(&again).unwrap();
        assert_eq!(s.take_passed_rows(), NONE, "row: {what}: each is told once");
        works(&s, good, &what);
    }
}

/// A record of one change on root `source` whose hunk holds `0..5` unredacted: an authored row's
/// insert there is the change's own, which the sweep keeps.
fn record() -> RevertRecord {
    RevertRecord {
        author: "p".into(),
        on_behalf_of: None,
        at_ms: 1,
        roots: vec![RecordRoot {
            root: "source".into(),
            empty_after: false,
            hunks: vec![RecordHunk {
                start: 0,
                end: 5,
                insert: "words".into(),
                deleted: String::new(),
                redacted: false,
                replaced_gone: false,
                roots: None,
            }],
        }],
        elems: Vec::new(),
    }
}

/// What others were told of a change: `insert` at `0..1` of root `source`.
fn told(insert: &str) -> RootHunks {
    let hunk = crate::text::Hunk {
        start: 0,
        end: 1,
        insert: insert.into(),
    };
    vec![("source".into(), vec![hunk])]
}

/// The once-per-store sweep of the authored table (a store no kit since v0.10.1 opened) reads
/// every doc's authored rows and their records (`history::sweep_authored`). One doc's row it can't
/// read keeps no other doc, nor the store, shut: the store opens and is marked, the other doc's
/// row is kept as it is, and it works. What can't be checked, erasure wins over: a told insert
/// whose record can't be read is blanked, and an authored row that can't be read goes.
#[test]
fn one_docs_damaged_row_never_shuts_the_authored_sweep() {
    // (`None`: the control, nothing damaged: both rows' inserts are their records', kept)
    let cases = [
        None,
        Some(("reverts", How::Garbage)),
        Some(("reverts", How::Longer)),
    ];
    let cases = cases.into_iter().chain(HOWS.map(|h| Some(("authored", h))));
    for (i, case) in cases.enumerate() {
        let what = format!("{case:?}");
        let d = TmpDir::new(&format!("sweep-{i}"));
        let s = DocStore::open(d.db()).unwrap();
        let [bad, good] = ["bad.md", "good.md"].map(|p| s.create(&meta(p)).unwrap());
        let w = s.begin_write(crate::store::KIT).unwrap();
        {
            let mut rt = w.open_table(REVERTS).unwrap();
            let mut at = w.open_table(AUTHORED).unwrap();
            for (id, insert) in [(bad, "TOLD-BAD"), (good, "TOLD-GOOD")] {
                rt.insert((id, 1), enc_record(&record()).unwrap().as_slice())
                    .unwrap();
                at.insert((id, 1), enc_authored(&told(insert)).as_slice())
                    .unwrap();
            }
            // a store a kit before the sweep's mark wrote last
            w.open_table(META).unwrap().remove(AUTHORED_SWEPT).unwrap();
        }
        w.commit().unwrap();
        drop(s);
        if let Some((table, how)) = case {
            let n = damage(&d.db(), table, bad, how);
            assert_eq!(n, 1, "control: {what}: one row damaged");
        }

        let s = DocStore::open(d.db());
        assert!(s.is_ok(), "row: {what}: the store opens: {:?}", s.err());
        let s = s.unwrap();
        let report: Vec<PassedRow> = match case {
            None => Vec::new(),
            Some((table, _)) => vec![PassedRow {
                table,
                doc: Some(bad),
                blob: None,
                at: Some(1),
                done: match table {
                    "reverts" => PassedRow::INSERTS_BLANKED,
                    _ => PassedRow::REMOVED,
                },
                counts_kept: 0,
            }],
        };
        assert_eq!(s.take_passed_rows(), report, "row: {what}: it is told");
        let marked = {
            let r = s.begin_read().unwrap();
            let m = r.open_table(META).unwrap();
            let v = m.get(AUTHORED_SWEPT).unwrap().map(|v| v.value());
            v
        };
        assert_eq!(marked, Some(1), "row: {what}: the store is marked swept");
        assert_eq!(
            s.authored_hunks(good, 1).unwrap(),
            Some(told("TOLD-GOOD")),
            "row: {what}: the other doc's row as it was"
        );
        let want = match case {
            None => Some(told("TOLD-BAD")),
            Some(("reverts", _)) => Some(told("")),
            Some(_) => None,
        };
        assert_eq!(
            s.authored_hunks(bad, 1).unwrap(),
            want,
            "row: {what}: what can't be checked, erasure wins over"
        );
        works(&s, good, &what);
    }
}

/// A blob doc with a first version.
fn blob_doc(s: &DocStore, p: &str) -> DocId {
    let k = s
        .blob_space_or_create("ws-1", [7; 32], crate::store::KIT)
        .unwrap();
    let b = BlobId::from_slice(&[1; 32]).unwrap();
    s.blob_index(k.no, &b, 3, 1, crate::store::KIT).unwrap();
    let mut m = meta(p);
    m.pack = BLOB_DOC_PACK.into();
    let v = BlobVersion::new(b, 3, 1, "kit:import", "import", "disk", BlobReason::Import);
    s.create_blob_doc(&m, &v, None).unwrap().0
}

/// The format 3 → 4 open gives every on-behalf blob version its approval
/// (`blob::backfill_approvals`), reading every doc's versions. One of them it can't read keeps no
/// other doc, nor the store, shut: the store opens, the other doc's version has its approval and
/// the doc takes a version; the unreadable one gets none (its doc answers for it).
#[test]
fn one_damaged_version_never_shuts_the_approvals_backfill() {
    for how in HOWS {
        let what = format!("{how:?}");
        let d = TmpDir::new(&format!("backfill-{how:?}"));
        let s = DocStore::open(d.db()).unwrap();
        let [bad, good] = ["bad.pdf", "good.pdf"].map(|p| blob_doc(&s, p));
        for (id, n) in [(bad, 2), (good, 3)] {
            let v = blob_v(&s, n, "aide", Some("alice"));
            s.commit_blob_versions(id, "ws-1", 1, &[v], None).unwrap();
        }
        // what a format-3 store holds: no approvals table, stamped 3; and one version damaged
        let w = s.begin_write(crate::store::KIT).unwrap();
        assert!(w.delete_table(BLOB_APPROVALS).unwrap());
        w.open_table(META)
            .unwrap()
            .insert("store_format", 3u64)
            .unwrap();
        {
            let mut t = w.open_table(BLOB_VERSIONS).unwrap();
            let was = t.get((bad, 2)).unwrap().unwrap().value().to_vec();
            t.insert((bad, 2), damaged(&was, how).as_slice()).unwrap();
        }
        w.commit().unwrap();
        drop(s);

        let s = DocStore::open(d.db());
        assert!(s.is_ok(), "row: {what}: the store opens: {:?}", s.err());
        let s = s.unwrap();
        assert_eq!(
            s.blob_approvals(good).unwrap(),
            [(2, Approval::pending("aide", "alice"))],
            "row: {what}: the other doc's version has its approval"
        );
        assert!(
            s.blob_approvals(bad).unwrap().is_empty(),
            "row: {what}: the unreadable version none"
        );
        let told = [PassedRow {
            table: "blob_versions",
            doc: Some(bad),
            blob: None,
            at: Some(2),
            done: PassedRow::NO_APPROVAL,
            counts_kept: 0,
        }];
        assert_eq!(s.take_passed_rows(), told, "row: {what}: it is told");
        let now = s.blob_current(good).map(|(vid, _)| vid);
        assert_eq!(
            now.map_err(|e| e.to_string()),
            Ok(2),
            "row: {what}: the other doc opens"
        );
        let v = blob_v(&s, 4, "alice", None);
        let took = s.commit_blob_versions(good, "ws-1", 2, &[v], None);
        assert_eq!(
            took.map_err(|e| e.to_string()),
            Ok(vec![3]),
            "row: {what}: the other doc takes a version"
        );
    }
}

/// The host hears of each row passed over, once (`AuditEvent::DamagedRowPassed`), naming the row's
/// kind, the doc (with its key where the doc is there) and the blob, and the counts kept: an
/// open's when the session manager starts, a removal's (a GC's, a purge's) at its next tick.
/// Plants `passed-row-not-told` (the manager tells none) at "the open's is told", and
/// `passed-row-not-noted` (the store keeps none) there and at each row's own "is told". It
/// reaches the paths too: `orphan-ref-shuts-the-store` fails it at "the store opens" and
/// `damaged-ref-stops-every-removal` at "the removal goes on".
#[test]
fn each_row_passed_over_is_told_to_the_host_once() {
    use crate::session::{AuditEvent, Config, Host, Participant, Rights, SessionManager};
    use std::sync::Arc;

    struct Ev(std::sync::Mutex<Vec<AuditEvent>>);
    impl Host for Ev {
        fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
            Rights::full()
        }
        fn now_ms(&self) -> u64 {
            1_000
        }
        fn on_event(&self, e: &AuditEvent) {
            self.0.lock().unwrap().push(e.clone());
        }
    }
    let passed = |h: &Ev| -> Vec<AuditEvent> {
        let all = std::mem::take(&mut *h.0.lock().unwrap());
        let passed = |e: &AuditEvent| matches!(e, AuditEvent::DamagedRowPassed { .. });
        all.into_iter().filter(passed).collect()
    };

    let (d, gone, kept, no, b) = orphan_store("told");
    let n = damage(&d.db(), "doc_blob_refs", gone, How::Garbage);
    assert_eq!(n, 1, "control: one row damaged");
    let s = DocStore::open(d.db());
    assert!(s.is_ok(), "row: the store opens: {:?}", s.err());
    let s = Arc::new(s.unwrap());
    let h = Arc::new(Ev(Default::default()));
    let m = SessionManager::new(s.clone(), h.clone(), Config::default());
    let open = AuditEvent::DamagedRowPassed {
        table: "doc_blob_refs",
        doc: Some(gone),
        key: None,
        blob: Some(b.to_hex()),
        at: None,
        done: "removed with its doc",
        counts_kept: 1,
    };
    assert_eq!(passed(&h), [open], "row: the open's is told");

    // a removal's: the other doc's name of a blob due to go, which this kit can't read
    let due = BlobId::from_slice(&[9; 32]).unwrap();
    s.blob_index(no, &due, 1, 1, KIT).unwrap();
    let w = s.begin_write(KIT).unwrap();
    w.open_table(DOC_BLOB_REFS)
        .unwrap()
        .insert((kept, due.to_hex().as_str()), [0xff_u8; 3].as_slice())
        .unwrap();
    w.commit().unwrap();
    let removed = s.blob_remove_unreferenced(&[(no, due, 1)]);
    assert!(
        removed.is_ok(),
        "row: the removal goes on: {:?}",
        removed.err()
    );
    let removed = removed.unwrap();
    assert!(removed.is_empty(), "control: the blob is kept");
    m.tick().unwrap();
    let removal = AuditEvent::DamagedRowPassed {
        table: "doc_blob_refs",
        doc: Some(kept),
        key: Some(key("kept.md")),
        blob: Some(due.to_hex()),
        at: None,
        done: "blob kept",
        counts_kept: 0,
    };
    assert_eq!(
        passed(&h),
        [removal],
        "row: the removal's is told at the next tick, with the doc's key"
    );
    m.tick().unwrap();
    assert!(passed(&h).is_empty(), "row: once");
}
